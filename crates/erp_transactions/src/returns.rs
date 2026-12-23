//! Retur penjualan dan pembelian (`controllers/sales_and_purchase_return.py`): [`validate_return`], dokumen retur
//! ([`make_return_doc`], TRX-06-001), dan rate barang yang diretur ([`get_rate_for_return`]).
//!
//! Endpoint baca retur (`get_payment_data`, `get_invoice_item_returned_qty`, `is_invoice_returnable`) ada di
//! [`crate::api`].
//!
//! Belum diport:
//! - batas retur per komponen Product Bundle (`validate_returned_bundle_components`);
//! - pembuatan Serial and Batch Bundle untuk retur (hanya field `serial_no`/`batch_no` yang diisi);
//! - `_get_incoming_rate` cadangan untuk item serial/batch (dipakai rate antrean stok biasa).

use std::collections::{HashMap, HashSet};

use erp_stock_core::balance::ValuationMethod;
use erp_stock_core::ledger::{balance_at, outgoing_rate, posting_datetime, valuation_method};
use erp_stock_core::valuation::round_rate;
use frappe_core::mapper::{TableMap, get_mapped_doc};
use frappe_core::meta::chrono::{NaiveDateTime, NaiveTime};
use frappe_core::meta::serde_json::{Map, Value};
use frappe_core::{Ctx, Error, Result, Row, store};

use crate::value::{
    append, date, flag, float, int, precision, put, record, round, rows, rows_mut, set, setting_flag, text,
    throw, truthy,
};

/// Jenis error retur yang melebihi qty dokumen asal (`StockOverReturnError`).
pub const STOCK_OVER_RETURN_ERROR: &str = "StockOverReturnError";

/// DocType yang baris returnya merujuk baris asal lewat `<doctype>_item`.
const ROW_REFERENCE_DOCTYPES: [&str; 5] = [
    "Purchase Receipt",
    "Purchase Invoice",
    "Sales Invoice",
    "POS Invoice",
    "Subcontracting Receipt",
];

/// DocType yang baris returnya boleh mengambil dari gudang barang ditolak.
const REJECTED_WAREHOUSE_RETURN_DOCTYPES: [&str; 2] = ["Purchase Receipt", "Subcontracting Receipt"];

const PURCHASE_DOCTYPES: [&str; 3] = ["Purchase Invoice", "Purchase Receipt", "Subcontracting Receipt"];

const STOCK_LEDGER_ENTRY: &str = "Stock Ledger Entry";

/// Kunci baris dokumen asal: per item, atau per `(item, nama baris)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Item(String),
    Row(String, String),
}

/// Jumlah baris dokumen asal per [`Key`] (`get_ref_item_dict`).
#[derive(Debug, Clone, Default)]
struct Reference {
    qty: f64,
    stock_uom_rate: f64,
    stock_qty: f64,
    rejected_qty: f64,
    received_qty: f64,
    conversion_factor: f64,
}

/// Jumlah yang sudah diretur.
#[derive(Debug, Clone, Default)]
struct Returned {
    qty: f64,
    stock_qty: f64,
    received_qty: f64,
    rejected_qty: f64,
}

/// `frappe.scrub(doctype)`.
fn scrub(doctype: &str) -> String {
    doctype.replace(' ', "_").to_lowercase()
}

/// Field baris retur yang merujuk baris asal (`get_return_reference_field`).
#[must_use]
pub fn return_reference_field(doctype: &str) -> String {
    if ROW_REFERENCE_DOCTYPES.contains(&doctype) {
        format!("{}_item", scrub(doctype))
    } else {
        "dn_detail".to_string()
    }
}

/// `get_return_against_item_fields`.
fn return_against_item_field(voucher_type: &str) -> Result<&'static str> {
    Ok(match voucher_type {
        "Purchase Receipt" => "purchase_receipt_item",
        "Purchase Invoice" => "purchase_invoice_item",
        "Delivery Note" => "dn_detail",
        "Sales Invoice" | "POS Invoice" => "sales_invoice_item",
        "Subcontracting Receipt" => "subcontracting_receipt_item",
        other => return throw(format!("{other} has no return reference field")),
    })
}

fn has_field(ctx: &Ctx<'_>, doctype: &str, field: &str) -> bool {
    ctx.registry.has(doctype) && ctx.doctype(doctype).is_ok_and(|m| m.field(field).is_some())
}

/// Faktor konversi baris; kosong atau nol dianggap 1.
fn factor(row: &Value) -> f64 {
    let factor = float(row, "conversion_factor");
    if factor == 0.0 { 1.0 } else { factor }
}

/// Baris tabel anak `table` milik `parent`, urut `idx`; kosong bila DocType tidak terdaftar.
fn children(ctx: &mut Ctx<'_>, table: &str, parent: &str) -> Result<Vec<Value>> {
    if !ctx.registry.has(table) {
        return Ok(Vec::new());
    }
    let mut found: Vec<Value> = ctx
        .store
        .find(table, &[("parent", Value::from(parent))])?
        .into_iter()
        .map(Value::Object)
        .collect();
    found.sort_by_key(|r| int(r, "idx"));
    Ok(found)
}

/// Retur yang sudah submit atas dokumen `against`.
fn returned_documents(ctx: &mut Ctx<'_>, doctype: &str, against: &str) -> Result<Vec<Value>> {
    let filters = [
        ("return_against", Value::from(against)),
        ("docstatus", Value::from(1)),
        ("is_return", Value::from(1)),
    ];
    Ok(ctx
        .store
        .find(doctype, &filters)?
        .into_iter()
        .map(Value::Object)
        .collect())
}

fn posting_at(doc: &Value) -> Option<NaiveDateTime> {
    let day = date(doc, "posting_date")?;
    let time = NaiveTime::parse_from_str(text(doc, "posting_time"), "%H:%M:%S%.f").ok();
    Some(posting_datetime(day, time))
}

/// `validate_return`: retur dengan `return_against` harus cocok dengan dokumen asal. Dipanggil `validate`
/// controller transaksi; peringatan dikirim lewat `msgprint`.
pub fn validate_return(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<()> {
    if !has_field(ctx, doctype, "is_return") || !flag(doc, "is_return") {
        return Ok(());
    }
    let Some(against) = set(doc, "return_against") else {
        return Ok(());
    };
    validate_return_against(ctx, doctype, doc, against)?;
    validate_returned_items(ctx, doctype, doc, against)?;
    validate_return_warehouse_stock(ctx, doctype, doc, against)
}

fn validate_return_against(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value, against: &str) -> Result<()> {
    let Some(original) = record(ctx, doctype, against)? else {
        return throw(format!("Invalid Return Against: {against}"));
    };
    let (party, label) = if matches!(doctype, "Sales Invoice" | "Delivery Note") {
        ("customer", "Customer")
    } else {
        ("supplier", "Supplier")
    };
    if text(&original, party) != text(doc, party) {
        return throw(format!(
            "The {label} {} does not match with the {label} {} in the {doctype} {against}",
            text(doc, party),
            text(&original, party)
        ));
    }
    if text(&original, "company") != text(doc, "company") || int(&original, "docstatus") != 1 {
        return Ok(());
    }
    if let (Some(at), Some(original_at)) = (posting_at(doc), posting_at(&original)) {
        if at < original_at {
            return throw(format!("Posting timestamp must be after {original_at}"));
        }
    }
    if text(doc, "currency") != text(&original, "currency") {
        return throw(format!(
            "Currency must be same as {doctype} {against} ({})",
            text(&original, "currency")
        ));
    }
    if float(doc, "conversion_rate") != float(&original, "conversion_rate") {
        return throw(format!(
            "Exchange Rate must be same as {doctype} {against} ({})",
            float(&original, "conversion_rate")
        ));
    }
    if doctype == "Sales Invoice" && flag(doc, "update_stock") && !flag(&original, "update_stock") {
        return throw(format!(
            "'Update Stock' cannot be checked because items are not delivered via {against}"
        ));
    }
    Ok(())
}

fn add_reference(valid: &mut HashMap<Key, Reference>, key: Key, row: &Value, purchase: bool) {
    let entry = valid.entry(key).or_insert_with(|| Reference {
        conversion_factor: factor(row),
        ..Reference::default()
    });
    entry.qty += float(row, "qty");
    entry.stock_qty += float(row, "stock_qty");
    entry.stock_uom_rate = entry.stock_uom_rate.max(float(row, "rate") / factor(row));
    if purchase {
        entry.received_qty += float(row, "received_qty");
        entry.rejected_qty += float(row, "rejected_qty");
    }
}

/// Baris dokumen asal (termasuk Packed Item) dikelompokkan per item dan per baris.
fn reference_items(ctx: &mut Ctx<'_>, doctype: &str, against: &str) -> Result<HashMap<Key, Reference>> {
    let purchase = PURCHASE_DOCTYPES.contains(&doctype);
    let mut valid = HashMap::new();
    for mut row in children(ctx, &format!("{doctype} Item"), against)? {
        let stock_qty = float(&row, "qty") * factor(&row);
        put(&mut row, "stock_qty", stock_qty);
        let item = text(&row, "item_code").to_string();
        let key = Key::Row(item.clone(), text(&row, "name").to_string());
        add_reference(&mut valid, key, &row, purchase);
        if doctype == "Delivery Note" {
            add_reference(&mut valid, Key::Item(item), &row, purchase);
        }
    }
    if matches!(doctype, "Delivery Note" | "Sales Invoice") {
        for packed in children(ctx, "Packed Item", against)? {
            let mut row = Value::Object(Map::new());
            put(&mut row, "qty", float(&packed, "qty"));
            put(&mut row, "stock_qty", float(&packed, "qty"));
            let key = Key::Item(text(&packed, "item_code").to_string());
            add_reference(&mut valid, key, &row, false);
        }
    }
    Ok(valid)
}

/// `get_already_returned_items`.
fn already_returned(ctx: &mut Ctx<'_>, doctype: &str, against: &str) -> Result<HashMap<Key, Returned>> {
    let field = return_reference_field(doctype);
    let child = format!("{doctype} Item");
    let delivery = doctype == "Delivery Note";
    let mut found: HashMap<Key, Returned> = HashMap::new();
    for parent in returned_documents(ctx, doctype, against)? {
        let name = text(&parent, "name").to_string();
        for row in children(ctx, &child, &name)? {
            let factor = float(&row, "conversion_factor");
            let qty = float(&row, "qty").abs();
            // Delivery Note tanpa `dn_detail` dihitung dari `stock_qty` tersimpan.
            let mut stock_qty = if delivery && text(&row, "dn_detail").is_empty() {
                float(&row, "stock_qty").abs()
            } else {
                qty * factor
            };
            let mut rejected_qty = float(&row, "rejected_qty").abs() * factor;
            if REJECTED_WAREHOUSE_RETURN_DOCTYPES.contains(&doctype)
                && flag(&row, "return_qty_from_rejected_warehouse")
            {
                rejected_qty += stock_qty;
                stock_qty = 0.0;
            }
            let item = text(&row, "item_code").to_string();
            let entry = found
                .entry(Key::Row(item.clone(), text(&row, &field).to_string()))
                .or_default();
            entry.qty += qty;
            entry.stock_qty += stock_qty;
            entry.received_qty += float(&row, "received_qty").abs() * factor;
            entry.rejected_qty += rejected_qty;
            if delivery {
                let total = found.entry(Key::Item(item)).or_default();
                total.qty += qty;
                total.stock_qty += stock_qty;
            }
        }
        if delivery {
            for packed in children(ctx, "Packed Item", &name)? {
                if text(&packed, "parenttype") != "Delivery Note" {
                    continue;
                }
                let total = found
                    .entry(Key::Item(text(&packed, "item_code").to_string()))
                    .or_default();
                total.qty += float(&packed, "qty").abs();
                total.stock_qty += float(&packed, "qty").abs();
            }
        }
    }
    Ok(found)
}

/// `get_counted_stock_qty`: Delivery Note tanpa `dn_detail` memakai stock qty yang disimpan barisnya.
fn counted_stock_qty(ctx: &mut Ctx<'_>, doctype: &str, row: &Value) -> Result<f64> {
    let stock_qty = (float(row, "qty") * factor(row)).abs();
    if doctype != "Delivery Note" || !text(row, "dn_detail").is_empty() {
        return Ok(stock_qty);
    }
    if setting_flag(ctx, "Stock Settings", "allow_to_edit_stock_uom_qty_for_sales")? {
        let places = precision(ctx, "Delivery Note Item", "stock_qty");
        return Ok(round(ctx, stock_qty, places));
    }
    Ok(stock_qty)
}

/// `round_down`: bulatkan ke bawah pada presisi, mengabaikan derau float.
fn round_down(ctx: &Ctx<'_>, value: f64, places: u32) -> f64 {
    let factor = 10_f64.powi(i32::try_from(places).unwrap_or(9));
    round(ctx, value * factor, 6).floor() / factor
}

fn column_label(column: &str) -> &'static str {
    match column {
        "stock_qty" => "Stock Qty",
        "received_qty" => "Received Qty",
        _ => "Rejected Qty",
    }
}

/// `validate_quantity`: qty baris retur tidak boleh melebihi yang tersisa, diperiksa dalam satuan terhalus.
fn validate_quantity(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    key: &Key,
    row: &Value,
    reference: &Reference,
    returned: Option<&Returned>,
) -> Result<()> {
    let update_stock = flag(doc, "update_stock");
    let from_rejected = flag(row, "return_qty_from_rejected_warehouse");
    let tracks_split = matches!(doctype, "Purchase Receipt" | "Subcontracting Receipt")
        || (doctype == "Purchase Invoice" && update_stock);
    let mut columns = vec!["stock_qty"];
    if tracks_split {
        columns.push("received_qty");
        if !from_rejected {
            columns.push("rejected_qty");
        }
    }
    let returned = returned.cloned().unwrap_or_default();
    let returns_nothing = float(row, "qty") == 0.0 && float(row, "rejected_qty") == 0.0;

    // Invoice tanpa Update Stock menagih dalam satuan barisnya.
    let bills_in_row_uom = matches!(doctype, "Purchase Invoice" | "Sales Invoice") && !update_stock;
    let uom_factor = if bills_in_row_uom {
        factor(row)
    } else if doctype == "Delivery Note" && matches!(key, Key::Item(_)) {
        1.0
    } else {
        factor(row).min(1.0)
    };
    let child = format!("{doctype} Item");
    let field = if update_stock && uom_factor == 1.0 {
        "stock_qty"
    } else {
        "qty"
    };
    let places = precision(ctx, &child, field);

    for column in columns {
        let returned_column = if from_rejected && REJECTED_WAREHOUSE_RETURN_DOCTYPES.contains(&doctype) {
            "rejected_qty"
        } else {
            column
        };
        let returned_qty = match returned_column {
            "stock_qty" => returned.stock_qty,
            "received_qty" => returned.received_qty,
            _ => returned.rejected_qty,
        };
        let original = match column {
            "stock_qty" => reference.stock_qty,
            "received_qty" => reference.received_qty,
            _ => reference.rejected_qty,
        };
        let (reference_qty, current) = if column == "stock_qty" && !from_rejected {
            let mut current = float(row, "qty") * factor(row);
            if current < 0.0 {
                current = -counted_stock_qty(ctx, doctype, row)?;
            }
            (original, current)
        } else if from_rejected {
            let current = if column == "stock_qty" {
                float(row, "qty") * factor(row)
            } else {
                float(row, column) * factor(row)
            };
            (reference.rejected_qty * reference.conversion_factor, current)
        } else {
            (
                original * reference.conversion_factor,
                float(row, column) * factor(row),
            )
        };
        let reference_qty = reference_qty / uom_factor;
        let returned_qty = returned_qty / uom_factor;
        let current = current / uom_factor;
        // Qty tagihan yang dikonversi ke satuan baris dibulatkan ke bawah agar retur tidak melebihinya.
        let billed = if bills_in_row_uom {
            round_down(ctx, reference_qty, places)
        } else {
            round(ctx, reference_qty, places)
        };
        let max_returnable = round(ctx, billed - returned_qty, places);
        if reference_qty == 0.0 && current == 0.0 {
            continue;
        }
        let item = text(row, "item_code");
        if current > 0.0 {
            return throw(format!(
                "{} must be negative in return document",
                column_label(column)
            ));
        }
        if round(ctx, returned_qty, places) >= billed && returns_nothing {
            return Err(Error::validation_kind(
                STOCK_OVER_RETURN_ERROR,
                format!("Item {item} has already been returned"),
            ));
        }
        if round(ctx, returned_qty + current.abs(), places) > billed {
            return Err(Error::validation_kind(
                STOCK_OVER_RETURN_ERROR,
                format!(
                    "Row # {}: Cannot return more than {max_returnable} for Item {item}",
                    int(row, "idx")
                ),
            ));
        }
    }
    Ok(())
}

/// `add_returned_row`: baris yang lolos dihitung agar baris berikutnya melihatnya.
fn add_returned_row(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    key: Key,
    row: &Value,
    returned: &mut HashMap<Key, Returned>,
) -> Result<()> {
    let mut stock_qty = counted_stock_qty(ctx, doctype, row)?;
    let mut rejected_qty = float(row, "rejected_qty").abs() * factor(row);
    if REJECTED_WAREHOUSE_RETURN_DOCTYPES.contains(&doctype)
        && flag(row, "return_qty_from_rejected_warehouse")
    {
        rejected_qty += stock_qty;
        stock_qty = 0.0;
    }
    let entry = returned.entry(key).or_default();
    entry.qty += float(row, "qty").abs();
    entry.stock_qty += stock_qty;
    entry.received_qty += float(row, "received_qty").abs() * factor(row);
    entry.rejected_qty += rejected_qty;
    Ok(())
}

fn validate_returned_items(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value, against: &str) -> Result<()> {
    let valid = reference_items(ctx, doctype, against)?;
    let mut returned = already_returned(ctx, doctype, against)?;
    let warehouse_mandatory =
        !matches!(doctype, "Purchase Invoice" | "Sales Invoice") || flag(doc, "update_stock");
    let field = format!("{}_item", scrub(doctype));
    let purchase = PURCHASE_DOCTYPES.contains(&doctype);
    let mut items_returned = false;

    for row in rows(doc, "items") {
        let item = text(row, "item_code");
        let idx = int(row, "idx");
        let mut key = Key::Item(item.to_string());
        let mut strict = false;
        if ROW_REFERENCE_DOCTYPES.contains(&doctype) {
            if let Some(reference) = set(row, &field) {
                key = Key::Row(item.to_string(), reference.to_string());
                strict = true;
            }
        } else if doctype == "Delivery Note" {
            if let Some(reference) = set(row, "dn_detail") {
                key = Key::Row(item.to_string(), reference.to_string());
            }
            strict = true;
        }

        if !item.is_empty() && (float(row, "qty") <= 0.0 || float(row, "received_qty") <= 0.0) {
            match valid.get(&key) {
                None => {
                    let message =
                        format!("Row # {idx}: Returned Item {item} does not exist in {doctype} {against}");
                    if strict {
                        return throw(message);
                    }
                    ctx.msgprint(message);
                }
                Some(reference) => {
                    validate_quantity(ctx, doctype, doc, &key, row, reference, returned.get(&key))?;
                    // Semua retur item di Delivery Note juga dibatasi total yang dikirim.
                    let total = Key::Item(item.to_string());
                    if doctype == "Delivery Note" && key != total {
                        if let Some(reference) = valid.get(&total) {
                            validate_quantity(
                                ctx,
                                doctype,
                                doc,
                                &total,
                                row,
                                reference,
                                returned.get(&total),
                            )?;
                            add_returned_row(ctx, doctype, total, row, &mut returned)?;
                        }
                    }
                    add_returned_row(ctx, doctype, key, row, &mut returned)?;

                    let places = precision(ctx, &format!("{doctype} Item"), "rate");
                    let limit = reference.stock_uom_rate * factor(row);
                    if reference.stock_uom_rate != 0.0
                        && round(ctx, float(row, "rate"), places) > round(ctx, limit, places)
                        && matches!(doctype, "Delivery Note" | "Sales Invoice")
                        && valuation_method(ctx, item, text(doc, "company"))?
                            != ValuationMethod::MovingAverage
                    {
                        return throw(format!(
                            "Row # {idx}: Rate cannot be greater than the rate used in {doctype} {against}"
                        ));
                    }
                    if warehouse_mandatory
                        && text(row, "warehouse").is_empty()
                        && record(ctx, "Item", item)?.is_some_and(|i| flag(&i, "is_stock_item"))
                    {
                        return throw("Warehouse is mandatory");
                    }
                }
            }
            if purchase || matches!(doctype, "Sales Invoice" | "Delivery Note" | "POS Invoice") {
                if float(row, "qty") < 0.0
                    || float(row, "received_qty") < 0.0
                    || float(row, "rejected_qty") < 0.0
                {
                    items_returned = true;
                }
            } else {
                items_returned = true;
            }
        } else if !text(row, "item_name").is_empty() && (!purchase || float(row, "qty") < 0.0) {
            // Baris tanpa item_code: pada pembelian hanya qty negatif yang berarti retur.
            items_returned = true;
        }
    }
    if !items_returned {
        return throw("At least one item should be entered with negative quantity in return document");
    }
    Ok(())
}

/// Gudang baris penerimaan bila baris retur mengambil stok FIFO/LIFO dari gudang lain, per `idx`.
fn moved_rows(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    against: &str,
) -> Result<HashMap<i64, Vec<String>>> {
    let receipt_rows = children(ctx, &format!("{doctype} Item"), against)?;
    let field = return_against_item_field(doctype)?;
    let mut moved = HashMap::new();
    for row in rows(doc, "items") {
        let (item, warehouse) = (text(row, "item_code"), text(row, "warehouse"));
        if float(row, "qty") >= 0.0 || item.is_empty() || warehouse.is_empty() {
            continue;
        }
        let Some(master) = record(ctx, "Item", item)? else {
            continue;
        };
        if !flag(&master, "is_stock_item")
            || flag(&master, "has_serial_no")
            || flag(&master, "has_batch_no")
            || valuation_method(ctx, item, text(doc, "company"))? == ValuationMethod::MovingAverage
        {
            continue;
        }
        // Baris tambahan manual tanpa rujukan dicocokkan dengan baris penerimaan itemnya.
        let reference = text(row, field);
        let mut warehouses = Vec::new();
        for receipt in &receipt_rows {
            let matches = text(receipt, "name") == reference
                || (reference.is_empty() && text(receipt, "item_code") == item);
            if !matches {
                continue;
            }
            for key in ["warehouse", "rejected_warehouse"] {
                if let Some(value) = set(receipt, key) {
                    warehouses.push(value.to_string());
                }
            }
        }
        if !warehouses.is_empty() && !warehouses.iter().any(|w| w == warehouse) {
            moved.insert(int(row, "idx"), warehouses);
        }
    }
    Ok(moved)
}

/// Retur pembelian dari gudang yang tidak diisi baris penerimaan ditolak bila gudang itu tidak menyimpan qty-nya
/// pada rate penerimaan.
fn validate_return_warehouse_stock(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    against: &str,
) -> Result<()> {
    if int(doc, "docstatus") != 1 || !matches!(doctype, "Purchase Receipt" | "Purchase Invoice") {
        return Ok(());
    }
    if doctype == "Purchase Invoice" && !flag(doc, "update_stock") {
        return Ok(());
    }
    let moved = moved_rows(ctx, doctype, doc, against)?;
    if moved.is_empty() {
        return Ok(());
    }
    let stock: HashSet<(&str, &str)> = rows(doc, "items")
        .iter()
        .filter(|r| moved.contains_key(&int(r, "idx")))
        .map(|r| (text(r, "item_code"), text(r, "warehouse")))
        .collect();
    let mut taking: Vec<&Value> = rows(doc, "items")
        .iter()
        .filter(|r| float(r, "qty") < 0.0 && stock.contains(&(text(r, "item_code"), text(r, "warehouse"))))
        .collect();
    // Baris dari gudang penerimaannya sendiri mengambil lot penerimaan lebih dulu.
    taking.sort_by_key(|r| moved.contains_key(&int(r, "idx")));

    let places = precision(ctx, &format!("{doctype} Item"), "stock_qty");
    let mut left: HashMap<(String, String, u64), f64> = HashMap::new();
    for row in taking {
        let (item, warehouse) = (text(row, "item_code"), text(row, "warehouse"));
        let args = RateArgs {
            voucher_type: doctype,
            voucher_no: text(doc, "name"),
            item_code: item,
            return_against: Some(against),
            item_row: Some(row),
            ..RateArgs::default()
        };
        let rate = round_rate(get_rate_for_return(ctx, &args)?);
        let key = (item.to_string(), warehouse.to_string(), rate.to_bits());
        let held = match left.get(&key) {
            Some(held) => *held,
            None => match posting_at(doc) {
                Some(at) => balance_at(ctx, item, warehouse, at)?
                    .queue
                    .iter()
                    .filter(|bin| round_rate(bin[1]) == rate)
                    .map(|bin| bin[0])
                    .sum(),
                None => 0.0,
            },
        };
        let conversion = if text(row, "uom") == text(row, "stock_uom") {
            1.0
        } else {
            factor(row)
        };
        let remaining = held - round(ctx, float(row, "qty") * conversion, places).abs();
        left.insert(key, remaining);
        if let Some(receipts) = moved.get(&int(row, "idx")) {
            if round(ctx, remaining, places) < 0.0 {
                return throw(format!(
                    "Row #{}: {warehouse} does not hold enough of item {item} at the rate of {rate}, at which \
                     {against} received it. Move the goods back to {} and return them from there.",
                    int(row, "idx"),
                    receipts.first().map_or("", String::as_str)
                ));
            }
        }
    }
    Ok(())
}

/// Argumen [`get_rate_for_return`].
#[derive(Debug, Clone, Copy, Default)]
pub struct RateArgs<'a> {
    /// DocType voucher retur.
    pub voucher_type: &'a str,
    /// Nama voucher retur.
    pub voucher_no: &'a str,
    /// Item yang diretur.
    pub item_code: &'a str,
    /// Dokumen asal; dibaca dari voucher bila `None`.
    pub return_against: Option<&'a str>,
    /// Baris retur (atau baris Packed Item).
    pub item_row: Option<&'a Value>,
    /// Nama baris voucher.
    pub voucher_detail_no: Option<&'a str>,
    /// Stock Ledger Entry yang sedang dibuat.
    pub sle: Option<&'a Value>,
}

/// Packed Item dan ledger dibedakan per bundle, selain itu per gudang.
fn same_location(row: &Value, sle: &Value) -> bool {
    match set(sle, "serial_and_batch_bundle") {
        Some(bundle) => text(row, "serial_and_batch_bundle") == bundle,
        None => text(row, "warehouse") == text(sle, "warehouse"),
    }
}

fn packed_rows(ctx: &mut Ctx<'_>, detail: &str, item_code: &str) -> Result<Vec<Value>> {
    if !ctx.registry.has("Packed Item") {
        return Ok(Vec::new());
    }
    let filters = [
        ("parent_detail_docname", Value::from(detail)),
        ("item_code", Value::from(item_code)),
    ];
    Ok(ctx
        .store
        .find("Packed Item", &filters)?
        .into_iter()
        .map(Value::Object)
        .collect())
}

fn outgoing_value_rate(sle: &Value) -> f64 {
    let qty = float(sle, "actual_qty");
    if qty == 0.0 {
        0.0
    } else {
        (float(sle, "stock_value_difference") / qty).abs()
    }
}

/// `get_rate_for_returned_packed_item`: rate baris Packed Item pengiriman yang dibalik, rata-rata per qty.
fn returned_packed_rate(ctx: &mut Ctx<'_>, args: &RateArgs<'_>, against: &str) -> Result<Option<f64>> {
    if against.is_empty()
        || !matches!(args.voucher_type, "Delivery Note" | "Sales Invoice")
        || !ctx.registry.has(STOCK_LEDGER_ENTRY)
    {
        return Ok(None);
    }
    let returned: Vec<Value> = match (args.item_row, args.sle) {
        (Some(row), _) if text(row, "doctype") == "Packed Item" => vec![row.clone()],
        (Some(_), _) | (None, None) => Vec::new(),
        (None, Some(sle)) => packed_rows(ctx, text(sle, "voucher_detail_no"), text(sle, "item_code"))?
            .into_iter()
            .filter(|r| float(r, "qty") != 0.0 && same_location(r, sle))
            .collect(),
    };
    let mut total = 0.0;
    let mut weighted = 0.0;
    let mut found = false;
    for row in &returned {
        let Some(delivered) = set(row, "return_against_packed_item") else {
            continue;
        };
        let qty = match float(row, "qty").abs() {
            q if q == 0.0 => 1.0,
            q => q,
        };
        total += qty;
        let Some(packed) = record(ctx, "Packed Item", delivered)? else {
            continue;
        };
        if text(&packed, "parent") != against {
            continue;
        }
        let filters = [
            ("voucher_type", Value::from(args.voucher_type)),
            ("voucher_no", Value::from(against)),
            (
                "voucher_detail_no",
                Value::from(text(&packed, "parent_detail_docname")),
            ),
            ("item_code", Value::from(text(&packed, "item_code"))),
            ("is_cancelled", Value::from(0)),
        ];
        let entry = ctx
            .store
            .find(STOCK_LEDGER_ENTRY, &filters)?
            .into_iter()
            .map(Value::Object)
            .find(|sle| {
                let bundle = text(&packed, "serial_and_batch_bundle");
                text(sle, "serial_and_batch_bundle") == bundle
                    && (!bundle.is_empty() || text(sle, "warehouse") == text(&packed, "warehouse"))
            });
        if let Some(sle) = entry {
            weighted += outgoing_value_rate(&sle) * qty;
            found = true;
        }
    }
    Ok((found && total != 0.0).then(|| weighted / total))
}

/// `get_incoming_rate_of_return_row`: rate yang diisi di baris retur.
fn return_row_rate(ctx: &mut Ctx<'_>, args: &RateArgs<'_>, against: &str) -> Result<Option<f64>> {
    let detail = args.voucher_detail_no.unwrap_or("");
    let row = record(ctx, &format!("{} Item", args.voucher_type), detail)?;
    if let (Some(row), Some(sle)) = (&row, args.sle) {
        if against.is_empty() && text(row, "item_code") != text(sle, "item_code") {
            let packed: Vec<Value> = packed_rows(ctx, detail, text(sle, "item_code"))?
                .into_iter()
                .filter(|r| same_location(r, sle))
                .collect();
            let qty: f64 = packed.iter().map(|r| float(r, "qty")).sum();
            if packed.is_empty() || qty == 0.0 {
                return Ok(None);
            }
            let value: f64 = packed
                .iter()
                .map(|r| float(r, "qty") * float(r, "incoming_rate"))
                .sum();
            return Ok(Some(value / qty));
        }
    }
    Ok(row.and_then(|r| {
        r.get("incoming_rate")
            .filter(|v| !v.is_null())
            .map(|_| float(&r, "incoming_rate"))
    }))
}

/// Filter Stock Ledger Entry dokumen asal (`get_filters`).
fn rate_filters(ctx: &mut Ctx<'_>, args: &RateArgs<'_>, against: &str) -> Result<Vec<(&'static str, Value)>> {
    let field = return_against_item_field(args.voucher_type)?;
    let child = format!("{} Item", args.voucher_type);
    let detail = args.voucher_detail_no.unwrap_or("");
    let reference = match args.item_row {
        Some(row) => text(row, field).to_string(),
        None => record(ctx, &child, detail)?.map_or_else(String::new, |r| text(&r, field).to_string()),
    };
    let mut filters = vec![
        ("voucher_type", Value::from(args.voucher_type)),
        ("voucher_no", Value::from(against)),
        ("item_code", Value::from(args.item_code)),
    ];
    if !reference.is_empty() {
        filters.push(("voucher_detail_no", Value::from(reference.as_str())));
    }
    let mut warehouse = args.sle.map_or("", |s| text(s, "warehouse")).to_string();
    if PURCHASE_DOCTYPES.contains(&args.voucher_type) && (args.item_row.is_some() || !warehouse.is_empty()) {
        let mut originals = Vec::new();
        if !reference.is_empty() {
            if let Some(original) = record(ctx, &child, &reference)? {
                if int(&original, "docstatus") == 1 {
                    for key in ["warehouse", "rejected_warehouse"] {
                        if let Some(value) = set(&original, key) {
                            originals.push(value.to_string());
                        }
                    }
                }
            }
        }
        if let Some(row) = args.item_row {
            // Baris tanpa qty diterima kembali pada rate gudang barang ditolak.
            let key = if float(row, "qty") == 0.0 && float(row, "rejected_qty") != 0.0 {
                "rejected_warehouse"
            } else {
                "warehouse"
            };
            warehouse = text(row, key).to_string();
        }
        if !warehouse.is_empty() && originals.contains(&warehouse) {
            filters.push(("warehouse", Value::from(warehouse.as_str())));
        }
    }
    if args.voucher_type == "Subcontracting Receipt" && !reference.is_empty() {
        let row = match args.item_row {
            Some(row) => Some(row.clone()),
            None => record(ctx, &child, detail)?,
        };
        if let Some(row) = row {
            if warehouse == text(&row, "warehouse") {
                if let Some(original) = record(ctx, &child, &reference)? {
                    // Qty ditolak yang dikembalikan punya entri sendiri di gudang barang ditolak.
                    let rejected = flag(&row, "return_qty_from_rejected_warehouse")
                        && !warehouse.is_empty()
                        && warehouse == text(&original, "rejected_warehouse");
                    let key = if rejected {
                        "rejected_warehouse"
                    } else {
                        "warehouse"
                    };
                    filters.retain(|(name, _)| *name != "warehouse");
                    filters.push(("warehouse", Value::from(text(&original, key))));
                }
            }
        }
    }
    Ok(filters)
}

/// Retur mandiri dengan batch kedaluwarsa dinilai nol (`set_zero_rate_for_expired_batch`).
fn zero_rate_for_expired_batch(ctx: &mut Ctx<'_>, args: &RateArgs<'_>) -> Result<bool> {
    if !matches!(args.voucher_type, "Sales Invoice" | "Delivery Note")
        || !setting_flag(ctx, "Selling Settings", "set_zero_rate_for_expired_batch")?
    {
        return Ok(false);
    }
    let Some(item) = record(ctx, "Item", args.item_code)? else {
        return Ok(false);
    };
    if !flag(&item, "has_batch_no") || !flag(&item, "has_expiry_date") {
        return Ok(false);
    }
    let child = format!("{} Item", args.voucher_type);
    let detail = args.voucher_detail_no.unwrap_or("");
    let Some(row) = record(ctx, &child, detail)? else {
        return Ok(false);
    };
    let Some(batch) = record(ctx, "Batch", text(&row, "batch_no"))? else {
        return Ok(false);
    };
    let posting = args.sle.and_then(|s| date(s, "posting_date"));
    let expired = matches!((posting, date(&batch, "expiry_date")), (Some(p), Some(e)) if p > e);
    if expired {
        let mut update = Row::new();
        update.insert("name".into(), Value::from(detail));
        update.insert("incoming_rate".into(), Value::from(0));
        ctx.store.update(&child, update)?;
    }
    Ok(expired)
}

/// `get_rate_for_return`: rate barang yang diretur, dari Stock Ledger Entry dokumen asal.
pub fn get_rate_for_return(ctx: &mut Ctx<'_>, args: &RateArgs<'_>) -> Result<f64> {
    let against = match args.return_against {
        Some(against) => against.to_string(),
        None => record(ctx, args.voucher_type, args.voucher_no)?
            .map_or_else(String::new, |d| text(&d, "return_against").to_string()),
    };
    let filters = rate_filters(ctx, args, &against)?;
    if against.is_empty() && zero_rate_for_expired_batch(ctx, args)? {
        return Ok(0.0);
    }
    let sales = matches!(args.voucher_type, "Sales Invoice" | "Delivery Note");
    let mut rate = match returned_packed_rate(ctx, args, &against)? {
        Some(rate) => rate,
        None if ctx.registry.has(STOCK_LEDGER_ENTRY) => {
            let latest = ctx
                .store
                .find(STOCK_LEDGER_ENTRY, &filters)?
                .into_iter()
                .map(Value::Object)
                .max_by(|a, b| text(a, "creation").cmp(text(b, "creation")));
            latest.map_or(0.0, |sle| {
                if PURCHASE_DOCTYPES.contains(&args.voucher_type) {
                    float(&sle, "incoming_rate")
                } else {
                    outgoing_value_rate(&sle)
                }
            })
        }
        None => 0.0,
    };
    if sales && (rate == 0.0 || against.is_empty()) {
        match return_row_rate(ctx, args, &against)? {
            Some(value) => rate = value,
            None => {
                if let Some(sle) = args.sle {
                    if let Some(at) = posting_at(sle) {
                        rate = outgoing_rate(
                            ctx,
                            text(sle, "item_code"),
                            text(sle, "warehouse"),
                            text(sle, "company"),
                            at,
                            float(sle, "actual_qty"),
                        )?;
                    }
                }
            }
        }
    }
    Ok(rate)
}

/// Jumlah retur atas satu baris asal (`get_returned_qty_map_for_row`).
#[derive(Debug, Clone, Copy, Default)]
struct RowReturns {
    stock_qty: f64,
    qty_in_stock_uom: f64,
    rejected_qty_in_stock_uom: f64,
}

fn returns_for_row(ctx: &mut Ctx<'_>, doctype: &str, parent: &Value, row_name: &str) -> Result<RowReturns> {
    let field = if doctype == "Delivery Note" {
        "dn_detail".to_string()
    } else {
        format!("{}_item", scrub(doctype))
    };
    let party = if PURCHASE_DOCTYPES.contains(&doctype) {
        "supplier"
    } else {
        "customer"
    };
    let child = format!("{doctype} Item");
    let mut sum = RowReturns::default();
    for returned in returned_documents(ctx, doctype, text(parent, "name"))? {
        if text(&returned, party) != text(parent, party) {
            continue;
        }
        for row in children(ctx, &child, text(&returned, "name"))? {
            if text(&row, &field) != row_name {
                continue;
            }
            let conversion = float(&row, "conversion_factor");
            sum.stock_qty += float(&row, "stock_qty").abs();
            sum.qty_in_stock_uom += float(&row, "qty").abs() * conversion;
            sum.rejected_qty_in_stock_uom += float(&row, "rejected_qty").abs() * conversion;
        }
    }
    Ok(sum)
}

/// Jumlah retur per gudang (`get_returned_qty_map_for_purchase_flow`).
#[derive(Debug, Clone, Copy, Default)]
struct WarehouseReturns {
    stock_qty: f64,
    qty_in_stock_uom: f64,
}

fn returns_by_warehouse(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    parent: &Value,
    row_name: &str,
) -> Result<HashMap<String, WarehouseReturns>> {
    let field = format!("{}_item", scrub(doctype));
    let child = format!("{doctype} Item");
    let mut map: HashMap<String, WarehouseReturns> = HashMap::new();
    for returned in returned_documents(ctx, doctype, text(parent, "name"))? {
        if text(&returned, "supplier") != text(parent, "supplier") {
            continue;
        }
        for row in children(ctx, &child, text(&returned, "name"))? {
            if text(&row, &field) != row_name {
                continue;
            }
            let conversion = float(&row, "conversion_factor");
            if let Some(warehouse) = set(&row, "warehouse") {
                let entry = map.entry(warehouse.to_string()).or_default();
                entry.stock_qty += float(&row, "stock_qty").abs();
                entry.qty_in_stock_uom += float(&row, "qty").abs() * conversion;
            }
            if let Some(warehouse) = set(&row, "rejected_warehouse") {
                let entry = map.entry(warehouse.to_string()).or_default();
                entry.stock_qty += (float(&row, "rejected_qty") * conversion).abs();
                entry.qty_in_stock_uom += float(&row, "rejected_qty").abs() * conversion;
            }
        }
    }
    Ok(map)
}

/// `get_stock_qty_left_to_return`.
fn stock_left(row: &Value, returned_in_stock_uom: f64, field: &str) -> f64 {
    float(row, field) * factor(row) - returned_in_stock_uom
}

/// `fits_in_uom`: satuan baris menampung `stock_qty` dengan tepat.
fn fits_in_uom(ctx: &mut Ctx<'_>, child: &str, row: &Value, stock_qty: f64) -> Result<bool> {
    let uom = text(row, "uom");
    if uom.is_empty() || uom == text(row, "stock_uom") {
        return Ok(true);
    }
    let conversion = factor(row);
    let places = precision(ctx, child, "qty");
    let qty = round(ctx, stock_qty / conversion, places);
    if record(ctx, "UOM", uom)?.is_some_and(|u| flag(&u, "must_be_whole_number")) && qty.fract() != 0.0 {
        return Ok(false);
    }
    let places = precision(ctx, child, "stock_qty");
    Ok(round(ctx, qty * conversion, places) == round(ctx, stock_qty, places))
}

/// `set_qty_left_to_return`: dalam satuan baris bila muat, selain itu pindah ke satuan stok beserta harga per
/// satuannya.
fn set_qty_left(ctx: &mut Ctx<'_>, child: &str, row: &mut Value, left: &[(&str, f64)]) -> Result<()> {
    let mut fits = true;
    for (_, stock_qty) in left {
        fits &= fits_in_uom(ctx, child, row, *stock_qty)?;
    }
    if !fits {
        let conversion = factor(row);
        let mut fields = vec!["rate", "price_list_rate", "discount_amount", "rate_with_margin"];
        if text(row, "margin_type") == "Amount" {
            fields.push("margin_rate_or_amount");
        }
        for field in fields {
            let places = precision(ctx, child, field);
            let value = round(ctx, float(row, field) / conversion, places);
            put(row, field, value);
        }
        let stock_uom = text(row, "stock_uom").to_string();
        put(row, "uom", stock_uom);
        put(row, "conversion_factor", 1);
    }
    let conversion = factor(row);
    for (field, stock_qty) in left {
        let places = precision(ctx, child, field);
        let value = -round(ctx, stock_qty / conversion, places);
        put(row, field, value);
    }
    Ok(())
}

/// `get_serial_nos`.
fn serial_nos(raw: &str) -> Vec<String> {
    raw.replace(',', "\n")
        .split('\n')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn copy(target: &mut Value, source: &Value, fields: &[&str]) {
    for field in fields {
        put(target, field, source.get(*field).cloned().unwrap_or(Value::Null));
    }
}

/// Nilai yang dipakai pemetaan baris retur.
struct Options<'a> {
    doctype: &'a str,
    rejected_only: bool,
    return_warehouse: &'a str,
}

/// `update_item`: balikkan qty baris menjadi sisa yang masih bisa diretur.
fn update_item(
    ctx: &mut Ctx<'_>,
    options: &Options<'_>,
    source: &Value,
    target: &mut Value,
    parent: &Value,
) -> Result<()> {
    let doctype = options.doctype;
    let child = format!("{doctype} Item");
    let name = text(source, "name");
    put(target, "qty", -float(source, "qty"));
    put(target, "pricing_rules", Value::Null);

    match doctype {
        "Purchase Receipt" | "Subcontracting Receipt" => {
            let returned = returns_by_warehouse(ctx, doctype, parent, name)?;
            let at = |key: &str| returned.get(text(source, key)).copied().unwrap_or_default();
            let (accepted, rejected) = (at("warehouse"), at("rejected_warehouse"));
            let accepted_left = stock_left(source, accepted.qty_in_stock_uom, "qty");
            let rejected_left = stock_left(source, rejected.qty_in_stock_uom, "rejected_qty");
            let subcontracting = doctype == "Subcontracting Receipt";
            if subcontracting {
                put(target, "received_qty", -float(source, "qty"));
            }
            if !options.rejected_only {
                let mut left = vec![("qty", accepted_left)];
                if !subcontracting {
                    left.push(("rejected_qty", rejected_left));
                }
                set_qty_left(ctx, &child, target, &left)?;
                if has_field(ctx, &child, "stock_qty") {
                    put(
                        target,
                        "stock_qty",
                        -(float(source, "stock_qty") - accepted.stock_qty),
                    );
                }
            }
            if subcontracting {
                put(target, "process_loss_qty", 0);
                copy(
                    target,
                    source,
                    &[
                        "subcontracting_order",
                        "subcontracting_order_item",
                        "rejected_warehouse",
                    ],
                );
                put(target, "subcontracting_receipt_item", name);
            } else {
                copy(
                    target,
                    source,
                    &[
                        "purchase_order",
                        "purchase_order_item",
                        "rejected_warehouse",
                        "delivery_note_item",
                        "delivery_note_packed_item",
                    ],
                );
                put(target, "purchase_receipt_item", name);
            }
            if options.rejected_only {
                set_qty_left(ctx, &child, target, &[("qty", rejected_left)])?;
                put(target, "rejected_qty", 0.0);
                put(target, "rejected_warehouse", "");
                copy_as(target, source, "rejected_warehouse", "warehouse");
                let qty = float(target, "qty");
                put(target, "received_qty", qty);
                put(target, "return_qty_from_rejected_warehouse", 1);
            }
        }
        "Purchase Invoice" => {
            let returned = returns_for_row(ctx, doctype, parent, name)?;
            let left = [
                ("qty", stock_left(source, returned.qty_in_stock_uom, "qty")),
                (
                    "rejected_qty",
                    stock_left(source, returned.rejected_qty_in_stock_uom, "rejected_qty"),
                ),
            ];
            set_qty_left(ctx, &child, target, &left)?;
            // Debit note tanpa Update Stock tidak menyimpan received qty.
            let places = precision(ctx, &child, "received_qty");
            let received = round(ctx, float(target, "qty") + float(target, "rejected_qty"), places);
            put(target, "received_qty", received);
            put(
                target,
                "stock_qty",
                -(float(source, "stock_qty") - returned.stock_qty),
            );
            copy(
                target,
                source,
                &[
                    "purchase_order",
                    "purchase_receipt",
                    "rejected_warehouse",
                    "po_detail",
                    "pr_detail",
                    "tax_withholding_category",
                    "apply_tds",
                ],
            );
            put(target, "purchase_invoice_item", name);
        }
        "Delivery Note" | "Sales Invoice" | "POS Invoice" => {
            let returned = returns_for_row(ctx, doctype, parent, name)?;
            let left = [("qty", stock_left(source, returned.qty_in_stock_uom, "qty"))];
            set_qty_left(ctx, &child, target, &left)?;
            put(
                target,
                "stock_qty",
                -(float(source, "stock_qty") - returned.stock_qty),
            );
            if doctype == "Delivery Note" {
                copy(
                    target,
                    source,
                    &[
                        "against_sales_order",
                        "against_sales_invoice",
                        "so_detail",
                        "expense_account",
                        "cost_center",
                        "target_warehouse",
                    ],
                );
                put(target, "dn_detail", name);
            } else {
                copy(
                    target,
                    source,
                    &[
                        "sales_order",
                        "delivery_note",
                        "so_detail",
                        "dn_detail",
                        "expense_account",
                    ],
                );
                if doctype == "Sales Invoice" {
                    put(target, "sales_invoice_item", name);
                    copy(target, source, &["tax_withholding_category", "apply_tds"]);
                } else {
                    put(target, "pos_invoice_item", name);
                }
            }
            if !options.return_warehouse.is_empty() {
                put(target, "warehouse", options.return_warehouse);
            }
        }
        _ => {}
    }
    update_serial_batch(ctx, options, source, target, parent)
}

fn copy_as(target: &mut Value, source: &Value, from: &str, to: &str) {
    put(target, to, source.get(from).cloned().unwrap_or(Value::Null));
}

/// Serial dan batch baris retur: serial yang belum diretur.
fn update_serial_batch(
    ctx: &mut Ctx<'_>,
    options: &Options<'_>,
    source: &Value,
    target: &mut Value,
    parent: &Value,
) -> Result<()> {
    let bundle = truthy(source.get("serial_and_batch_bundle"));
    let use_fields = flag(source, "use_serial_batch_fields");
    let has_serial = !text(source, "serial_no").is_empty();
    let has_batch = !text(source, "batch_no").is_empty();
    if !use_fields && bundle {
        put(target, "serial_no", Value::Null);
        put(target, "batch_no", Value::Null);
    }
    if (has_serial || has_batch) && !bundle && !use_fields {
        put(target, "use_serial_batch_fields", 1);
    }
    let item = text(source, "item_code");
    let master = record(ctx, "Item", item)?;
    if bundle && use_fields && !has_serial {
        let complete = has_batch && !master.as_ref().is_some_and(|i| flag(i, "has_serial_no"));
        if !complete {
            put(target, "use_serial_batch_fields", 0);
            put(target, "serial_no", Value::Null);
            put(target, "batch_no", Value::Null);
        }
    }
    if item.is_empty()
        || !flag(target, "use_serial_batch_fields")
        || !master.is_some_and(|i| flag(&i, "has_batch_no") || flag(&i, "has_serial_no"))
    {
        return Ok(());
    }
    for field in ["serial_no", "rejected_serial_no"] {
        let Some(original) = set(source, field) else {
            continue;
        };
        let gone = returned_serial_nos(ctx, options.doctype, source, parent, field)?;
        let left: Vec<String> = serial_nos(original)
            .into_iter()
            .filter(|s| !gone.contains(s))
            .collect();
        if !left.is_empty() {
            put(target, field, left.join("\n"));
        }
    }
    Ok(())
}

fn returned_serial_nos(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    source: &Value,
    parent: &Value,
    serial_field: &str,
) -> Result<HashSet<String>> {
    let child = format!("{doctype} Item");
    let field = if doctype == "Delivery Note" {
        "dn_detail".to_string()
    } else {
        format!("{}_item", scrub(doctype))
    };
    let mut found = HashSet::new();
    for returned in returned_documents(ctx, doctype, text(parent, "name"))? {
        for row in children(ctx, &child, text(&returned, "name"))? {
            if text(&row, &field) == text(source, "name") {
                found.extend(serial_nos(text(&row, serial_field)));
            }
        }
    }
    Ok(found)
}

/// `get_change_by_payment_row`: kembalian yang sudah diberikan dikurangkan dari baris pembayarannya.
fn change_by_payment_row(invoice: &Value) -> HashMap<i64, f64> {
    let payments = rows(invoice, "payments");
    let account = text(invoice, "account_for_change_amount");
    let cash = |r: &Value| text(r, "type") == "Cash";
    let change_row = payments
        .iter()
        .position(|r| text(r, "account") == account && cash(r))
        .or_else(|| payments.iter().position(|r| text(r, "account") == account))
        .or_else(|| payments.iter().position(cash));
    let mut order: Vec<usize> = (0..payments.len()).collect();
    order.sort_by_key(|i| Some(*i) != change_row);
    let mut left = float(invoice, "change_amount") + float(invoice, "change_adjustment");
    let mut change = HashMap::new();
    for row in order.into_iter().filter_map(|i| payments.get(i)) {
        let taken = left.min(float(row, "amount"));
        change.insert(int(row, "idx"), taken);
        left -= taken;
    }
    change
}

/// Packed Item retur merujuk baris bundle lewat `idx`, seperti saat dokumen baru dikemas.
fn update_packed_items(doc: &mut Value, doctype: &str, return_warehouse: &str) {
    let field = return_reference_field(doctype);
    let index: HashMap<String, i64> = rows(doc, "items")
        .iter()
        .map(|r| (text(r, &field).to_string(), int(r, "idx")))
        .collect();
    if let Some(packed) = rows_mut(doc, "packed_items") {
        for row in packed {
            let qty = -float(row, "qty");
            put(row, "qty", qty);
            let parent = index
                .get(text(row, "parent_detail_docname"))
                .map_or(Value::Null, |idx| Value::from(*idx));
            put(row, "parent_detail_docname", parent);
            if !return_warehouse.is_empty() {
                put(row, "warehouse", return_warehouse);
            }
        }
    }
}

/// `set_missing_values` dokumen retur.
fn set_return_values(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    source: &Value,
    doc: &mut Value,
    return_warehouse: &str,
) -> Result<()> {
    put(doc, "is_return", 1);
    put(doc, "ignore_pricing_rule", 1);
    put(doc, "pricing_rules", Value::Array(Vec::new()));
    copy_as(doc, source, "name", "return_against");
    put(doc, "set_warehouse", "");
    if doctype == "Sales Invoice" {
        put(doc, "is_debit_note", 0);
    }
    let pos = matches!(doctype, "Sales Invoice" | "POS Invoice");
    if pos {
        copy(doc, source, &["is_pos"]);
        if text(doc, "select_print_heading").is_empty()
            && record(ctx, "Print Heading", "Credit Note")?.is_some()
        {
            put(doc, "select_print_heading", "Credit Note");
        }
    } else if doctype == "Purchase Invoice" && record(ctx, "Print Heading", "Debit Note")?.is_some() {
        put(doc, "select_print_heading", "Debit Note");
    } else if doctype == "Delivery Note" {
        put(doc, "set_warehouse", return_warehouse);
    }
    if matches!(doctype, "Sales Invoice" | "Purchase Invoice") {
        copy(
            doc,
            source,
            &["tax_withholding_group", "ignore_tax_withholding_threshold"],
        );
    }
    if pos || doctype == "Purchase Invoice" {
        put(doc, "advances", Value::Array(Vec::new()));
        put(doc, "allocate_advances_automatically", 0);
    }
    if let Some(taxes) = rows_mut(doc, "taxes") {
        for tax in taxes {
            if text(tax, "charge_type") == "Actual" {
                let amount = -float(tax, "tax_amount");
                put(tax, "tax_amount", amount);
            }
        }
    }
    if pos {
        put(doc, "consolidated_invoice", "");
        if doctype == "Sales Invoice" {
            put(doc, "pos_closing_entry", "");
        }
        copy(doc, source, &["party_account_currency"]);
        put(doc, "payments", Value::Array(Vec::new()));
        put(doc, "update_billed_amount_in_delivery_note", 1);
        let change = change_by_payment_row(source);
        let payment = "Sales Invoice Payment";
        let amount_places = precision(ctx, payment, "amount");
        let base_places = precision(ctx, payment, "base_amount");
        for data in rows(source, "payments") {
            let taken = change.get(&int(data, "idx")).copied().unwrap_or(0.0);
            let paid = round(ctx, float(data, "amount") - taken, amount_places);
            let base = round(ctx, paid * float(source, "conversion_rate"), base_places);
            let mut row = Map::new();
            for field in ["mode_of_payment", "type", "account", "default"] {
                row.insert(field.into(), data.get(field).cloned().unwrap_or(Value::Null));
            }
            row.insert("amount".into(), Value::from(-paid));
            row.insert("base_amount".into(), Value::from(-base));
            append(doc, "payments", row);
        }
        if flag(doc, "is_pos") {
            let places = precision(ctx, doctype, "paid_amount");
            let paid = float(source, "change_amount") + float(source, "change_adjustment")
                - float(source, "paid_amount");
            let paid = round(ctx, paid, places);
            put(doc, "paid_amount", paid);
        }
    } else if doctype == "Purchase Invoice" {
        put(doc, "paid_amount", -float(source, "paid_amount"));
        put(doc, "base_paid_amount", -float(source, "base_paid_amount"));
        put(doc, "payment_terms_template", "");
        put(doc, "payment_schedule", Value::Array(Vec::new()));
    }
    if has_field(ctx, doctype, "packed_items") {
        update_packed_items(doc, doctype, return_warehouse);
    }
    if float(doc, "discount_amount") != 0.0 {
        put(doc, "discount_amount", -float(source, "discount_amount"));
    }
    if doctype == "Subcontracting Receipt" {
        copy(doc, source, &["set_warehouse", "supplier_warehouse"]);
    } else {
        let currency = crate::accounts_controller::company_currency(ctx, text(source, "company"))?;
        crate::apply::calculate_value(ctx, doctype, &currency, doc)?;
    }
    Ok(())
}

/// `make_return_doc` (TRX-06-001): dokumen retur (belum disimpan) dari dokumen `source_name` yang sudah submit,
/// berisi qty yang masih bisa diretur. `rejected_only` hanya mengembalikan barang dari gudang barang ditolak.
pub fn make_return_doc(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    source_name: &str,
    target: Option<Row>,
    rejected_only: bool,
) -> Result<Row> {
    let header = record(ctx, doctype, source_name)?.ok_or_else(|| Error::not_found(doctype, source_name))?;
    let return_warehouse = if ctx.registry.has("Company") {
        store::get(ctx.store, "Company", text(&header, "company"))?.map_or_else(String::new, |c| {
            c.get("default_warehouse_for_sales_return")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        })
    } else {
        String::new()
    };
    if doctype == "Sales Invoice" && flag(&header, "is_consolidated") && flag(&header, "is_pos") {
        return throw(format!(
            "Cannot create return for consolidated invoice {source_name}."
        ));
    }

    let child = format!("{doctype} Item");
    let options = Options {
        doctype,
        rejected_only,
        return_warehouse: &return_warehouse,
    };
    let mut maps = [
        TableMap::new(doctype, doctype).require("docstatus", 1),
        TableMap::new(&child, &child)
            .fields(&[
                ("serial_no", "serial_no"),
                ("batch_no", "batch_no"),
                ("bom", "bom"),
                ("allow_zero_valuation_rate", "allow_zero_valuation_rate"),
            ])
            .when(move |row| {
                let has = |key: &str| row.get(key).is_some_and(|v| crate::value::to_float(v) != 0.0);
                if rejected_only {
                    has("rejected_qty")
                } else {
                    has("qty") || has("rejected_qty")
                }
            })
            .then(|ctx, source, target, parent| {
                let source = Value::Object(source.clone());
                let parent = Value::Object(parent.clone());
                let mut row = Value::Object(std::mem::take(target));
                update_item(ctx, &options, &source, &mut row, &parent)?;
                if let Value::Object(row) = row {
                    *target = row;
                }
                Ok(())
            }),
        TableMap::new("Payment Schedule", "Payment Schedule").then(|_, source, target, _| {
            let amount = source.get("payment_amount").map_or(0.0, crate::value::to_float);
            target.insert("payment_amount".into(), Value::from(-amount));
            Ok(())
        }),
        TableMap::new("Packed Item", "Packed Item").fields(&[
            ("parent_detail_docname", "parent_detail_docname"),
            ("name", "return_against_packed_item"),
        ]),
    ];
    let mapped = get_mapped_doc(ctx, doctype, source_name, &mut maps, target)?;
    let source = Value::Object(mapped.source);
    let mut doc = Value::Object(mapped.target);
    set_return_values(ctx, doctype, &source, &mut doc, &return_warehouse)?;

    if rejected_only {
        let places = precision(ctx, &child, "qty");
        if let Some(items) = rows_mut(&mut doc, "items") {
            items.retain(|r| round(ctx, float(r, "qty"), places) != 0.0);
        }
        if rows(&doc, "items").is_empty() {
            return throw(format!(
                "All rejected qty of {doctype} {source_name} is already returned."
            ));
        }
    }
    match doc {
        Value::Object(doc) => Ok(doc),
        _ => throw("return document is not an object"),
    }
}
