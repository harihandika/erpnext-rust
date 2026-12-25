//! Mapper Sales Order (SEL-06-010, SEL-06-016): Sales Order submit menjadi draf Delivery Note atau Sales Invoice
//! (belum disimpan) untuk qty yang belum dikirim atau ditagih. Port `make_delivery_note` dan `make_sales_invoice`
//! di `selling/doctype/sales_order/mapper.py`, lewat [`get_mapped_doc`] dan mesin transaksi untuk
//! `set_missing_values` serta pajak dan total.
//!
//! Ditolak dengan "not supported yet": `target_doc` (menambah ke dokumen yang sedang diisi), `for_reserved_stock`
//! bila order punya reservasi stok terbuka, Product Bundle (packed items), dan invoice dari Sales Order subkontrak.
//! `delivery_dates`/`until_delivery_date` hanya dikirim lewat `frappe.model.mapper.make_mapped_doc` (Python,
//! `frappe.flags.args`), jadi tidak dibaca di sini.

use std::collections::HashMap;

use erp_transactions::accounts_controller::company_currency;
use erp_transactions::accounts_endpoints::get_address_display;
use erp_transactions::advances::set_advances;
use erp_transactions::apply::calculate_value;
use erp_transactions::get_item_details::{get_item_defaults, get_item_group_defaults};
use erp_transactions::party::find_party_account;
use erp_transactions::payment_schedule::set_payment_schedule;
use erp_transactions::set_missing::{get_default_address, set_missing_values};
use erp_transactions::value::{
    document, flag, float, int, precision, put, record, round, rows, rows_mut, set, setting, setting_flag,
    text, throw, to_float, truthy,
};
use frappe_core::mapper::{TableMap, get_mapped_doc};
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::method::Method;
use frappe_core::{Ctx, Error, Registry, Result, Row};

const ORDER: &str = "Sales Order";
const ORDER_ITEM: &str = "Sales Order Item";

/// Path whitelist `make_delivery_note` yang dipanggil form Sales Order.
pub const MAKE_DELIVERY_NOTE: &str = "erpnext.selling.doctype.sales_order.mapper.make_delivery_note";
/// Path whitelist `make_sales_invoice` yang dipanggil form Sales Order.
pub const MAKE_SALES_INVOICE: &str = "erpnext.selling.doctype.sales_order.mapper.make_sales_invoice";

/// Pilihan mapper dari `kwargs` (Delivery Note) atau `args` (Sales Invoice). Kunci lain diabaikan, seperti di
/// Python.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MapOptions {
    /// `filtered_children`: hanya baris Sales Order Item ini (kosong = semua baris).
    pub filtered_children: Vec<String>,
    /// `skip_item_mapping`: baris item tidak dipetakan.
    pub skip_item_mapping: bool,
    /// `ignore_pricing_rule` (Delivery Note dari Pick List).
    pub ignore_pricing_rule: bool,
    /// `for_reserved_stock` (Delivery Note): qty dan gudang dari Stock Reservation Entry.
    pub for_reserved_stock: bool,
}

impl MapOptions {
    /// `frappe._dict(kwargs)` / `frappe.parse_json(args)`: objek, teks JSON, atau kosong. `argument` untuk pesan.
    pub fn parse(value: Option<&Value>, argument: &str) -> Result<MapOptions> {
        let value: Value = match value {
            Some(Value::String(raw)) if raw.trim().is_empty() => Value::Null,
            Some(Value::String(raw)) => serde_json::from_str(raw)?,
            Some(other) => other.clone(),
            None => Value::Null,
        };
        if !(value.is_null() || value.is_object()) {
            return throw(format!("{argument} must be an object"));
        }
        let filtered_children = match value.get("filtered_children") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(names)) => names
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            Some(_) => return throw("filtered_children must be a list of Sales Order Item names"),
        };
        Ok(MapOptions {
            filtered_children,
            skip_item_mapping: truthy(value.get("skip_item_mapping")),
            ignore_pricing_rule: truthy(value.get("ignore_pricing_rule")),
            for_reserved_stock: truthy(value.get("for_reserved_stock")),
        })
    }

    /// Baris dipilih di `filtered_children`.
    fn is_filtered(&self, name: &str) -> bool {
        self.filtered_children.iter().any(|n| n == name)
    }

    /// `select_item`.
    fn selected(&self, name: &str) -> bool {
        self.filtered_children.is_empty() || self.is_filtered(name)
    }
}

/// `target_doc` ("Get Items From" ke dokumen yang sedang diisi, `get_qty_already_mapped`) belum didukung.
fn reject_target(target_doc: Option<&Value>) -> Result<()> {
    let parsed: Value = match target_doc {
        Some(Value::String(raw)) => serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.clone())),
        Some(other) => other.clone(),
        None => Value::Null,
    };
    if truthy(Some(&parsed)) {
        return throw("Mapping into an existing target_doc is not supported yet");
    }
    Ok(())
}

fn name_of(row: &Row) -> &str {
    row.get("name").and_then(Value::as_str).unwrap_or("")
}

/// Nilai baris tujuan yang dihitung sebelum pemetaan (`update_item`).
#[derive(Debug)]
struct Line {
    qty: f64,
    amount: f64,
    base_amount: f64,
    /// `Some`: `cost_center` baris ditimpa (`Null` = dikosongkan).
    cost_center: Option<Value>,
    /// Sales Invoice: `enable_deferred_revenue` milik Item.
    deferred_revenue: Option<i64>,
}

impl Line {
    fn apply(&self, target: &mut Row) {
        target.insert("qty".into(), Value::from(self.qty));
        target.insert("amount".into(), Value::from(self.amount));
        target.insert("base_amount".into(), Value::from(self.base_amount));
        if let Some(center) = &self.cost_center {
            target.insert("cost_center".into(), center.clone());
        }
        if let Some(enabled) = self.deferred_revenue {
            target.insert("enable_deferred_revenue".into(), Value::from(enabled));
        }
    }
}

/// Field `no_copy` DocType tujuan. `map_fields` Python tidak menyalin field `no_copy` sumber maupun tujuan,
/// sedangkan [`get_mapped_doc`] hanya memeriksa sumber, jadi field tujuan diberikan sebagai `field_no_map`.
fn no_copy_fields<'a>(ctx: &Ctx<'a>, doctype: &str) -> Result<Vec<&'a str>> {
    Ok(ctx
        .doctype(doctype)?
        .fields
        .iter()
        .filter(|f| f.no_copy)
        .map(|f| f.fieldname.as_str())
        .collect())
}

/// `a.get(field) or b.get(field)`.
fn first_set(sources: &[&Value], field: &str) -> Option<String> {
    sources.iter().find_map(|v| set(v, field).map(str::to_string))
}

/// `frappe.db.get_value("Project", project, "cost_center")`.
fn project_cost_center(ctx: &mut Ctx<'_>, project: &str) -> Result<Option<String>> {
    Ok(record(ctx, "Project", project)?.and_then(|p| set(&p, "cost_center").map(str::to_string)))
}

/// `get_item_defaults` dan `get_item_group_defaults` untuk company; `None` bila Item tidak ada.
fn item_defaults(ctx: &mut Ctx<'_>, item_code: &str, company: &str) -> Result<Option<(Value, Value)>> {
    let Some(item) = document(ctx, "Item", item_code)? else {
        return Ok(None);
    };
    let group = get_item_group_defaults(ctx, &item, company)?;
    Ok(Some((get_item_defaults(&item, company), group)))
}

/// `get_allowance_for(item_code, qty_or_amount)`: persen kelonggaran Item, atau dari Stock/Accounts Settings.
fn allowance(ctx: &mut Ctx<'_>, item_code: &str, qty: bool) -> Result<f64> {
    let (field, settings) = if qty {
        ("over_delivery_receipt_allowance", "Stock Settings")
    } else {
        ("over_billing_allowance", "Accounts Settings")
    };
    let own = record(ctx, "Item", item_code)?.map_or(0.0, |item| float(&item, field));
    if own != 0.0 {
        return Ok(own);
    }
    Ok(to_float(&setting(ctx, settings, field)?))
}

/// `SalesOrderItem.max_deliverable_qty`: qty order ditambah kelonggaran kirim, dibulatkan ke bawah bila UOM harus
/// bilangan bulat.
fn max_deliverable_qty(ctx: &mut Ctx<'_>, item: &Value) -> Result<f64> {
    let extra = allowance(ctx, text(item, "item_code"), true)?;
    let places = precision(ctx, ORDER_ITEM, "qty");
    let max = round(ctx, float(item, "qty") * (100.0 + extra) / 100.0, places);
    let whole = record(ctx, "UOM", text(item, "uom"))?.is_some_and(|u| flag(&u, "must_be_whole_number"));
    Ok(if whole { max.floor() } else { max })
}

/// `get_sre_reserved_qty_details_for_voucher`: order punya Stock Reservation Entry yang belum terkirim penuh.
fn has_open_reservation(ctx: &mut Ctx<'_>, order: &str) -> Result<bool> {
    const RESERVATION: &str = "Stock Reservation Entry";
    if !ctx.registry.has(RESERVATION) {
        return Ok(false);
    }
    let filters = [
        ("docstatus", Value::from(1)),
        ("voucher_type", Value::from(ORDER)),
        ("voucher_no", Value::from(order)),
    ];
    Ok(ctx.store.find(RESERVATION, &filters)?.into_iter().any(|r| {
        let r = Value::Object(r);
        float(&r, "delivered_qty") < float(&r, "reserved_qty")
    }))
}

/// Baris Sales Order yang dikirim (`condition`, `select_item`) beserta nilainya (`update_item`).
fn delivery_plan(ctx: &mut Ctx<'_>, order: &Value, options: &MapOptions) -> Result<HashMap<String, Line>> {
    let mut plan = HashMap::new();
    if options.skip_item_mapping {
        return Ok(plan);
    }
    // qty 0 diterima untuk item harga satuan
    let unit_price_items = flag(order, "has_unit_price_items");
    let over_deliver_all = float(order, "per_delivered") >= 100.0;
    let company = text(order, "company");
    let project_center = project_cost_center(ctx, text(order, "project"))?;
    let places = precision(ctx, ORDER_ITEM, "qty");
    for item in rows(order, "items") {
        let name = text(item, "name");
        let (qty, delivered) = (float(item, "qty"), float(item, "delivered_qty"));
        let unit_price = unit_price_items && qty == 0.0;
        // `remaining_qty`: baris yang sudah terkirim penuh boleh ditambah sampai batas kelonggaran kirim
        let can_over_deliver = over_deliver_all || options.is_filtered(name);
        let remaining = if delivered < qty || !can_over_deliver {
            qty - delivered
        } else {
            let max = max_deliverable_qty(ctx, item)?;
            round(ctx, max - delivered, places)
        };
        let open = delivered.abs() < qty.abs() || unit_price || remaining > 0.0;
        if !open
            || flag(item, "delivered_by_supplier")
            || flag(item, "skip_delivery")
            || flag(item, "closed")
            || !options.selected(name)
        {
            continue;
        }
        // cost center Project, lalu `buying_cost_center` Item / Item Group (seperti Python)
        let cost_center = item_defaults(ctx, text(item, "item_code"), company)?.map(|(defaults, group)| {
            project_center
                .clone()
                .or_else(|| first_set(&[&defaults, &group], "buying_cost_center"))
                .map_or(Value::Null, Value::from)
        });
        let line = Line {
            qty: if unit_price { qty } else { remaining },
            amount: remaining * float(item, "rate"),
            base_amount: remaining * float(item, "base_rate"),
            cost_center,
            deferred_revenue: None,
        };
        plan.insert(name.to_string(), line);
    }
    Ok(plan)
}

/// `get_invoiced_qty_by_item`: per baris order, `(qty tertagih, qty credit note yang membalik pengiriman)` dalam
/// UOM baris order, dari Sales Invoice Item submit (retur ikut, qty-nya negatif).
fn invoiced_qty(ctx: &mut Ctx<'_>, order: &Value) -> Result<HashMap<String, (f64, f64)>> {
    let mut out = HashMap::new();
    if !ctx.registry.has("Sales Invoice Item") || !ctx.registry.has("Sales Invoice") {
        return Ok(out);
    }
    for item in rows(order, "items") {
        let name = text(item, "name");
        let factor = match float(item, "conversion_factor") {
            f if f != 0.0 => f,
            _ => 1.0,
        };
        let filters = [("so_detail", Value::from(name)), ("docstatus", Value::from(1))];
        let mut total: Option<(f64, f64)> = None;
        for line in ctx.store.find("Sales Invoice Item", &filters)? {
            let line = Value::Object(line);
            let Some(invoice) = record(ctx, "Sales Invoice", text(&line, "parent"))? else {
                continue;
            };
            let stock_qty = float(&line, "qty") * float(&line, "conversion_factor");
            // `get_credit_note_return_criterion`
            let credit_note = flag(&invoice, "is_return")
                && flag(&invoice, "update_stock")
                && flag(&invoice, "update_billed_amount_in_sales_order");
            let (billed, returned) = total.get_or_insert((0.0, 0.0));
            *billed += stock_qty;
            if credit_note {
                *returned -= stock_qty;
            }
        }
        if let Some((billed, returned)) = total {
            out.insert(name.to_string(), (billed / factor, returned / factor));
        }
    }
    Ok(out)
}

/// Baris Sales Order yang ditagih (`condition`) beserta nilainya (`update_item`).
fn invoice_plan(ctx: &mut Ctx<'_>, order: &Value, options: &MapOptions) -> Result<HashMap<String, Line>> {
    let mut plan = HashMap::new();
    if options.skip_item_mapping {
        return Ok(plan);
    }
    let unit_price_items = flag(order, "has_unit_price_items");
    let conversion_rate = float(order, "conversion_rate");
    let company = text(order, "company");
    let project = text(order, "project");
    let invoiced = invoiced_qty(ctx, order)?;
    let places = precision(ctx, ORDER_ITEM, "qty");
    for item in rows(order, "items") {
        let name = text(item, "name");
        if !options.selected(name) || flag(item, "closed") {
            continue;
        }
        let qty = float(item, "qty");
        let (amount, billed_amt) = (float(item, "amount"), float(item, "billed_amt"));
        let (billed_qty, credit_note_qty) = invoiced.get(name).copied().unwrap_or_default();
        // `get_pending_qty`: qty bersih retur (`get_qty_net_of_returns`) dikurangi yang sudah ditagih
        let returned = float(item, "returned_qty") - credit_note_qty;
        let billable = qty.min((qty - returned).max(float(item, "delivered_qty")));
        let pending = round(ctx, billable - billed_qty, places).max(0.0);
        let unit_price = unit_price_items && qty == 0.0;
        if !unit_price {
            // `is_amount_billable`
            let mut amount_billable = float(item, "base_amount") == 0.0;
            if !amount_billable {
                let extra = allowance(ctx, text(item, "item_code"), false)?;
                amount_billable = billed_amt.abs() < amount.abs() * (1.0 + extra / 100.0);
            }
            // `is_qty_billed_below_amount`
            let below_amount = round(ctx, qty - billed_qty, places) <= 0.0 && billed_amt.abs() < amount.abs();
            let billable_row = qty != 0.0 && ((amount_billable && pending > 0.0) || below_amount);
            if !billable_row {
                continue;
            }
        }
        // baris bernilai 0 (harga satuan) dipetakan apa adanya
        let target_amount = if unit_price_items && amount == 0.0 {
            0.0
        } else {
            amount - billed_amt
        };
        let mut cost_center = None;
        if !project.is_empty() {
            cost_center = Some(project_cost_center(ctx, project)?.map_or(Value::Null, Value::from));
        }
        let code = text(item, "item_code");
        let mut deferred_revenue = None;
        if !code.is_empty() {
            let item_row = record(ctx, "Item", code)?;
            deferred_revenue = Some(item_row.map_or(0, |i| int(&i, "enable_deferred_revenue")));
            if let Some((defaults, group)) = item_defaults(ctx, code, company)? {
                if let Some(center) = first_set(&[&defaults, &group], "selling_cost_center") {
                    cost_center = Some(Value::from(center));
                }
            }
        }
        let line = Line {
            qty: if unit_price { qty } else { pending },
            amount: target_amount,
            base_amount: target_amount * conversion_rate,
            cost_center,
            deferred_revenue,
        };
        plan.insert(name.to_string(), line);
    }
    Ok(plan)
}

/// `make_packing_list`: Product Bundle dipecah menjadi packed items di Python; belum diport. Tanpa bundle, tabel
/// `packed_items` kosong.
fn reject_bundles(ctx: &mut Ctx<'_>, doc: &mut Value) -> Result<()> {
    if ctx.registry.has("Product Bundle") {
        for (i, item) in rows(doc, "items").iter().enumerate() {
            let code = text(item, "item_code");
            let filters = [("new_item_code", Value::from(code)), ("disabled", Value::from(0))];
            if !ctx.store.find("Product Bundle", &filters)?.is_empty() {
                return throw(format!(
                    "Row #{}: Item {code}: Product Bundle is not supported yet",
                    i + 1
                ));
            }
        }
    }
    put(doc, "packed_items", Value::Array(Vec::new()));
    Ok(())
}

/// `run_method("set_missing_values")`: nilai bawaan pihak, harga, dan pajak, bila Customer-nya ada.
fn fill_missing(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value) -> Result<()> {
    let customer = text(doc, "customer").to_string();
    if record(ctx, "Customer", &customer)?.is_none() {
        return Ok(());
    }
    for message in set_missing_values(ctx, doctype, doc, false)? {
        ctx.msgprint(message);
    }
    Ok(())
}

/// `set_po_nos`: `po_no` dokumen digabung dengan `po_no` dokumen yang dirujuk baris (`get_po_nos`).
fn set_po_nos(ctx: &mut Ctx<'_>, doc: &mut Value, references: &[(&str, &str)]) -> Result<()> {
    let mut found: Vec<String> = set(doc, "po_no").map(str::to_string).into_iter().collect();
    for (doctype, field) in references {
        let mut names: Vec<String> = Vec::new();
        for name in rows(doc, "items").iter().filter_map(|i| set(i, field)) {
            if !names.iter().any(|n| n == name) {
                names.push(name.to_string());
            }
        }
        for name in names {
            let po_no = record(ctx, doctype, &name)?.and_then(|r| set(&r, "po_no").map(str::to_string));
            found.extend(po_no);
        }
    }
    // `", ".join(set(x.strip() for x in ",".join(po_nos).split(",")))`, urut menurut kemunculan pertama
    let joined = found.join(",");
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split(',').map(str::trim) {
        if !parts.contains(&part) {
            parts.push(part);
        }
    }
    put(doc, "po_no", parts.join(", "));
    Ok(())
}

/// `set_use_serial_batch_fields`.
fn set_use_serial_batch_fields(ctx: &mut Ctx<'_>, doc: &mut Value) -> Result<()> {
    if setting_flag(ctx, "Stock Settings", "use_serial_batch_fields")? {
        for item in rows_mut(doc, "items").into_iter().flatten() {
            put(item, "use_serial_batch_fields", 1);
        }
    }
    Ok(())
}

/// Alamat company dari order, atau alamat bawaan company (`get_company_address`). `get_fetch_values` tidak
/// mengubah apa-apa: Delivery Note dan Sales Invoice tidak punya field `fetch_from` `company_address`.
fn set_company_address(ctx: &mut Ctx<'_>, source: &Value, doc: &mut Value) -> Result<()> {
    if let Some(address) = set(source, "company_address") {
        put(doc, "company_address", address);
        return Ok(());
    }
    let company = text(doc, "company").to_string();
    let address = get_default_address(ctx, "Company", &company)?;
    let display = match &address {
        Some(name) => Value::from(get_address_display(ctx, name)?),
        None => Value::Null,
    };
    put(doc, "company_address", address.map_or(Value::Null, Value::from));
    put(doc, "company_address_display", display);
    Ok(())
}

fn into_row(doc: Value) -> Result<Row> {
    match doc {
        Value::Object(row) => Ok(row),
        _ => throw("mapped document must be an object"),
    }
}

/// `make_delivery_note(source_name, kwargs)` (SEL-06-010): draf Delivery Note untuk qty Sales Order yang belum
/// dikirim. Order yang sudah terkirim penuh menghasilkan draf tanpa baris, seperti Python.
pub fn make_delivery_note(ctx: &mut Ctx<'_>, source_name: &str, options: &MapOptions) -> Result<Row> {
    let order = document(ctx, ORDER, source_name)?.ok_or_else(|| Error::not_found(ORDER, source_name))?;
    if options.for_reserved_stock && !options.skip_item_mapping && has_open_reservation(ctx, source_name)? {
        return throw("Delivery Note for reserved stock (for_reserved_stock) is not supported yet");
    }
    let plan = delivery_plan(ctx, &order, options)?;
    let plan = &plan;
    let header_skip = no_copy_fields(ctx, "Delivery Note")?;
    let item_skip = no_copy_fields(ctx, "Delivery Note Item")?;
    let mut maps = [
        // `commission_rate` no_copy (tidak ikut Duplicate), jadi disalin eksplisit
        TableMap::new(ORDER, "Delivery Note")
            .require("docstatus", 1)
            .fields(&[("commission_rate", "commission_rate")])
            .skip(&header_skip),
        TableMap::new(ORDER_ITEM, "Delivery Note Item")
            .fields(&[
                ("rate", "rate"),
                ("name", "so_detail"),
                ("parent", "against_sales_order"),
            ])
            .skip(&item_skip)
            .when(move |row| plan.contains_key(name_of(row)))
            .then(move |_, source, target, _| {
                if let Some(line) = plan.get(name_of(source)) {
                    line.apply(target);
                }
                Ok(())
            }),
        TableMap::new("Sales Taxes and Charges", "Sales Taxes and Charges"),
        TableMap::new("Sales Team", "Sales Team").add_if_empty(),
    ];
    let mapped = get_mapped_doc(ctx, ORDER, source_name, &mut maps, None)?;
    let source = Value::Object(mapped.source);
    let mut doc = Value::Object(mapped.target);
    reject_bundles(ctx, &mut doc)?;
    // `set_missing_values` milik mapper
    if options.ignore_pricing_rule {
        put(&mut doc, "ignore_pricing_rule", 1);
    }
    fill_missing(ctx, "Delivery Note", &mut doc)?;
    set_po_nos(
        ctx,
        &mut doc,
        &[
            (ORDER, "against_sales_order"),
            ("Sales Invoice", "against_sales_invoice"),
        ],
    )?;
    let currency = company_currency(ctx, text(&doc, "company"))?;
    calculate_value(ctx, "Delivery Note", &currency, &mut doc)?;
    set_use_serial_batch_fields(ctx, &mut doc)?;
    set_company_address(ctx, &source, &mut doc)?;
    into_row(doc)
}

/// `make_sales_invoice(source_name, args)` (SEL-06-016): draf Sales Invoice untuk qty Sales Order yang belum
/// ditagih (bersih dari retur). Order yang sudah tertagih penuh menghasilkan draf tanpa baris, seperti Python.
pub fn make_sales_invoice(ctx: &mut Ctx<'_>, source_name: &str, options: &MapOptions) -> Result<Row> {
    let order = document(ctx, ORDER, source_name)?.ok_or_else(|| Error::not_found(ORDER, source_name))?;
    let plan = invoice_plan(ctx, &order, options)?;
    let plan = &plan;
    let mut header_skip = no_copy_fields(ctx, "Sales Invoice")?;
    header_skip.push("payment_terms_template");
    let item_skip = no_copy_fields(ctx, "Sales Invoice Item")?;
    let mut maps = [
        TableMap::new(ORDER, "Sales Invoice")
            .require("docstatus", 1)
            .fields(&[
                ("party_account_currency", "party_account_currency"),
                ("commission_rate", "commission_rate"),
            ])
            .skip(&header_skip),
        TableMap::new(ORDER_ITEM, "Sales Invoice Item")
            .fields(&[("name", "so_detail"), ("parent", "sales_order")])
            .skip(&item_skip)
            .when(move |row| plan.contains_key(name_of(row)))
            .then(move |_, source, target, _| {
                if let Some(line) = plan.get(name_of(source)) {
                    line.apply(target);
                }
                Ok(())
            }),
        TableMap::new("Sales Taxes and Charges", "Sales Taxes and Charges"),
        TableMap::new("Sales Team", "Sales Team").add_if_empty(),
    ];
    let mapped = get_mapped_doc(ctx, ORDER, source_name, &mut maps, None)?;
    let source = Value::Object(mapped.source);
    let mut doc = Value::Object(mapped.target);
    reject_bundles(ctx, &mut doc)?;
    // `add_self_rm`: bahan baku order subkontrak ikut ditagih
    if flag(&source, "is_subcontracted") {
        return throw("Sales Invoice from a subcontracted Sales Order is not supported yet");
    }
    // `set_missing_values` milik mapper
    fill_missing(ctx, "Sales Invoice", &mut doc)?;
    set_po_nos(
        ctx,
        &mut doc,
        &[(ORDER, "sales_order"), ("Delivery Note", "delivery_note")],
    )?;
    let currency = company_currency(ctx, text(&doc, "company"))?;
    calculate_value(ctx, "Sales Invoice", &currency, &mut doc)?;
    set_use_serial_batch_fields(ctx, &mut doc)?;
    set_company_address(ctx, &source, &mut doc)?;
    // poin loyalty yang ditukar di shopping cart
    let points = int(&source, "loyalty_points");
    if points != 0 && text(&source, "order_type") == "Shopping Cart" {
        put(&mut doc, "redeem_loyalty_points", 1);
        put(&mut doc, "loyalty_points", points);
    }
    let account = find_party_account(
        ctx,
        "Customer",
        text(&source, "customer"),
        text(&source, "company"),
    )?;
    put(&mut doc, "debit_to", account.map_or(Value::Null, Value::from));
    if flag(&doc, "allocate_advances_automatically") {
        set_advances(ctx, "Sales Invoice", &mut doc)?;
    }
    if setting_flag(ctx, "Accounts Settings", "automatically_fetch_payment_terms")? {
        set_payment_schedule(ctx, "Sales Invoice", &mut doc, false)?;
    }
    into_row(doc)
}

/// Argumen `make_delivery_note`.
#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct DeliveryArgs {
    source_name: String,
    #[serde(default)]
    target_doc: Option<Value>,
    #[serde(default)]
    kwargs: Option<Value>,
}

/// Argumen `make_sales_invoice` (`ignore_permissions` selalu dibuang `method::execute`).
#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct InvoiceArgs {
    source_name: String,
    #[serde(default)]
    target_doc: Option<Value>,
    #[serde(default)]
    args: Option<Value>,
}

/// Mendaftarkan mapper bila CRUD dokumen tujuannya dilayani Rust (panggil sesudah `erp_stock::register` dan
/// `erp_accounts::register`); selain itu fungsinya tetap dilayani Python.
pub fn register(reg: &mut Registry) {
    if reg.resource("Delivery Note").is_some() {
        reg.whitelist(
            MAKE_DELIVERY_NOTE,
            Method::new(|ctx: &mut Ctx<'_>, a: DeliveryArgs| {
                reject_target(a.target_doc.as_ref())?;
                let options = MapOptions::parse(a.kwargs.as_ref(), "kwargs")?;
                make_delivery_note(ctx, &a.source_name, &options)
            }),
        );
    }
    if reg.resource("Sales Invoice").is_some() {
        reg.whitelist(
            MAKE_SALES_INVOICE,
            Method::new(|ctx: &mut Ctx<'_>, a: InvoiceArgs| {
                reject_target(a.target_doc.as_ref())?;
                let options = MapOptions::parse(a.args.as_ref(), "args")?;
                make_sales_invoice(ctx, &a.source_name, &options)
            }),
        );
    }
}
