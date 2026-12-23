//! Stock Reservation Entry: stok yang dicadangkan untuk baris voucher (terutama Sales Order), dipotong oleh
//! Delivery Note.
//!
//! Belum diport: pengembalian ke reservasi asal voucher produksi (`give_back_to_from_voucher`) dan Product
//! Bundle (Packed Item) pada Delivery Note.

use std::collections::{HashMap, HashSet};

use erp_stock_core::bundle;
use erp_stock_core::ledger::{balance_at, get_or_make_bin, reserved_stock};
use frappe_core::document::{self, Controller};
use frappe_core::meta::DocStatus;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::num::{cint, flt};
use frappe_core::permissions::{self, Perm};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Registry, Result};

use crate::StockReservationEntry;
use crate::common::{Precision, decimal, flag, float, number, row_of, s, set, text, throw};

const DOCTYPE: &str = "Stock Reservation Entry";
const SB_ENTRY: &str = "Serial and Batch Entry";
const SERIAL_BATCH: &str = "Serial and Batch";
const SOURCE_ROW_LIMITED: [&str; 2] = ["Stock Entry", "Production Plan"];

fn bold(text: &str) -> String {
    format!("<strong>{text}</strong>")
}

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(flt(v)))
}

/// Sisa yang masih ditahan sebuah reservasi.
fn held(row: &Row) -> f64 {
    num(row, "reserved_qty")
        - num(row, "delivered_qty")
        - num(row, "transferred_qty")
        - num(row, "consumed_qty")
}

fn open(row: &Row) -> bool {
    num(row, "delivered_qty") < num(row, "reserved_qty")
}

fn setting(ctx: &mut Ctx<'_>, field: &str, default: bool) -> Result<bool> {
    let stored = ctx.store.singles("Stock Settings")?;
    Ok(stored
        .get(field)
        .filter(|v| !v.is_null())
        .map_or(default, |v| cint(v, 0) != 0))
}

/// Reservasi submitted yang cocok dengan `filters`, urut `creation`.
fn submitted(ctx: &mut Ctx<'_>, filters: &[(&str, &str)]) -> Result<Vec<Row>> {
    if !ctx.registry.has(DOCTYPE) {
        return Ok(Vec::new());
    }
    let mut all = vec![("docstatus", Value::from(1))];
    all.extend(filters.iter().map(|(k, v)| (*k, Value::from(*v))));
    let mut rows = ctx.store.find(DOCTYPE, &all)?;
    rows.sort_by_key(|r| (text(r, "creation").to_string(), text(r, "name").to_string()));
    Ok(rows)
}

/// Baris serial/batch milik satu reservasi, urut `idx`.
fn sb_entries(ctx: &mut Ctx<'_>, reservation: &str) -> Result<Vec<Row>> {
    let filters = [
        ("parent", Value::from(reservation)),
        ("parenttype", Value::from(DOCTYPE)),
    ];
    let mut rows = ctx.store.find(SB_ENTRY, &filters)?;
    rows.sort_by_key(|r| r.get("idx").map_or(0, |v| cint(v, 0)));
    Ok(rows)
}

/// `get_status`.
fn status_of(reservation: &Row, precision: Precision) -> &'static str {
    let docstatus = reservation.get("docstatus").map_or(0, |v| cint(v, 0));
    if docstatus == 2 {
        return "Cancelled";
    }
    if docstatus != 1 {
        return "Draft";
    }
    let round = |v: f64| precision.qty(v);
    let reserved = num(reservation, "reserved_qty");
    let delivered = num(reservation, "delivered_qty");
    let consumed = num(reservation, "consumed_qty");
    let transferred = num(reservation, "transferred_qty");
    if transferred != 0.0 {
        return if round(transferred + consumed) < round(reserved) {
            "Partially Used"
        } else {
            "Closed"
        };
    }
    if delivered + consumed >= reserved {
        return "Delivered";
    }
    if round(delivered) != 0.0 {
        return "Partially Delivered";
    }
    if consumed != 0.0 {
        return "Partially Used";
    }
    if round(reserved) >= round(num(reservation, "voucher_qty")) {
        "Reserved"
    } else {
        "Partially Reserved"
    }
}

/// Tulis status, `stock_reserved_qty` voucher dan Pick List, serta `reserved_stock` Bin.
fn refresh(ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
    let row = row_of(ctx, DOCTYPE, name)?;
    update_voucher_qty(ctx, &row)?;
    update_pick_list_qty(ctx, &row)?;
    let status = status_of(&row, Precision::of(ctx));
    store::set_value(ctx.store, DOCTYPE, name, &[("status", Value::from(status))])?;
    update_bin(ctx, text(&row, "item_code"), text(&row, "warehouse"))
}

fn update_bin(ctx: &mut Ctx<'_>, item_code: &str, warehouse: &str) -> Result<()> {
    let bin = get_or_make_bin(ctx, item_code, warehouse)?;
    let reserved = reserved_stock(ctx, item_code, warehouse)?;
    store::set_value(
        ctx.store,
        "Bin",
        &bin,
        &[("reserved_stock", number(decimal(reserved)))],
    )
}

fn update_voucher_qty(ctx: &mut Ctx<'_>, row: &Row) -> Result<()> {
    let (voucher_type, voucher_no, detail) = (
        text(row, "voucher_type"),
        text(row, "voucher_no"),
        text(row, "voucher_detail_no"),
    );
    let mut child = match voucher_type {
        "Sales Order" => "Sales Order Item",
        "Work Order" => "Work Order Item",
        "Production Plan" => "Production Plan Sub Assembly Item",
        "Subcontracting Order" => "Subcontracting Order Supplied Item",
        _ => return Ok(()),
    };
    if voucher_type == "Production Plan"
        && ctx.registry.has("Material Request Plan Item")
        && store::get(ctx.store, "Material Request Plan Item", detail)?.is_some()
    {
        child = "Material Request Plan Item";
    }
    if !ctx.registry.has(child) || store::get(ctx.store, child, detail)?.is_none() {
        return Ok(());
    }
    let filters = [
        ("voucher_type", voucher_type),
        ("voucher_no", voucher_no),
        ("voucher_detail_no", detail),
    ];
    let total: f64 = submitted(ctx, &filters)?.iter().map(held).sum();
    store::set_value(
        ctx.store,
        child,
        detail,
        &[("stock_reserved_qty", number(decimal(total)))],
    )
}

fn update_pick_list_qty(ctx: &mut Ctx<'_>, row: &Row) -> Result<()> {
    let (from_type, from_no, detail) = (
        text(row, "from_voucher_type"),
        text(row, "from_voucher_no"),
        text(row, "from_voucher_detail_no"),
    );
    if from_type != "Pick List" || from_no.is_empty() || detail.is_empty() {
        return Ok(());
    }
    if !ctx.registry.has("Pick List Item") || store::get(ctx.store, "Pick List Item", detail)?.is_none() {
        return Ok(());
    }
    let filters = [
        ("from_voucher_type", "Pick List"),
        ("from_voucher_no", from_no),
        ("from_voucher_detail_no", detail),
    ];
    let total: f64 = submitted(ctx, &filters)?
        .iter()
        .map(|r| num(r, "reserved_qty"))
        .sum();
    store::set_value(
        ctx.store,
        "Pick List Item",
        detail,
        &[("stock_reserved_qty", number(decimal(total)))],
    )
}

/// Qty batch yang masih ditahan reservasi Serial and Batch lain di gudang itu.
fn reserved_batches(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    warehouse: &str,
    ignore: &str,
) -> Result<HashMap<String, f64>> {
    let mut reserved: HashMap<String, f64> = HashMap::new();
    for row in submitted(ctx, &[("item_code", item_code), ("warehouse", warehouse)])? {
        if !open(&row) || text(&row, "name") == ignore || text(&row, "reservation_based_on") != SERIAL_BATCH {
            continue;
        }
        for entry in sb_entries(ctx, text(&row, "name"))? {
            if !text(&entry, "batch_no").is_empty() {
                *reserved.entry(text(&entry, "batch_no").to_string()).or_default() +=
                    num(&entry, "qty") - num(&entry, "delivered_qty");
            }
        }
    }
    Ok(reserved)
}

/// `get_available_qty_to_reserve`: stok sekarang dikurangi yang sudah dicadangkan reservasi lain.
pub fn available_qty_to_reserve(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    warehouse: &str,
    batch_no: Option<&str>,
    ignore: &str,
) -> Result<f64> {
    let now = ctx.now();
    if let Some(batch_no) = batch_no {
        let balance = bundle::available_batches(ctx, item_code, warehouse, now)?
            .into_iter()
            .find(|(batch, _)| batch == batch_no)
            .map_or(0.0, |(_, qty)| qty);
        let reserved = reserved_batches(ctx, item_code, warehouse, ignore)?;
        return Ok(balance - reserved.get(batch_no).copied().unwrap_or(0.0));
    }
    let available = balance_at(ctx, item_code, warehouse, now)?.qty;
    if available == 0.0 {
        return Ok(0.0);
    }
    let reserved: f64 = submitted(ctx, &[("item_code", item_code), ("warehouse", warehouse)])?
        .iter()
        .filter(|r| open(r) && text(r, "name") != ignore)
        .map(held)
        .sum();
    Ok(available - reserved)
}

/// `get_available_serial_nos_to_reserve`: nomor seri di gudang yang belum dicadangkan.
fn available_serials_to_reserve(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    warehouse: &str,
    ignore: &str,
) -> Result<Vec<bundle::AvailableSerial>> {
    let mut taken: HashSet<String> = HashSet::new();
    for row in submitted(ctx, &[("item_code", item_code), ("warehouse", warehouse)])? {
        if !open(&row) || text(&row, "name") == ignore || text(&row, "reservation_based_on") != SERIAL_BATCH {
            continue;
        }
        for entry in sb_entries(ctx, text(&row, "name"))? {
            if num(&entry, "delivered_qty") < num(&entry, "qty") {
                taken.insert(text(&entry, "serial_no").to_string());
            }
        }
    }
    let mut serials = bundle::available_serials(ctx, item_code, warehouse)?;
    serials.retain(|serial| !taken.contains(&serial.name));
    Ok(serials)
}

/// Sisa baris Sales Order (atau Packed Item) yang belum terkirim dan belum dicadangkan.
fn sales_order_pending(ctx: &mut Ctx<'_>, doc: &StockReservationEntry) -> Result<f64> {
    let detail = s(&doc.voucher_detail_no).to_string();
    let item = row_of(ctx, "Sales Order Item", &detail)?;
    let pending = if item.is_empty() {
        let packed = row_of(ctx, "Packed Item", &detail)?;
        num(&packed, "qty")
    } else {
        num(&item, "stock_qty") - num(&item, "delivered_qty") * num(&item, "conversion_factor")
    };
    let filters = [
        ("item_code", s(&doc.item_code)),
        ("voucher_type", s(&doc.voucher_type)),
        ("voucher_no", s(&doc.voucher_no)),
        ("voucher_detail_no", detail.as_str()),
    ];
    let reserved: f64 = submitted(ctx, &filters)?
        .iter()
        .filter(|r| open(r) && text(r, "name") != doc.base.name)
        .map(held)
        .sum();
    Ok(pending - reserved)
}

impl StockReservationEntry {
    fn validate_mandatory(&self) -> Result<()> {
        let missing = [
            (s(&self.item_code).is_empty(), "Item Code"),
            (s(&self.warehouse).is_empty(), "Warehouse"),
            (s(&self.voucher_type).is_empty(), "Voucher Type"),
            (s(&self.voucher_no).is_empty(), "Voucher No"),
            (s(&self.voucher_detail_no).is_empty(), "Voucher Detail No"),
            (self.available_qty.is_zero(), "Available Qty to Reserve"),
            (self.voucher_qty.is_zero(), "Voucher Qty"),
            (s(&self.stock_uom).is_empty(), "Stock UOM"),
            (self.reserved_qty.is_zero(), "Reserved Qty"),
            (s(&self.company).is_empty(), "Company"),
        ];
        match missing.iter().find(|(empty, _)| *empty) {
            Some((_, label)) => throw(format!("{label} is required")),
            None => Ok(()),
        }
    }

    fn validate_voucher(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let (voucher_type, voucher_no) = (s(&self.voucher_type), s(&self.voucher_no));
        if voucher_type == "Sales Order" && !setting(ctx, "enable_stock_reservation", false)? {
            return throw(format!(
                "Please enable {} in the {}.",
                bold("Stock Reservation"),
                bold("Stock Settings")
            ));
        }
        let voucher = row_of(ctx, voucher_type, voucher_no)?;
        if voucher.get("docstatus").map_or(0, |v| cint(v, 0)) != 1 {
            return throw(format!(
                "{voucher_type} {} must be submitted to reserve stock against it.",
                bold(voucher_no)
            ));
        }
        if voucher_type == "Sales Order" && !self.is_row_of_voucher(ctx)? {
            return throw(format!(
                "Item {} is not a row of {voucher_type} {}.",
                bold(s(&self.item_code)),
                bold(voucher_no)
            ));
        }
        Ok(())
    }

    fn is_row_of_voucher(&self, ctx: &mut Ctx<'_>) -> Result<bool> {
        let detail = s(&self.voucher_detail_no);
        for doctype in ["Sales Order Item", "Packed Item"] {
            if !ctx.registry.has(doctype) {
                continue;
            }
            if let Some(row) = store::get(ctx.store, doctype, detail)? {
                if text(&row, "parent") == s(&self.voucher_no)
                    && text(&row, "item_code") == s(&self.item_code)
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn validate_warehouse(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let warehouse = s(&self.warehouse);
        let row = row_of(ctx, "Warehouse", warehouse)?;
        if flag(&row, "is_group") {
            return Err(Error::validation(format!(
                "Stock cannot be reserved in group warehouse {}.",
                bold(warehouse)
            )));
        }
        if flag(&row, "disabled") {
            return throw(format!(
                "Disabled Warehouse {warehouse} cannot be used for this transaction."
            ));
        }
        if !text(&row, "company").is_empty() && text(&row, "company") != s(&self.company) {
            return throw(format!(
                "Warehouse {warehouse} does not belong to Company {}.",
                s(&self.company)
            ));
        }
        Ok(())
    }

    fn validate_uom_is_integer(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let uom = row_of(ctx, "UOM", s(&self.stock_uom))?;
        if !flag(&uom, "must_be_whole_number") {
            return Ok(());
        }
        let reserved = Precision::of(ctx).qty(float(self.reserved_qty));
        if reserved.fract() != 0.0 {
            return throw(format!(
                "Reserved Qty ({reserved}) cannot be a fraction. To allow this, disable '{}' in UOM {}.",
                bold("Must be Whole Number"),
                bold(s(&self.stock_uom))
            ));
        }
        Ok(())
    }

    fn set_reservation_based_on(&mut self) {
        if s(&self.reservation_based_on) == SERIAL_BATCH && !self.has_serial_no && !self.has_batch_no {
            self.reservation_based_on = Some("Qty".to_string());
        }
    }

    /// `get_total_reserved_qty`.
    fn total_reserved_qty(&self, ctx: &mut Ctx<'_>) -> Result<f64> {
        let voucher_type = s(&self.voucher_type);
        let production = matches!(voucher_type, "Work Order" | "Subcontracting Order");
        let from_type = s(&self.from_voucher_type);
        let filters = [
            ("item_code", s(&self.item_code)),
            ("voucher_type", voucher_type),
            ("voucher_no", s(&self.voucher_no)),
            ("voucher_detail_no", s(&self.voucher_detail_no)),
        ];
        let rows = submitted(ctx, &filters)?;
        let others = rows.iter().filter(|r| text(r, "name") != self.base.name);
        if production && from_type.is_empty() {
            return Ok(others
                .map(|r| num(r, "reserved_qty") - num(r, "transferred_qty") - num(r, "delivered_qty"))
                .sum());
        }
        Ok(others
            .filter(|r| {
                open(r)
                    && (voucher_type == "Sales Order" || text(r, "warehouse") == s(&self.warehouse))
                    && (!SOURCE_ROW_LIMITED.contains(&from_type)
                        || text(r, "from_voucher_detail_no") == s(&self.from_voucher_detail_no))
            })
            .map(held)
            .sum())
    }

    /// Qty baris voucher yang sudah terkirim (atau dipakai) tanpa reservasi.
    fn voucher_delivered_qty(&self, ctx: &mut Ctx<'_>, submitting: bool) -> Result<f64> {
        let voucher_type = s(&self.voucher_type);
        let detail = s(&self.voucher_detail_no);
        if voucher_type == "Sales Order" && !SOURCE_ROW_LIMITED.contains(&s(&self.from_voucher_type)) {
            let mut item = row_of(ctx, "Sales Order Item", detail)?;
            let packed = item.is_empty();
            if packed {
                let row = row_of(ctx, "Packed Item", detail)?;
                item = row_of(ctx, "Sales Order Item", text(&row, "parent_detail_docname"))?;
            }
            let mut delivered = num(&item, "delivered_qty") * num(&item, "conversion_factor");
            if packed {
                let stock_qty = num(&item, "stock_qty");
                delivered *= float(self.voucher_qty) / if stock_qty == 0.0 { 1.0 } else { stock_qty };
            }
            return Ok(delivered);
        }
        if voucher_type == "Work Order" && s(&self.from_voucher_type).is_empty() && submitting {
            let item = row_of(ctx, "Work Order Item", detail)?;
            let (subcontracted, transferred) =
                (num(&item, "subcontracted_qty"), num(&item, "transferred_qty"));
            if transferred == 0.0 {
                return Ok(subcontracted);
            }
            return Ok(subcontracted + (transferred - self.reserved_in_wip(ctx)?).max(0.0));
        }
        Ok(0.0)
    }

    fn reserved_in_wip(&self, ctx: &mut Ctx<'_>) -> Result<f64> {
        let order = row_of(ctx, "Work Order", s(&self.voucher_no))?;
        let filters = [
            ("item_code", s(&self.item_code)),
            ("voucher_type", s(&self.voucher_type)),
            ("voucher_no", s(&self.voucher_no)),
            ("voucher_detail_no", s(&self.voucher_detail_no)),
        ];
        let mut total = 0.0;
        for row in submitted(ctx, &filters)? {
            let mut in_wip = text(&row, "warehouse") == text(&order, "wip_warehouse");
            if !in_wip && text(&row, "from_voucher_type") == "Stock Entry" {
                let entry = row_of(ctx, "Stock Entry", text(&row, "from_voucher_no"))?;
                in_wip = text(&entry, "purpose") == "Material Transfer for Manufacture";
            }
            if in_wip {
                total += num(&row, "reserved_qty");
            }
        }
        Ok(total)
    }

    /// `validate_with_allowed_qty`; juga menyegarkan `available_qty`.
    fn validate_with_allowed_qty(&mut self, ctx: &mut Ctx<'_>, qty: f64, submitting: bool) -> Result<()> {
        let precision = Precision::of(ctx);
        let available =
            available_qty_to_reserve(ctx, s(&self.item_code), s(&self.warehouse), None, &self.base.name)?;
        self.available_qty = decimal(available);
        let total = self.total_reserved_qty(ctx)?;
        let delivered = self.voucher_delivered_qty(ctx, submitting)?;
        let voucher_type = s(&self.voucher_type).to_string();
        let voucher_qty = float(self.voucher_qty);
        let mut allowed = available.min(voucher_qty - delivered - total);
        if voucher_type == "Sales Order" && SOURCE_ROW_LIMITED.contains(&s(&self.from_voucher_type)) {
            allowed = allowed.min(sales_order_pending(ctx, self)?);
        }
        let allowed = precision.qty(allowed);
        let qty = precision.qty(qty);
        if !submitting && voucher_type == "Sales Order" && allowed <= 0.0 {
            return throw(format!(
                "Item {} is already reserved/delivered against Sales Order {}.",
                bold(s(&self.item_code)),
                bold(s(&self.voucher_no))
            ));
        }
        if qty > allowed {
            let now = ctx.now();
            let actual = balance_at(ctx, s(&self.item_code), s(&self.warehouse), now)?.qty;
            return throw(format!(
                "Cannot reserve more than Allowed Qty {} {} for Item {} against {voucher_type} {}.<br /><br />\
                 The <b>Allowed Qty</b> is calculated as follows:<br /><ul>\
                 <li>Actual Qty [Available Qty at Warehouse] = {actual}</li>\
                 <li>Reserved Stock [Ignore current SRE] = {}</li>\
                 <li>Available Qty To Reserve [Actual Qty - Reserved Stock] = {available}</li>\
                 <li>Voucher Qty [Voucher Item Qty] = {voucher_qty}</li>\
                 <li>Delivered Qty [Qty delivered against the Voucher Item] = {delivered}</li>\
                 <li>Total Reserved Qty [Qty reserved against the Voucher Item] = {total}</li>\
                 <li>Allowed Qty [Minimum of (Available Qty To Reserve, (Voucher Qty - Delivered Qty - Total Reserved Qty))] = {allowed}</li></ul>",
                bold(&allowed.to_string()),
                s(&self.stock_uom),
                bold(s(&self.item_code)),
                bold(s(&self.voucher_no)),
                actual - available,
            ));
        }
        if qty <= float(self.delivered_qty) {
            return throw("Reserved Qty should be greater than Delivered Qty.");
        }
        Ok(())
    }

    /// `auto_reserve_serial_and_batch`: pilih nomor seri/batch sendiri saat submit.
    fn auto_reserve(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !s(&self.from_voucher_type).is_empty()
            || !(self.has_serial_no || self.has_batch_no)
            || !self.sb_entries.is_empty()
            || !setting(ctx, "auto_reserve_serial_and_batch", true)?
        {
            return Ok(());
        }
        self.reservation_based_on = Some(SERIAL_BATCH.to_string());
        let (item, warehouse) = (s(&self.item_code).to_string(), s(&self.warehouse).to_string());
        let mut rest = float(self.reserved_qty).abs();
        if self.has_serial_no {
            for serial in available_serials_to_reserve(ctx, &item, &warehouse, &self.base.name)? {
                if rest < 1.0 {
                    break;
                }
                rest -= 1.0;
                let batch = (self.has_batch_no && !serial.batch_no.is_empty()).then_some(serial.batch_no);
                self.sb_entries.push(json!({
                    "serial_no": serial.name, "batch_no": batch, "qty": 1, "warehouse": warehouse,
                }));
            }
        } else {
            let reserved = reserved_batches(ctx, &item, &warehouse, &self.base.name)?;
            let now = ctx.now();
            for (batch, qty) in bundle::available_batches(ctx, &item, &warehouse, now)? {
                let take = (qty - reserved.get(&batch).copied().unwrap_or(0.0)).min(rest);
                if take <= 1e-9 {
                    continue;
                }
                rest -= take;
                self.sb_entries
                    .push(json!({"batch_no": batch, "qty": take, "warehouse": warehouse}));
                if rest <= 1e-9 {
                    break;
                }
            }
        }
        Ok(())
    }

    /// `validate_reservation_based_on_serial_and_batch`. `reserved_qty` mengikuti jumlah baris yang dipilih.
    fn validate_serial_batch(&mut self, ctx: &mut Ctx<'_>, submitting: bool) -> Result<()> {
        let production = matches!(s(&self.voucher_type), "Work Order" | "Subcontracting Order");
        if production {
            if !s(&self.from_voucher_type).is_empty() {
                return Ok(());
            }
            self.validate_with_allowed_qty(ctx, float(self.reserved_qty), submitting)?;
            if self.sb_entries.is_empty() {
                return Ok(());
            }
        }
        if s(&self.reservation_based_on) != SERIAL_BATCH {
            return Ok(());
        }
        let partial = setting(ctx, "allow_partial_reservation", true)?;
        let (item, warehouse) = (s(&self.item_code).to_string(), s(&self.warehouse).to_string());
        let mut available_serials = Vec::new();
        if self.has_serial_no {
            available_serials = available_serials_to_reserve(ctx, &item, &warehouse, &self.base.name)?;
            if available_serials.is_empty() {
                return throw(format!(
                    "Stock not available for Item {} in Warehouse {}.",
                    bold(&item),
                    bold(&warehouse)
                ));
            }
        }
        let mut total = 0.0;
        let mut selected: HashSet<String> = HashSet::new();
        let mut entries = std::mem::take(&mut self.sb_entries);
        for (index, entry) in entries.iter_mut().enumerate() {
            let idx = index + 1;
            let Some(row) = entry.as_object_mut() else {
                continue;
            };
            row.insert("warehouse".into(), Value::from(warehouse.as_str()));
            let serial_no = text(row, "serial_no").to_string();
            let batch_no = text(row, "batch_no").to_string();
            if self.has_serial_no {
                row.insert("qty".into(), Value::from(1));
                let found = available_serials.iter().any(|serial| {
                    serial.name == serial_no && (!self.has_batch_no || serial.batch_no == batch_no)
                });
                if !found {
                    let place = if self.has_batch_no {
                        format!("Batch {} and Warehouse", bold(&batch_no))
                    } else {
                        "Warehouse".to_string()
                    };
                    return throw(format!(
                        "Row #{idx}: Serial No {} for Item {} is not available in {place} {} or might be reserved in another {}.",
                        bold(&serial_no),
                        bold(&item),
                        bold(&warehouse),
                        bold(DOCTYPE)
                    ));
                }
                if !selected.insert(serial_no.clone()) {
                    return throw(format!(
                        "Row #{idx}: Serial No {} is already selected.",
                        bold(&serial_no)
                    ));
                }
            } else if self.has_batch_no {
                if flag(&row_of(ctx, "Batch", &batch_no)?, "disabled") {
                    return throw(format!(
                        "Row #{idx}: Stock cannot be reserved for Item {} against a disabled Batch {}.",
                        bold(&item),
                        bold(&batch_no)
                    ));
                }
                let available =
                    available_qty_to_reserve(ctx, &item, &warehouse, Some(&batch_no), &self.base.name)?;
                if available <= 0.0 {
                    return throw(format!(
                        "Row #{idx}: Stock not available to reserve for Item {} against Batch {} in Warehouse {}.",
                        bold(&item),
                        bold(&batch_no),
                        bold(&warehouse)
                    ));
                }
                if num(row, "qty") > available {
                    if !partial {
                        return throw(format!(
                            "Row #{idx}: Qty should be less than or equal to Available Qty to Reserve (Actual Qty - Reserved Qty) {} for Item {} against Batch {} in Warehouse {}.",
                            bold(&available.to_string()),
                            bold(&item),
                            bold(&batch_no),
                            bold(&warehouse)
                        ));
                    }
                    row.insert("qty".into(), number(decimal(available)));
                }
                if !selected.insert(batch_no.clone()) {
                    return throw(format!(
                        "Row #{idx}: Batch No {} is already selected.",
                        bold(&batch_no)
                    ));
                }
            }
            total += num(row, "qty");
        }
        self.sb_entries = entries;
        if total == 0.0 {
            return throw("Please select Serial/Batch Nos to reserve or change Reservation Based On to Qty.");
        }
        if production {
            return Ok(());
        }
        if s(&self.voucher_type) != "Subcontracting Inward Order" {
            self.validate_with_allowed_qty(ctx, total, submitting)?;
        }
        self.reserved_qty = decimal(total);
        Ok(())
    }

    /// `can_be_updated`.
    fn can_be_updated(&self) -> Result<()> {
        let status = s(&self.status);
        if matches!(status, "Partially Delivered" | "Delivered") {
            return throw(format!(
                "{status} {DOCTYPE} cannot be updated. If you need to make changes, we recommend canceling the existing entry and creating a new one."
            ));
        }
        if s(&self.from_voucher_type) == "Pick List" {
            return throw(
                "Stock Reservation Entry created against a Pick List cannot be updated. If you need to make changes, we recommend canceling the existing entry and creating a new one.",
            );
        }
        Ok(())
    }
}

impl Controller for StockReservationEntry {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if let Some(amended) = set(&self.amended_from) {
            return throw(format!(
                "Cannot amend {DOCTYPE} {}, please create a new one instead.",
                bold(amended)
            ));
        }
        self.validate_mandatory()?;
        self.validate_voucher(ctx)?;
        self.validate_warehouse(ctx)?;
        self.validate_uom_is_integer(ctx)
    }

    fn before_insert(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        self.delivered_qty = Default::default();
        self.consumed_qty = Default::default();
        self.transferred_qty = Default::default();
        Ok(())
    }

    fn before_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.set_reservation_based_on();
        if s(&self.reservation_based_on) == "Qty" && s(&self.voucher_type) != "Subcontracting Inward Order" {
            self.validate_with_allowed_qty(ctx, float(self.reserved_qty), true)?;
        }
        self.auto_reserve(ctx)?;
        self.validate_serial_batch(ctx, true)
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        refresh(ctx, &self.base.name)
    }

    fn on_update_after_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.can_be_updated()?;
        self.validate_uom_is_integer(ctx)?;
        self.set_reservation_based_on();
        if s(&self.reservation_based_on) == "Qty" && s(&self.voucher_type) != "Subcontracting Inward Order" {
            self.validate_with_allowed_qty(ctx, float(self.reserved_qty), false)?;
        }
        self.validate_serial_batch(ctx, false)?;
        for entry in &self.sb_entries {
            let Some(row) = entry.as_object() else {
                continue;
            };
            if !text(row, "name").is_empty() {
                store::set_value(
                    ctx.store,
                    SB_ENTRY,
                    text(row, "name"),
                    &[("qty", number(decimal(num(row, "qty"))))],
                )?;
            }
        }
        store::set_value(
            ctx.store,
            DOCTYPE,
            &self.base.name,
            &[
                ("available_qty", number(self.available_qty)),
                ("reserved_qty", number(self.reserved_qty)),
                ("reservation_based_on", Value::from(s(&self.reservation_based_on))),
            ],
        )?;
        refresh(ctx, &self.base.name)
    }

    fn before_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let from_type = s(&self.from_voucher_type);
        if matches!(from_type, "Purchase Receipt" | "Purchase Invoice") {
            let filters = [
                ("status", "Closed"),
                ("from_voucher_type", from_type),
                ("from_voucher_no", s(&self.from_voucher_no)),
            ];
            let closed = submitted(ctx, &filters)?;
            if !closed.is_empty() {
                let names: Vec<String> = closed.iter().map(|r| bold(text(r, "voucher_no"))).collect();
                return throw(format!(
                    "Cannot cancel Stock Reservation Entry {}, as it has been used in a work order. Please cancel the work order first or unreserve the stock",
                    names.join(", ")
                ));
            }
        }
        let voucher_type = s(&self.voucher_type);
        let used = !self.transferred_qty.is_zero() || !self.consumed_qty.is_zero();
        if !matches!(voucher_type, "Work Order" | "Subcontracting Order") || !used {
            return Ok(());
        }
        let voucher = row_of(ctx, voucher_type, s(&self.voucher_no))?;
        let status = text(&voucher, "status");
        if status == "Cancelled" || (status == "Closed" && voucher_type == "Work Order") {
            return Ok(());
        }
        if from_type == "Stock Entry" {
            let entry = row_of(ctx, "Stock Entry", s(&self.from_voucher_no))?;
            if entry.get("docstatus").map_or(0, |v| cint(v, 0)) == 2 {
                return Ok(());
            }
        }
        throw(format!(
            "Stock Reservation Entry {} is already used by {voucher_type} {}. Close the {voucher_type} to release the unused stock.",
            bold(&self.base.name),
            bold(s(&self.voucher_no))
        ))
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.base.docstatus = DocStatus::Cancelled;
        refresh(ctx, &self.base.name)
    }
}

/// Satu baris permintaan reservasi dari Sales Order.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
pub struct ReserveRow {
    /// Nama baris Sales Order Item.
    pub sales_order_item: String,
    /// Gudang; kosong berarti gudang baris Sales Order.
    pub warehouse: String,
    /// Qty (dalam UOM baris) yang diminta; 0 berarti semua.
    pub qty_to_reserve: Value,
}

/// `create_stock_reservation_entries_for_so_items`: cadangkan baris Sales Order yang ditandai
/// `reserve_stock`. Mengembalikan nama reservasi yang dibuat.
pub fn reserve_for_sales_order(
    ctx: &mut Ctx<'_>,
    sales_order: &str,
    requested: &[ReserveRow],
) -> Result<Vec<String>> {
    if !setting(ctx, "enable_stock_reservation", false)? {
        return throw(format!(
            "Please enable {} in the {}.",
            bold("Stock Reservation"),
            bold("Stock Settings")
        ));
    }
    let order = row_of(ctx, "Sales Order", sales_order)?;
    if order.is_empty() {
        return Err(Error::not_found("Sales Order", sales_order));
    }
    let partial = setting(ctx, "allow_partial_reservation", true)?;
    let filters = [
        ("parent", Value::from(sales_order)),
        ("parenttype", Value::from("Sales Order")),
    ];
    let mut items = ctx.store.find("Sales Order Item", &filters)?;
    items.sort_by_key(|r| r.get("idx").map_or(0, |v| cint(v, 0)));
    for row in requested {
        if !items.iter().any(|i| text(i, "name") == row.sales_order_item) {
            return throw(format!(
                "Sales Order Item {} does not belong to {sales_order}",
                row.sales_order_item
            ));
        }
    }
    let precision = Precision::of(ctx);
    let mut created = Vec::new();
    for item in &items {
        let request = requested
            .iter()
            .find(|r| r.sales_order_item == text(item, "name"));
        if (!requested.is_empty() && request.is_none()) || !flag(item, "reserve_stock") {
            continue;
        }
        let code = text(item, "item_code").to_string();
        let master = row_of(ctx, "Item", &code)?;
        if !flag(&master, "is_stock_item") {
            continue;
        }
        let warehouse = match request.filter(|r| !r.warehouse.is_empty()) {
            Some(request) => request.warehouse.clone(),
            None => text(item, "warehouse").to_string(),
        };
        if flag(&row_of(ctx, "Warehouse", &warehouse)?, "is_group") {
            continue;
        }
        let name = text(item, "name").to_string();
        let filters = [
            ("voucher_type", "Sales Order"),
            ("voucher_no", sales_order),
            ("voucher_detail_no", name.as_str()),
        ];
        let reserved: f64 = submitted(ctx, &filters)?
            .iter()
            .filter(|r| open(r))
            .map(|r| num(r, "reserved_qty") - num(r, "delivered_qty"))
            .sum();
        let conversion = Some(num(item, "conversion_factor")).filter(|c| *c != 0.0);
        let unreserved = precision
            .qty(num(item, "stock_qty") - num(item, "delivered_qty") * conversion.unwrap_or(1.0) - reserved);
        if unreserved <= 0.0 {
            continue;
        }
        let available = available_qty_to_reserve(ctx, &code, &warehouse, None, "")?;
        if available <= 0.0 {
            continue;
        }
        let mut qty = unreserved.min(available);
        let wanted = request.map_or(0.0, |r| float(flt(&r.qty_to_reserve)) * conversion.unwrap_or(1.0));
        if wanted > 0.0 {
            qty = qty.min(wanted);
        }
        // UOM penjualan yang harus bulat hanya dicadangkan dalam satuan utuh
        if let Some(factor) = conversion.filter(|c| *c != 1.0) {
            if flag(&row_of(ctx, "UOM", text(item, "uom"))?, "must_be_whole_number") {
                qty = ((qty / factor * 1e6).round() / 1e6).floor() * factor;
            }
        }
        if qty <= 0.0 || (precision.qty(unreserved - qty) > 0.0 && !partial) {
            continue;
        }
        let mut reservation = StockReservationEntry {
            item_code: Some(code),
            warehouse: Some(warehouse),
            has_serial_no: flag(&master, "has_serial_no"),
            has_batch_no: flag(&master, "has_batch_no"),
            voucher_type: Some("Sales Order".to_string()),
            voucher_no: Some(sales_order.to_string()),
            voucher_detail_no: Some(name),
            available_qty: decimal(available),
            voucher_qty: decimal(num(item, "stock_qty")),
            reserved_qty: decimal(qty),
            company: Some(text(&order, "company").to_string()),
            stock_uom: Some(text(item, "stock_uom").to_string()),
            reservation_based_on: Some("Qty".to_string()),
            ..StockReservationEntry::default()
        };
        document::insert(ctx, &mut reservation)?;
        document::submit(ctx, &mut reservation)?;
        created.push(reservation.base.name);
    }
    Ok(created)
}

/// `cancel_stock_reservation_entries` untuk satu voucher (atau satu barisnya).
pub fn cancel_reservations(
    ctx: &mut Ctx<'_>,
    voucher_type: &str,
    voucher_no: &str,
    voucher_detail_no: Option<&str>,
) -> Result<()> {
    let mut filters = vec![("voucher_type", voucher_type), ("voucher_no", voucher_no)];
    if let Some(detail) = voucher_detail_no.filter(|d| !d.is_empty()) {
        filters.push(("voucher_detail_no", detail));
    }
    for row in submitted(ctx, &filters)? {
        let mut reservation: StockReservationEntry = document::get(ctx, text(&row, "name"))?;
        document::cancel(ctx, &mut reservation)?;
    }
    Ok(())
}

/// Serial dan qty batch yang dikirim satu baris Delivery Note.
fn delivered_by_row(ctx: &mut Ctx<'_>, row: &Row) -> Result<(Vec<String>, HashMap<String, f64>)> {
    let mut serials = Vec::new();
    let mut batches: HashMap<String, f64> = HashMap::new();
    let package = text(row, "serial_and_batch_bundle");
    if !package.is_empty() {
        for entry in bundle::entries_of(ctx, package)? {
            if !text(&entry, "serial_no").is_empty() {
                serials.push(text(&entry, "serial_no").to_string());
            }
            if !text(&entry, "batch_no").is_empty() {
                *batches.entry(text(&entry, "batch_no").to_string()).or_default() += num(&entry, "qty").abs();
            }
        }
    }
    Ok((serials, batches))
}

/// Kunci (Sales Order, baris order, gudang) beserta baris Delivery Note yang memenuhinya.
type OrderRows = ((String, String, String), Vec<Row>);

/// Baris Delivery Note yang memenuhi Sales Order, dikelompokkan per (order, baris order, gudang).
fn order_rows(ctx: &mut Ctx<'_>, delivery_note: &str) -> Result<Vec<OrderRows>> {
    let filters = [
        ("parent", Value::from(delivery_note)),
        ("parenttype", Value::from("Delivery Note")),
    ];
    let mut items = ctx.store.find("Delivery Note Item", &filters)?;
    items.sort_by_key(|r| r.get("idx").map_or(0, |v| cint(v, 0)));
    let mut groups: Vec<OrderRows> = Vec::new();
    for item in items {
        let key = (
            text(&item, "against_sales_order").to_string(),
            text(&item, "so_detail").to_string(),
            text(&item, "warehouse").to_string(),
        );
        if key.0.is_empty() || key.1.is_empty() {
            continue;
        }
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, rows)) => rows.push(item),
            None => groups.push((key, vec![item])),
        }
    }
    Ok(groups)
}

fn set_entry_delivered(ctx: &mut Ctx<'_>, entry: &mut Row, delivered: f64) -> Result<()> {
    let value = number(decimal(delivered));
    entry.insert("delivered_qty".into(), value.clone());
    store::set_value(
        ctx.store,
        SB_ENTRY,
        text(entry, "name"),
        &[("delivered_qty", value)],
    )
}

fn set_delivered(ctx: &mut Ctx<'_>, reservation: &str, delivered: f64) -> Result<()> {
    store::set_value(
        ctx.store,
        DOCTYPE,
        reservation,
        &[("delivered_qty", number(decimal(delivered)))],
    )?;
    refresh(ctx, reservation)
}

/// `update_stock_reservation_entries` pada submit Delivery Note: pengiriman memotong reservasi baris Sales
/// Order di gudang yang sama, reservasi Serial and Batch lebih dulu.
pub(crate) fn deliver(ctx: &mut Ctx<'_>, delivery_note: &str) -> Result<()> {
    if !ctx.registry.has(DOCTYPE) || flag(&row_of(ctx, "Delivery Note", delivery_note)?, "is_return") {
        return Ok(());
    }
    for ((order, detail, warehouse), rows) in order_rows(ctx, delivery_note)? {
        let filters = [
            ("voucher_type", "Sales Order"),
            ("voucher_no", order.as_str()),
            ("voucher_detail_no", detail.as_str()),
            ("warehouse", warehouse.as_str()),
        ];
        for row in &rows {
            let mut reservations = submitted(ctx, &filters)?;
            reservations.retain(open);
            reservations.sort_by_key(|r| text(r, "reservation_based_on") != SERIAL_BATCH);
            let (mut serials, mut batches) = delivered_by_row(ctx, row)?;
            let mut to_deliver = if num(row, "stock_qty") != 0.0 {
                num(row, "stock_qty")
            } else {
                num(row, "qty")
            };
            for reservation in reservations {
                if to_deliver <= 0.0 {
                    break;
                }
                let name = text(&reservation, "name").to_string();
                let delivered = num(&reservation, "delivered_qty");
                let mut taken = 0.0;
                if text(&reservation, "reservation_based_on") == SERIAL_BATCH {
                    for mut entry in sb_entries(ctx, &name)? {
                        let done = num(&entry, "delivered_qty");
                        if !text(&entry, "serial_no").is_empty() {
                            let serial = text(&entry, "serial_no").to_string();
                            let Some(at) = serials.iter().position(|s| *s == serial) else {
                                continue;
                            };
                            if done == 0.0 {
                                serials.remove(at);
                                set_entry_delivered(ctx, &mut entry, 1.0)?;
                                taken += 1.0;
                            }
                        } else {
                            let batch = text(&entry, "batch_no").to_string();
                            let available = batches.get(&batch).copied().unwrap_or(0.0);
                            let pending = num(&entry, "qty") - done;
                            let take = available.min(pending);
                            if take > 0.0 {
                                batches.insert(batch, available - take);
                                set_entry_delivered(ctx, &mut entry, done + take)?;
                                taken += take;
                            }
                        }
                    }
                } else {
                    taken = (num(&reservation, "reserved_qty") - delivered).min(to_deliver);
                }
                set_delivered(ctx, &name, delivered + taken)?;
                to_deliver -= taken;
            }
        }
    }
    Ok(())
}

/// Delivery Note dibatalkan: kembalikan qty baris ke reservasi yang sudah terkirim, reservasi Serial and Batch
/// lewat nomor seri/batch yang cocok, sisanya ke reservasi Qty (paling lama lebih dulu).
pub(crate) fn give_back(ctx: &mut Ctx<'_>, delivery_note: &str) -> Result<()> {
    if !ctx.registry.has(DOCTYPE) || flag(&row_of(ctx, "Delivery Note", delivery_note)?, "is_return") {
        return Ok(());
    }
    for ((order, detail, warehouse), rows) in order_rows(ctx, delivery_note)? {
        let filters = [
            ("voucher_type", "Sales Order"),
            ("voucher_no", order.as_str()),
            ("voucher_detail_no", detail.as_str()),
            ("warehouse", warehouse.as_str()),
        ];
        for row in &rows {
            let mut reservations = submitted(ctx, &filters)?;
            reservations.retain(|r| num(r, "delivered_qty") > 0.0);
            let (mut serials, mut batches) = delivered_by_row(ctx, row)?;
            let mut to_return = if num(row, "stock_qty") != 0.0 {
                num(row, "stock_qty")
            } else {
                num(row, "qty")
            };
            reservations.sort_by_key(|r| text(r, "reservation_based_on") != SERIAL_BATCH);
            for reservation in reservations {
                if to_return <= 0.0 {
                    break;
                }
                let name = text(&reservation, "name").to_string();
                let delivered = num(&reservation, "delivered_qty");
                let mut given = 0.0;
                if text(&reservation, "reservation_based_on") == SERIAL_BATCH {
                    for mut entry in sb_entries(ctx, &name)? {
                        let done = num(&entry, "delivered_qty");
                        let left = to_return - given;
                        if !text(&entry, "serial_no").is_empty() {
                            let serial = text(&entry, "serial_no").to_string();
                            let Some(at) = serials.iter().position(|s| *s == serial) else {
                                continue;
                            };
                            if done > 0.0 && left >= 1.0 {
                                serials.remove(at);
                                set_entry_delivered(ctx, &mut entry, done - 1.0)?;
                                given += 1.0;
                            }
                        } else {
                            let batch = text(&entry, "batch_no").to_string();
                            let available = batches.get(&batch).copied().unwrap_or(0.0);
                            let take = done.min(available).min(left);
                            if take > 0.0 {
                                batches.insert(batch, available - take);
                                set_entry_delivered(ctx, &mut entry, done - take)?;
                                given += take;
                            }
                        }
                    }
                } else {
                    given = delivered.min(to_return);
                }
                set_delivered(ctx, &name, delivered - given)?;
                to_return -= given;
            }
        }
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct ReserveArgs {
    sales_order: String,
    #[serde(default)]
    items_details: Value,
}

fn require_write(ctx: &mut Ctx<'_>) -> Result<()> {
    if permissions::has_permission(ctx, DOCTYPE, Perm::Write, None)? {
        Ok(())
    } else {
        Err(Error::PermissionDenied(format!("No permission for {DOCTYPE}")))
    }
}

fn create_entries(ctx: &mut Ctx<'_>, args: ReserveArgs) -> Result<Vec<String>> {
    require_write(ctx)?;
    let rows: Vec<ReserveRow> = match &args.items_details {
        Value::String(text) if !text.is_empty() => serde_json::from_str(text)?,
        Value::Array(_) => serde_json::from_value(args.items_details.clone())?,
        _ => Vec::new(),
    };
    reserve_for_sales_order(ctx, &args.sales_order, &rows)
}

#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct VoucherArgs {
    voucher_type: String,
    voucher_no: String,
    #[serde(default)]
    voucher_detail_no: Option<String>,
}

fn entries_for_voucher(ctx: &mut Ctx<'_>, args: VoucherArgs) -> Result<Vec<Row>> {
    let mut filters = vec![
        ("docstatus".to_string(), Value::from(1)),
        ("voucher_type".to_string(), Value::from(args.voucher_type)),
        ("voucher_no".to_string(), Value::from(args.voucher_no)),
    ];
    if let Some(detail) = args.voucher_detail_no.filter(|d| !d.is_empty()) {
        filters.push(("voucher_detail_no".to_string(), Value::from(detail)));
    }
    let filters: Vec<(&str, Value)> = filters.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    permissions::get_list(ctx, DOCTYPE, &filters)
}

#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct OrderArgs {
    sales_order: String,
}

fn cancel_entries(ctx: &mut Ctx<'_>, args: OrderArgs) -> Result<()> {
    require_write(ctx)?;
    cancel_reservations(ctx, "Sales Order", &args.sales_order, None)
}

/// Endpoint reservasi stok.
pub(crate) fn register(reg: &mut Registry) {
    reg.whitelist(
        "erpnext.selling.doctype.sales_order.sales_order.create_stock_reservation_entries",
        Method::new(create_entries),
    );
    reg.whitelist(
        "erpnext.selling.doctype.sales_order.sales_order.cancel_stock_reservation_entries",
        Method::new(cancel_entries),
    );
    reg.whitelist(
        "erpnext.stock.doctype.stock_reservation_entry.stock_reservation_entry.get_stock_reservation_entries_for_voucher",
        Method::new(entries_for_voucher),
    );
}
