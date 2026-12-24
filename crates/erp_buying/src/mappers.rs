//! Mapper Purchase Order (BUY-06-002, BUY-06-004): draf Purchase Receipt dan Purchase Invoice (belum disimpan)
//! untuk qty yang belum diterima atau belum ditagih. Port `buying/doctype/purchase_order/mapper.py`
//! (`make_purchase_receipt`, `make_purchase_invoice`/`get_mapped_purchase_invoice`) di atas
//! [`frappe_core::mapper::get_mapped_doc`].
//!
//! `target_doc` ("Get Items From": baris yang sudah ada di draf ikut mengurangi sisa) dan
//! `args.filtered_children` didukung. Sesudah dipetakan, draf dilengkapi seperti Python: kurs tanggal transaksi,
//! `set_missing_values`, pajak dan total, `use_serial_batch_fields`; Purchase Invoice juga uang muka, jadwal
//! pembayaran, dan akun hutang.
//!
//! Belum (ditolak): Purchase Order subkontrak. Belum: cek izin akun hutang (`check_account_permission`).
//! Menyimpan draf mengikuti batas controller tujuan: Purchase Invoice yang hanya menunjuk order ditolak bila
//! barisnya sudah diterima (Python membagi tagihannya ke Purchase Receipt secara FIFO).

use std::collections::BTreeMap;

use erp_transactions::accounts_controller::company_currency;
use erp_transactions::advances::set_advances;
use erp_transactions::apply::calculate_value;
use erp_transactions::exchange::{Side, get_exchange_rate};
use erp_transactions::get_item_details::{get_item_defaults, get_item_group_defaults};
use erp_transactions::mapper::get_qty_already_mapped;
use erp_transactions::party::find_party_account;
use erp_transactions::payment_schedule::set_payment_schedule;
use erp_transactions::set_missing::set_missing_values;
use erp_transactions::value::{
    date, document, flag, float, precision, put, record, round, rows, rows_mut, set, setting, setting_flag,
    text, throw, to_float,
};
use frappe_core::mapper::{TableMap, get_mapped_doc};
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::method::Method;
use frappe_core::num::cint;
use frappe_core::{Ctx, Registry, Result, Row};

const PATH: &str = "erpnext.buying.doctype.purchase_order.mapper";
const ORDER: &str = "Purchase Order";
const ORDER_ITEM: &str = "Purchase Order Item";
const TAXES: &str = "Purchase Taxes and Charges";

fn txt<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, to_float)
}

fn checked(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(|v| cint(v, 0) != 0)
}

/// `get_qty_already_mapped`: qty per baris order yang sudah ada di `target_doc`.
fn already_mapped(target: Option<&Row>, field: &str) -> BTreeMap<String, f64> {
    target.map_or_else(BTreeMap::new, |row| {
        get_qty_already_mapped(&Value::Object(row.clone()), field, "qty")
    })
}

/// `target_doc` kosong berarti dokumen baru; `reset_value` peta pajak: pajak draf diganti pajak order.
fn reset_taxes(target: Option<Row>) -> Option<Row> {
    target.filter(|row| !row.is_empty()).map(|mut row| {
        row.insert("taxes".into(), Value::Array(Vec::new()));
        row
    })
}

/// Baris `items` Purchase Order, urut `idx`.
fn order_lines(ctx: &mut Ctx<'_>, order: &str) -> Result<Vec<Row>> {
    let filters = [
        ("parent", Value::from(order)),
        ("parentfield", Value::from("items")),
    ];
    ctx.store.find(ORDER_ITEM, &filters)
}

/// `is_unit_price_row`: baris harga satuan (qty 0) pada order yang punya baris seperti itu.
fn is_unit_price_row(line: &Row, has_unit_price_items: bool) -> bool {
    has_unit_price_items && num(line, "qty") == 0.0
}

/// `select_item`: hanya baris `filtered_children` bila daftarnya diisi.
fn is_selected(line: &Row, filtered: &[String]) -> bool {
    filtered.is_empty() || filtered.iter().any(|f| f == txt(line, "name"))
}

/// Order subkontrak dipetakan Python bersama Subcontracting Order/Receipt; belum diport.
fn reject_subcontracted(order: &Row) -> Result<()> {
    if checked(order, "is_subcontracted") {
        return throw(format!(
            "Subcontracted Purchase Order {} is not supported yet",
            txt(order, "name")
        ));
    }
    Ok(())
}

fn into_row(doc: Value) -> Result<Row> {
    match doc {
        Value::Object(row) => Ok(row),
        _ => throw("mapped document must be an object"),
    }
}

/// `PurchaseOrderItem.max_receivable_qty`: qty order ditambah toleransi penerimaan lebih (`get_allowance_for`:
/// milik Item, atau Stock Settings), dibulatkan ke bawah bila UOM harus bilangan bulat.
fn max_receivable_qty(ctx: &mut Ctx<'_>, line: &Row) -> Result<f64> {
    let item = record(ctx, "Item", txt(line, "item_code"))?.unwrap_or(Value::Null);
    let mut allowance = float(&item, "over_delivery_receipt_allowance");
    if allowance == 0.0 {
        allowance = to_float(&setting(
            ctx,
            "Stock Settings",
            "over_delivery_receipt_allowance",
        )?);
    }
    let places = precision(ctx, ORDER_ITEM, "qty");
    let max_qty = round(ctx, num(line, "qty") * (100.0 + allowance) / 100.0, places);
    let whole = record(ctx, "UOM", txt(line, "uom"))?.is_some_and(|u| flag(&u, "must_be_whole_number"));
    Ok(if whole { max_qty.floor() } else { max_qty })
}

/// `get_invoiced_qty_against_po_items` untuk satu baris: qty tertagih Purchase Invoice submit dalam UOM baris order.
/// Retur hanya dihitung bila `update_billed_amount_in_purchase_order`.
fn invoiced_qty(ctx: &mut Ctx<'_>, line: &Row) -> Result<f64> {
    if !ctx.registry.has("Purchase Invoice Item") {
        return Ok(0.0);
    }
    let filters = [
        ("po_detail", Value::from(txt(line, "name"))),
        ("docstatus", Value::from(1)),
    ];
    let mut stock_qty = 0.0;
    for row in ctx.store.find("Purchase Invoice Item", &filters)? {
        let invoice = record(ctx, "Purchase Invoice", txt(&row, "parent"))?.unwrap_or(Value::Null);
        if !flag(&invoice, "is_return") || flag(&invoice, "update_billed_amount_in_purchase_order") {
            stock_qty += num(&row, "qty") * num(&row, "conversion_factor");
        }
    }
    let factor = num(line, "conversion_factor");
    Ok(if factor == 0.0 { 0.0 } else { stock_qty / factor })
}

/// `set_transaction_date_exchange_rate`: kurs yang ikut dari order diganti kurs tanggal posting bila Buying Settings
/// `use_transaction_date_exchange_rate` aktif.
fn set_transaction_date_exchange_rate(ctx: &mut Ctx<'_>, doc: &mut Value) -> Result<()> {
    let currency = text(doc, "currency").to_string();
    let linked = rows(doc, "items")
        .iter()
        .any(|i| set(i, "purchase_receipt").is_some() || set(i, "purchase_invoice").is_some());
    if currency.is_empty()
        || linked
        || !setting_flag(ctx, "Buying Settings", "use_transaction_date_exchange_rate")?
    {
        return Ok(());
    }
    let company = company_currency(ctx, text(doc, "company"))?;
    let on = date(doc, "posting_date").unwrap_or_else(|| ctx.now().date());
    let rate = get_exchange_rate(ctx, &currency, &company, on, Side::Buying)?;
    put(doc, "use_transaction_date_exchange_rate", 1);
    put(doc, "conversion_rate", rate);
    Ok(())
}

/// `set_missing_values` mapper: kurs tanggal transaksi, nilai bawaan dokumen tujuan, pajak dan total, lalu
/// `set_use_serial_batch_fields` dari Stock Settings.
fn set_missing(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value) -> Result<()> {
    set_transaction_date_exchange_rate(ctx, doc)?;
    let supplier = text(doc, "supplier").to_string();
    if record(ctx, "Supplier", &supplier)?.is_some() {
        for message in set_missing_values(ctx, doctype, doc, false)? {
            ctx.msgprint(message);
        }
    }
    let currency = company_currency(ctx, text(doc, "company"))?;
    calculate_value(ctx, doctype, &currency, doc)?;
    if setting_flag(ctx, "Stock Settings", "use_serial_batch_fields")? {
        for row in rows_mut(doc, "items").into_iter().flatten() {
            put(row, "use_serial_batch_fields", 1);
        }
    }
    Ok(())
}

/// `make_purchase_receipt`: Purchase Order submit → draf Purchase Receipt berisi qty yang belum diterima (sampai
/// toleransi penerimaan lebih), tanpa baris drop ship dan baris yang ditutup.
pub fn make_purchase_receipt(
    ctx: &mut Ctx<'_>,
    source_name: &str,
    target_doc: Option<Row>,
    filtered_children: &[String],
) -> Result<Row> {
    let head = record(ctx, ORDER, source_name)?.unwrap_or(Value::Null);
    let unit_price = flag(&head, "has_unit_price_items");
    let mapped = already_mapped(target_doc.as_ref(), "purchase_order_item");
    let mut limits: BTreeMap<String, f64> = BTreeMap::new();
    for line in order_lines(ctx, source_name)? {
        let limit = max_receivable_qty(ctx, &line)?;
        limits.insert(txt(&line, "name").to_string(), limit);
    }
    let limit = |line: &Row| limits.get(txt(line, "name")).copied().unwrap_or(0.0);
    let taken = |line: &Row| mapped.get(txt(line, "name")).copied().unwrap_or(0.0);
    let mut maps = [
        TableMap::new(ORDER, "Purchase Receipt")
            .fields(&[("supplier_warehouse", "supplier_warehouse")])
            .require("docstatus", 1),
        TableMap::new(ORDER_ITEM, "Purchase Receipt Item")
            .fields(&[
                ("name", "purchase_order_item"),
                ("parent", "purchase_order"),
                ("bom", "bom"),
                ("material_request", "material_request"),
                ("material_request_item", "material_request_item"),
                ("sales_order", "sales_order"),
                ("sales_order_item", "sales_order_item"),
                ("wip_composite_asset", "wip_composite_asset"),
            ])
            .when(|line| {
                let open = if is_unit_price_row(line, unit_price) {
                    !mapped.contains_key(txt(line, "name"))
                } else {
                    num(line, "received_qty").abs() + taken(line).abs() < limit(line).abs()
                };
                open && !checked(line, "delivered_by_supplier")
                    && !checked(line, "closed")
                    && is_selected(line, filtered_children)
            })
            .then(|ctx, line, target, order| {
                let received = num(line, "received_qty") + taken(line);
                let ordered = num(line, "qty");
                let qty = if is_unit_price_row(line, unit_price) {
                    ordered
                } else if ordered - received > 0.0 {
                    ordered - received
                } else {
                    let places = precision(ctx, ORDER_ITEM, "qty");
                    round(ctx, (limit(line) - received).max(0.0), places)
                };
                let rate = num(line, "rate");
                target.insert("qty".into(), Value::from(qty));
                target.insert(
                    "stock_qty".into(),
                    Value::from(qty * num(line, "conversion_factor")),
                );
                target.insert("amount".into(), Value::from(qty * rate));
                target.insert(
                    "base_amount".into(),
                    Value::from(qty * rate * num(order, "conversion_rate")),
                );
                Ok(())
            }),
        TableMap::new(TAXES, TAXES),
    ];
    let mapped_doc = get_mapped_doc(ctx, ORDER, source_name, &mut maps, reset_taxes(target_doc))?;
    reject_subcontracted(&mapped_doc.source)?;
    let mut doc = Value::Object(mapped_doc.target);
    set_missing(ctx, "Purchase Receipt", &mut doc)?;
    into_row(doc)
}

/// Cost center baris invoice: milik baris order, lalu Project, lalu `buying_cost_center` Item Default dan
/// Item Group.
fn buying_cost_center(
    ctx: &mut Ctx<'_>,
    line: &Row,
    item_code: &str,
    company: &str,
) -> Result<Option<String>> {
    let own = txt(line, "cost_center");
    if !own.is_empty() {
        return Ok(Some(own.to_string()));
    }
    let project = record(ctx, "Project", txt(line, "project"))?;
    if let Some(center) = project.as_ref().and_then(|p| set(p, "cost_center")) {
        return Ok(Some(center.to_string()));
    }
    let item = document(ctx, "Item", item_code)?.unwrap_or(Value::Null);
    let defaults = get_item_defaults(&item, company);
    if let Some(center) = set(&defaults, "buying_cost_center") {
        return Ok(Some(center.to_string()));
    }
    let group = get_item_group_defaults(ctx, &item, company)?;
    Ok(set(&group, "buying_cost_center").map(str::to_string))
}

/// `make_purchase_invoice` / `get_mapped_purchase_invoice`: Purchase Order submit → draf Purchase Invoice berisi
/// qty yang belum ditagih. Baris yang qty-nya sudah tertagih penuh tetapi nilainya belum ikut dengan qty 0.
pub fn get_mapped_purchase_invoice(
    ctx: &mut Ctx<'_>,
    source_name: &str,
    target_doc: Option<Row>,
    filtered_children: &[String],
) -> Result<Row> {
    let head = record(ctx, ORDER, source_name)?.unwrap_or(Value::Null);
    let unit_price = flag(&head, "has_unit_price_items");
    let mapped = already_mapped(target_doc.as_ref(), "po_detail");
    let places = precision(ctx, ORDER_ITEM, "qty");
    let mut billed: BTreeMap<String, f64> = BTreeMap::new();
    for line in order_lines(ctx, source_name)? {
        let qty = invoiced_qty(ctx, &line)?;
        billed.insert(txt(&line, "name").to_string(), round(ctx, qty, places));
    }
    // `get_billed_and_mapped_qty`
    let done = |line: &Row| {
        let name = txt(line, "name");
        billed.get(name).copied().unwrap_or(0.0) + mapped.get(name).copied().unwrap_or(0.0)
    };
    let mut maps = [
        TableMap::new(ORDER, "Purchase Invoice")
            .fields(&[
                ("party_account_currency", "party_account_currency"),
                ("supplier_warehouse", "supplier_warehouse"),
            ])
            .skip(&["payment_terms_template"])
            .require("docstatus", 1),
        TableMap::new(ORDER_ITEM, "Purchase Invoice Item")
            .fields(&[
                ("name", "po_detail"),
                ("parent", "purchase_order"),
                ("material_request", "material_request"),
                ("material_request_item", "material_request_item"),
                ("wip_composite_asset", "wip_composite_asset"),
            ])
            .when(|line| {
                let fresh = !mapped.contains_key(txt(line, "name"));
                let open = if is_unit_price_row(line, unit_price) {
                    fresh
                } else {
                    // `is_qty_billed_below_amount`: qty sudah tertagih penuh, nilainya belum
                    let below_amount = fresh
                        && num(line, "qty") <= done(line)
                        && num(line, "billed_amt").abs() < num(line, "amount").abs();
                    num(line, "qty") > done(line) || below_amount
                };
                open && !checked(line, "closed") && is_selected(line, filtered_children)
            })
            .then(|ctx, line, target, order| {
                let qty = if is_unit_price_row(line, unit_price) {
                    0.0
                } else {
                    (num(line, "qty") - done(line)).max(0.0)
                };
                target.insert("qty".into(), Value::from(qty));
                let center = buying_cost_center(ctx, line, txt(target, "item_code"), txt(order, "company"))?;
                target.insert("cost_center".into(), center.map_or(Value::Null, Value::from));
                Ok(())
            }),
        TableMap::new(TAXES, TAXES),
    ];
    let mapped_doc = get_mapped_doc(ctx, ORDER, source_name, &mut maps, reset_taxes(target_doc))?;
    reject_subcontracted(&mapped_doc.source)?;
    let supplier = txt(&mapped_doc.source, "supplier").to_string();
    let company = txt(&mapped_doc.source, "company").to_string();
    let mut doc = Value::Object(mapped_doc.target);
    set_missing(ctx, "Purchase Invoice", &mut doc)?;
    if flag(&doc, "allocate_advances_automatically") {
        set_advances(ctx, "Purchase Invoice", &mut doc)?;
    }
    set_payment_schedule(ctx, "Purchase Invoice", &mut doc, false)?;
    let account = find_party_account(ctx, "Supplier", &supplier, &company)?;
    put(&mut doc, "credit_to", account.map_or(Value::Null, Value::from));
    into_row(doc)
}

/// Argumen whitelist kedua mapper.
#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct MapperArgs {
    source_name: String,
    #[serde(default)]
    target_doc: Option<Value>,
    #[serde(default)]
    args: Option<Value>,
}

/// JSON yang boleh dikirim sebagai teks (`frappe.parse_json`).
fn parse_json(value: Option<Value>) -> Result<Value> {
    Ok(match value {
        Some(Value::String(raw)) if raw.trim().is_empty() => Value::Null,
        Some(Value::String(raw)) => serde_json::from_str(&raw)?,
        Some(other) => other,
        None => Value::Null,
    })
}

impl MapperArgs {
    /// `(source_name, target_doc, filtered_children)`.
    fn split(self) -> Result<(String, Option<Row>, Vec<String>)> {
        let target = match parse_json(self.target_doc)? {
            Value::Object(row) => Some(row),
            Value::Null => None,
            _ => return throw("target_doc must be a document"),
        };
        let args = parse_json(self.args)?;
        let filtered = rows(&args, "filtered_children")
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        Ok((self.source_name, target, filtered))
    }
}

/// Mendaftarkan `make_purchase_receipt` dan `make_purchase_invoice` sebagai fungsi whitelist.
pub(crate) fn register(reg: &mut Registry) {
    reg.whitelist(
        &format!("{PATH}.make_purchase_receipt"),
        Method::new(|ctx: &mut Ctx<'_>, args: MapperArgs| {
            let (source, target, filtered) = args.split()?;
            make_purchase_receipt(ctx, &source, target, &filtered)
        }),
    );
    reg.whitelist(
        &format!("{PATH}.make_purchase_invoice"),
        Method::new(|ctx: &mut Ctx<'_>, args: MapperArgs| {
            let (source, target, filtered) = args.split()?;
            get_mapped_purchase_invoice(ctx, &source, target, &filtered)
        }),
    );
}
