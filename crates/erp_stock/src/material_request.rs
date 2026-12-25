//! Material Request (STK-05-005). Port `stock/doctype/material_request/material_request.py` beserta validasi
//! `BuyingController` yang berlaku untuk dokumen ini.
//!
//! Status mengikuti `status_map`; submit/cancel/stop memperbarui `indented_qty` Bin dan `requested_qty` Sales Order;
//! Stock Entry (Transfer/Issue) memperbarui `ordered_qty` dan `per_ordered` lewat [`update_from_stock_entry`].
//! Saat submit, anggaran permintaan Purchase diperiksa (`BudgetValidation`).
//!
//! Belum: Production Plan, Work Order, Job Card, pengendali anggaran lama (`use_legacy_budget_controller`, ditolak
//! bila company punya anggaran), `expense_account`/`cost_center` baris dari default item, syarat
//! `validate_with_previous_doc` Sales Order, harga dari Price List (`price_list_rate`), jadwal reorder otomatis, dan
//! fungsi pembuatan dokumen turunan.

use erp_setup::controllers::validate_uoms_are_enabled;
use erp_stock_core::ledger::get_or_make_bin;
use erp_stock_core::putaway::py_float;
use erp_transactions::budget_controller;
use erp_transactions::status_updater::{UpdateRule, get_status, set_status, update_qty};
use erp_transactions::uom::conversion_factor;
use erp_transactions::value::setting_flag;
use frappe_core::document::Controller;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::ToPrimitive;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::method::Method;
use frappe_core::num::cint;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Perm, Registry, Result, defaults, document, permissions, single};

use crate::MaterialRequest;
use crate::common::{Precision, decimal, flag, float, number, row_of, s, set, text, throw};

/// Path Python `update_status`.
pub const UPDATE_STATUS: &str = "erpnext.stock.doctype.material_request.material_request.update_status";

const STATUSES: &[&str] = &[
    "Draft",
    "Submitted",
    "Stopped",
    "Cancelled",
    "Pending",
    "Partially Ordered",
    "Ordered",
    "Issued",
    "Transferred",
    "Received",
];

fn bold(text: &str) -> String {
    format!("<strong>{text}</strong>")
}

fn num(row: &Row, key: &str) -> f64 {
    row.get(key)
        .map_or(Decimal::ZERO, frappe_core::num::flt)
        .to_f64()
        .unwrap_or(0.0)
}

fn int(row: &Row, key: &str) -> i64 {
    row.get(key).map_or(0, |v| cint(v, 0))
}

/// `get_indented_qty`: qty (stock UOM) yang masih diminta untuk (item, gudang); Material Issue mengurangi.
pub fn indented_qty(ctx: &mut Ctx<'_>, item_code: &str, warehouse: &str) -> Result<f64> {
    let filters = [
        ("item_code", Value::from(item_code)),
        ("warehouse", Value::from(warehouse)),
    ];
    let mut total = 0.0;
    for row in ctx.store.find("Material Request Item", &filters)? {
        let pending = num(&row, "stock_qty") - num(&row, "ordered_qty");
        if pending <= 0.0 {
            continue;
        }
        let parent = row_of(ctx, MaterialRequest::DOCTYPE, text(&row, "parent"))?;
        if int(&parent, "docstatus") != 1 || text(&parent, "status") == "Stopped" {
            continue;
        }
        match text(&parent, "material_request_type") {
            "Material Issue" => total -= pending,
            "Purchase" | "Manufacture" | "Customer Provided" | "Material Transfer" | "Subcontracting" => {
                total += pending;
            }
            _ => {}
        }
    }
    Ok(total)
}

/// `update_bin_qty(item, warehouse, {"indented_qty": ...})`: proyeksi Bin ikut dihitung ulang.
fn update_bin_indented(ctx: &mut Ctx<'_>, item_code: &str, warehouse: &str) -> Result<()> {
    let value = indented_qty(ctx, item_code, warehouse)?;
    let name = get_or_make_bin(ctx, item_code, warehouse)?;
    let row = row_of(ctx, "Bin", &name)?;
    if num(&row, "indented_qty") == value {
        return Ok(());
    }
    let projected = num(&row, "actual_qty") + num(&row, "ordered_qty") + value + num(&row, "planned_qty")
        - num(&row, "reserved_qty")
        - num(&row, "reserved_qty_for_production")
        - num(&row, "reserved_qty_for_sub_contract")
        - num(&row, "reserved_qty_for_production_plan");
    store::set_value(
        ctx.store,
        "Bin",
        &name,
        &[
            ("indented_qty", number(decimal(value))),
            ("projected_qty", number(decimal(projected))),
        ],
    )
}

/// `update_requested_qty` untuk baris berikut (item stok dengan gudang).
fn update_requested_qty(ctx: &mut Ctx<'_>, pairs: &[(String, String)]) -> Result<()> {
    let mut done: Vec<&(String, String)> = Vec::new();
    for pair in pairs {
        let (item_code, warehouse) = pair;
        if warehouse.is_empty() || done.contains(&pair) {
            continue;
        }
        done.push(pair);
        if flag(&row_of(ctx, "Item", item_code)?, "is_stock_item") {
            update_bin_indented(ctx, item_code, warehouse)?;
        }
    }
    Ok(())
}

fn status_of(doc: &MaterialRequest, ctx: &Ctx<'_>) -> Result<String> {
    let row = match serde_json::to_value(doc)? {
        Value::Object(row) => row,
        _ => Row::new(),
    };
    Ok(get_status(
        MaterialRequest::DOCTYPE,
        &row,
        ctx.now().date(),
        &|_| false,
    ))
}

fn price_list_usable(ctx: &mut Ctx<'_>, name: &str) -> Result<bool> {
    let row = row_of(ctx, "Price List", name)?;
    Ok(flag(&row, "enabled") && flag(&row, "buying"))
}

/// `on_submit`: `validate_budget` (`BuyingController`) untuk permintaan Purchase bila ada Budget tersubmit yang
/// berlaku untuk Material Request. Pengendali anggaran lama belum diport, jadi bila Accounts Settings memilihnya dan
/// company punya anggaran, submit ditolak (seperti Purchase Order).
fn validate_budget(ctx: &mut Ctx<'_>, doc: &MaterialRequest) -> Result<()> {
    if doc.kind() != "Purchase" || !ctx.registry.has("Budget") {
        return Ok(());
    }
    let applicable = [
        ("applicable_on_material_request", Value::from(1)),
        ("docstatus", Value::from(1)),
    ];
    if ctx.store.find("Budget", &applicable)?.is_empty() {
        return Ok(());
    }
    if setting_flag(ctx, "Accounts Settings", "use_legacy_budget_controller")? {
        let filters = [
            ("company", Value::from(s(&doc.company))),
            ("docstatus", Value::from(1)),
        ];
        if ctx.store.find("Budget", &filters)?.is_empty() {
            return Ok(());
        }
        return throw("Use Legacy Budget Controller (Accounts Settings) is not supported yet");
    }
    budget_controller::validate_document(ctx, MaterialRequest::DOCTYPE, &serde_json::to_value(doc)?)
}

impl MaterialRequest {
    fn kind(&self) -> &str {
        s(&self.material_request_type)
    }

    fn pairs(&self) -> Vec<(String, String)> {
        self.items
            .iter()
            .map(|r| (s(&r.item_code).to_string(), s(&r.warehouse).to_string()))
            .collect()
    }

    /// `set_missing_item_details` + `set_qty_as_per_stock_uom`: nama, UOM, faktor konversi, dan `stock_qty`.
    fn set_item_details(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let kind = self.kind().to_string();
        let p = Precision::of(ctx);
        for (i, row) in self.items.iter_mut().enumerate() {
            let item_code = s(&row.item_code).to_string();
            let Some(item) = store::get(ctx.store, "Item", &item_code)? else {
                return throw(format!(
                    "Row #{}: Item {} does not exist",
                    i + 1,
                    bold(&item_code)
                ));
            };
            let fill = |target: &mut Option<String>, value: &str| {
                if set(target).is_none() && !value.is_empty() {
                    *target = Some(value.to_string());
                }
            };
            fill(&mut row.item_name, text(&item, "item_name"));
            fill(&mut row.description, text(&item, "description"));
            fill(&mut row.item_group, text(&item, "item_group"));
            fill(&mut row.brand, text(&item, "brand"));
            row.stock_uom = Some(text(&item, "stock_uom").to_string()).filter(|u| !u.is_empty());
            if kind == "Purchase" {
                fill(&mut row.uom, text(&item, "purchase_uom"));
            }
            fill(&mut row.uom, text(&item, "stock_uom"));
            if row.uom == row.stock_uom {
                row.conversion_factor = Decimal::ONE;
            } else if row.conversion_factor.is_zero() {
                row.conversion_factor = conversion_factor(ctx, &item_code, s(&row.uom), s(&row.stock_uom))?;
            }
            if row.conversion_factor.is_zero() {
                return throw(format!("Row #{}: UOM Conversion Factor is mandatory.", i + 1));
            }
            row.stock_qty = decimal(p.qty(float(row.qty) * float(row.conversion_factor)));
        }
        Ok(())
    }

    fn check_type(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.kind() == "Customer Provided" {
            let mut others = Vec::new();
            for row in &self.items {
                let item_code = s(&row.item_code);
                if !item_code.is_empty()
                    && !flag(&row_of(ctx, "Item", item_code)?, "is_customer_provided_item")
                    && !others.contains(&bold(item_code))
                {
                    others.push(bold(item_code));
                }
            }
            if !others.is_empty() {
                others.sort();
                return throw(format!(
                    "Items {} are not Customer Provided Items",
                    others.join(", ")
                ));
            }
        } else {
            self.customer = None;
        }
        if self.kind() == "Subcontracting" {
            for (i, row) in self.items.iter().enumerate() {
                let item_code = s(&row.item_code);
                let item = row_of(ctx, "Item", item_code)?;
                if !item.is_empty()
                    && !(flag(&item, "is_stock_item") && flag(&item, "is_sub_contracted_item"))
                {
                    return throw(format!(
                        "Row #{}: Item {item_code} must be a stock item with Supply Raw Materials for Purchase enabled for a Subcontracting Material Request",
                        i + 1
                    ));
                }
            }
        }
        Ok(())
    }

    /// `validate_schedule_date`: tanggal induk = tanggal baris paling awal; baris kosong mengikutinya.
    fn check_schedule_date(&mut self) -> Result<()> {
        if self.items.is_empty() {
            return Ok(());
        }
        if let Some(first) = self.items.iter().filter_map(|r| r.schedule_date).min() {
            self.schedule_date = Some(first);
        }
        let Some(schedule) = self.schedule_date else {
            return throw("Please enter the Required By.");
        };
        for (i, row) in self.items.iter_mut().enumerate() {
            let date = *row.schedule_date.get_or_insert(schedule);
            if self.transaction_date.is_some_and(|t| date < t) {
                return throw(format!(
                    "Row #{}: Required By cannot be before Transaction Date.",
                    i + 1
                ));
            }
        }
        Ok(())
    }

    /// Gudang baris milik company, aktif, dan bukan grup.
    fn check_warehouses(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut seen: Vec<&str> = Vec::new();
        for row in &self.items {
            if set(&row.from_warehouse).is_some() && row.from_warehouse == row.warehouse {
                return throw(format!(
                    "Row #{}: Source Warehouse and Target Warehouse cannot be same.",
                    row.base.idx
                ));
            }
            for warehouse in [set(&row.warehouse), set(&row.from_warehouse)]
                .into_iter()
                .flatten()
            {
                if seen.contains(&warehouse) {
                    continue;
                }
                seen.push(warehouse);
                let found = row_of(ctx, "Warehouse", warehouse)?;
                if flag(&found, "disabled") {
                    return throw(format!(
                        "Disabled Warehouse {warehouse} cannot be used for this transaction."
                    ));
                }
                let company = text(&found, "company");
                if !company.is_empty() && company != s(&self.company) {
                    return Err(Error::validation_kind(
                        "InvalidWarehouseCompany",
                        format!(
                            "Warehouse {warehouse} does not belong to company {}",
                            s(&self.company)
                        ),
                    ));
                }
                if flag(&found, "is_group") {
                    return throw("Group node warehouse is not allowed to select for transactions");
                }
            }
        }
        Ok(())
    }

    /// `validate_uom_is_integer` untuk qty dan stock_qty.
    fn check_whole_numbers(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let p = Precision::of(ctx);
        for row in &self.items {
            for (uom, qty) in [(s(&row.uom), row.qty), (s(&row.stock_uom), row.stock_qty)] {
                validate_uoms_are_enabled(ctx, &[uom])?;
                let qty = p.qty(float(qty));
                if qty.fract() != 0.0 && flag(&row_of(ctx, "UOM", uom)?, "must_be_whole_number") {
                    return Err(Error::validation_kind(
                        "UOMMustBeIntegerError",
                        format!(
                            "Row {}: Quantity ({}) cannot be a fraction. To allow this, disable '{}' in UOM {}.",
                            row.base.idx,
                            py_float(qty),
                            bold("Must be Whole Number"),
                            bold(uom)
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    /// `validate_for_items`: proyeksi Bin, item aktif, gudang wajib untuk item stok, dan baris ganda.
    fn check_items(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let today = ctx.now().date().format("%Y-%m-%d").to_string();
        for (i, row) in self.items.iter_mut().enumerate() {
            let item_code = s(&row.item_code).to_string();
            let bins = ctx.store.find(
                "Bin",
                &[
                    ("item_code", Value::from(item_code.as_str())),
                    ("warehouse", Value::from(s(&row.warehouse))),
                ],
            )?;
            row.projected_qty = bins
                .first()
                .and_then(|b| b.get("projected_qty"))
                .map_or(Decimal::ZERO, frappe_core::num::flt);
            row.ordered_qty = Decimal::ZERO;
            row.received_qty = Decimal::ZERO;
            let item = row_of(ctx, "Item", &item_code)?;
            if flag(&item, "is_stock_item") && !row.qty.is_zero() && set(&row.warehouse).is_none() {
                return throw(format!(
                    "Row #{}: Warehouse is mandatory for stock Item {}",
                    i + 1,
                    bold(&item_code)
                ));
            }
            let end_of_life = text(&item, "end_of_life");
            if !end_of_life.is_empty() && end_of_life != "0000-00-00" && end_of_life <= today.as_str() {
                return throw(format!(
                    "Item {item_code} has reached its end of life on {end_of_life}"
                ));
            }
            if flag(&item, "disabled") {
                return throw(format!("Item {item_code} is disabled"));
            }
        }
        let mut keys: Vec<&str> = self.items.iter().filter_map(|r| set(&r.item_code)).collect();
        let total = keys.len();
        keys.sort_unstable();
        keys.dedup();
        let allow_multiple = ctx.registry.has("Buying Settings")
            && cint(
                &single::get_value(ctx, "Buying Settings", "allow_multiple_items")?,
                0,
            ) != 0;
        if keys.len() != total && !allow_multiple {
            return throw("Same item cannot be entered multiple times.");
        }
        Ok(())
    }

    /// `reset_default_field_value`: field induk dikosongkan bila baris berbeda-beda.
    fn reset_default_warehouses(&mut self) {
        let differ = |values: Vec<&Option<String>>| values.windows(2).any(|w| w[0] != w[1]);
        if differ(self.items.iter().map(|r| &r.warehouse).collect()) {
            self.set_warehouse = None;
        }
        if differ(self.items.iter().map(|r| &r.from_warehouse).collect()) {
            self.set_from_warehouse = None;
        }
    }

    fn set_buying_price_list(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if let Some(list) = set(&self.buying_price_list).map(str::to_string) {
            if !price_list_usable(ctx, &list)? {
                self.buying_price_list = None;
            }
        }
        if set(&self.buying_price_list).is_some() {
            return Ok(());
        }
        let Some(list) = defaults::get_default(ctx, "buying_price_list", "__default")? else {
            return Ok(());
        };
        if price_list_usable(ctx, &list)? {
            let row = row_of(ctx, "Price List", &list)?;
            if permissions::has_permission(ctx, "Price List", Perm::Read, Some(&row))? {
                self.buying_price_list = Some(list);
            }
        }
        Ok(())
    }

    fn set_title(&mut self) {
        if set(&self.title).is_some() {
            return;
        }
        let names: Vec<&str> = self.items.iter().take(3).map(|r| s(&r.item_name)).collect();
        let title = format!("{} Request for {}", self.kind(), names.join(", "));
        self.title = Some(title.chars().take(100).collect());
    }

    /// `update_prevdoc_status`: `requested_qty` di Sales Order Item dan Packed Item.
    fn update_sales_order(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !ctx.registry.has("Sales Order Item")
            || !self.items.iter().any(|r| set(&r.sales_order_item).is_some())
        {
            return Ok(());
        }
        let rows = ctx.store.find(
            "Material Request Item",
            &[("parent", Value::from(self.base.name.as_str()))],
        )?;
        let base = UpdateRule {
            source_dt: "Material Request Item",
            source_field: "stock_qty",
            target_field: "requested_qty",
            target_parent_dt: "Sales Order",
            percent_join_field: "sales_order",
            ..UpdateRule::default()
        };
        let mut rules = vec![UpdateRule {
            join_field: "sales_order_item",
            target_dt: "Sales Order Item",
            target_ref_field: "stock_qty",
            ..base
        }];
        if ctx.registry.has("Packed Item") && self.items.iter().any(|r| set(&r.packed_item).is_some()) {
            rules.push(UpdateRule {
                join_field: "packed_item",
                target_dt: "Packed Item",
                target_ref_field: "qty",
                ..base
            });
        }
        let submitting = self.base.docstatus == DocStatus::Submitted;
        update_qty(ctx, &self.base.name, submitting, &rows, &rules, &|_| false)
    }

    /// `update_status`: hentikan (`Stopped`) atau lanjutkan (`Pending`) permintaan.
    pub fn update_status(ctx: &mut Ctx<'_>, name: &str, status: &str) -> Result<()> {
        let doc: MaterialRequest = document::get(ctx, name)?;
        permissions::check_doc(ctx, &doc, Perm::Write)?;
        let current = s(&doc.status);
        if current == "Cancelled" && status != current {
            return Err(Error::validation_kind(
                "InvalidStatusError",
                format!("Material Request {name} is cancelled so the action cannot be completed"),
            ));
        }
        if current == "Draft" && status != "Pending" {
            return Err(Error::validation_kind(
                "InvalidStatusError",
                format!("Material Request {name} has not been submitted so the action cannot be completed"),
            ));
        }
        store::set_value(
            ctx.store,
            MaterialRequest::DOCTYPE,
            name,
            &[("status", Value::from(status))],
        )?;
        set_status(ctx, MaterialRequest::DOCTYPE, name, &|_| false, true)?;
        update_requested_qty(ctx, &doc.pairs())
    }
}

impl Controller for MaterialRequest {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.kind() != "Material Transfer" {
            for row in &mut self.items {
                row.from_warehouse = None;
            }
        }
        if set(&self.company).is_none() {
            return throw("Company is required");
        }
        self.check_type(ctx)?;
        self.set_item_details(ctx)?;
        self.check_warehouses(ctx)?;
        self.check_schedule_date()?;
        let p = Precision::of(ctx);
        for row in &mut self.items {
            row.amount = decimal(p.money(float(row.qty) * float(row.rate)));
        }
        for row in &self.items {
            if let Some(order) = set(&row.sales_order) {
                let status = text(&row_of(ctx, "Sales Order", order)?, "status").to_string();
                if matches!(status.as_str(), "Closed" | "On Hold") {
                    return Err(Error::validation_kind(
                        "InvalidStatusError",
                        format!(
                            "{} {} status is {}.",
                            bold("Sales Order"),
                            bold(order),
                            bold(&status)
                        ),
                    ));
                }
            }
        }
        self.check_whole_numbers(ctx)?;
        if set(&self.status).is_none() {
            self.status = Some("Draft".into());
        }
        if !STATUSES.contains(&s(&self.status)) {
            return throw(format!("Status must be one of {}", STATUSES.join(", ")));
        }
        self.check_items(ctx)?;
        self.set_title();
        self.reset_default_warehouses();
        self.set_buying_price_list(ctx)
    }

    fn before_save(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.status = Some(status_of(self, ctx)?);
        Ok(())
    }

    fn before_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.status = Some(status_of(self, ctx)?);
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        update_requested_qty(ctx, &self.pairs())?;
        self.update_sales_order(ctx)?;
        validate_budget(ctx, self)
    }

    fn before_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let status = text(&row_of(ctx, MaterialRequest::DOCTYPE, &self.base.name)?, "status").to_string();
        if matches!(status.as_str(), "Closed" | "On Hold") {
            return Err(Error::validation_kind(
                "InvalidStatusError",
                format!(
                    "{} {} status is {}.",
                    bold("Material Request"),
                    bold(&self.base.name),
                    bold(&status)
                ),
            ));
        }
        self.status = Some("Cancelled".into());
        Ok(())
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        update_requested_qty(ctx, &self.pairs())?;
        self.update_sales_order(ctx)
    }
}

/// `update_material_request_qty` Stock Entry: hitung ulang `ordered_qty`, `per_ordered`, status, dan qty diminta di
/// Bin untuk Material Request yang dirujuk baris Stock Entry `name`.
pub(crate) fn update_from_stock_entry(ctx: &mut Ctx<'_>, name: &str, submitting: bool) -> Result<()> {
    let lines = ctx
        .store
        .find("Stock Entry Detail", &[("parent", Value::from(name))])?;
    let mut rows = Vec::new();
    for line in lines {
        let request = text(&line, "material_request").to_string();
        if request.is_empty() {
            continue;
        }
        let parent = row_of(ctx, MaterialRequest::DOCTYPE, &request)?;
        if matches!(text(&parent, "status"), "Stopped" | "Cancelled") {
            return Err(Error::validation_kind(
                "InvalidStatusError",
                format!("Material Request {request} is cancelled or stopped"),
            ));
        }
        if matches!(
            text(&parent, "material_request_type"),
            "Material Issue" | "Material Transfer" | "Customer Provided"
        ) {
            rows.push(line);
        }
    }
    if rows.is_empty() {
        return Ok(());
    }
    let rule = UpdateRule {
        source_dt: "Stock Entry Detail",
        join_field: "material_request_item",
        source_field: "transfer_qty",
        target_dt: "Material Request Item",
        target_field: "ordered_qty",
        target_parent_dt: "Material Request",
        target_parent_field: "per_ordered",
        target_ref_field: "stock_qty",
        percent_join_field: "material_request",
        ..UpdateRule::default()
    };
    update_qty(ctx, name, submitting, &rows, &[rule], &|_| false)?;
    let allowance = frappe_core::num::flt(&single::get_value(ctx, "Stock Settings", "mr_qty_allowance")?)
        .to_f64()
        .unwrap_or(0.0);
    let p = Precision::of(ctx);
    let mut pairs = Vec::new();
    for line in &rows {
        let detail = row_of(ctx, "Material Request Item", text(line, "material_request_item"))?;
        let (ordered, stock_qty) = (num(&detail, "ordered_qty"), num(&detail, "stock_qty"));
        let limit = p.qty(stock_qty + stock_qty * allowance / 100.0);
        if ordered != 0.0 && p.qty(ordered) > limit {
            return throw(format!(
                "The total Issue / Transfer quantity {} in Material Request {} cannot be greater than {} quantity {} for Item {}",
                py_float(ordered),
                text(&detail, "parent"),
                if allowance != 0.0 {
                    "allowed requested"
                } else {
                    "requested"
                },
                py_float(if allowance != 0.0 {
                    limit
                } else {
                    num(&detail, "qty")
                }),
                text(&detail, "item_code")
            ));
        }
        pairs.push((
            text(&detail, "item_code").to_string(),
            text(&detail, "warehouse").to_string(),
        ));
    }
    update_requested_qty(ctx, &pairs)
}

#[derive(Debug, frappe_core::meta::serde::Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct UpdateStatusArgs {
    name: String,
    status: String,
}

fn update_status_method(ctx: &mut Ctx<'_>, args: UpdateStatusArgs) -> Result<()> {
    MaterialRequest::update_status(ctx, &args.name, &args.status)
}

/// Mendaftarkan fungsi whitelist Material Request.
pub fn register(reg: &mut Registry) -> &mut Registry {
    reg.whitelist(UPDATE_STATUS, Method::new(update_status_method))
}
