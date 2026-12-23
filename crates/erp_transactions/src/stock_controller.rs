//! Bagian dasar `StockController` (`erpnext/controllers/stock_controller.py`) untuk dokumen transaksi yang
//! menyentuh stok: item harus ada, faktor konversi satuan stok, rate per satuan stok, item dari customer, gudang
//! (nonaktif, beda company, grup), referensi berstatus Closed/On Hold, peringatan rate valuasi nol, dan pasangan
//! item-gudang yang dikunci saat submit/cancel.
//!
//! Dokumen dalam bentuk JSON ([`crate::value`]); crate modul memanggil [`validate`] dari hook `validate`
//! controllernya. Posting Stock Ledger Entry ada di `erp_stock_core::ledger::make_sl_entries`.
//!
//! Belum: GL entry persediaan perpetual (`make_gl_entries`, `get_gl_entries`, akun persediaan per item), serial
//! dan batch bundle, Quality Inspection, transfer internal, putaway rule, inventory dimension, reservasi stok,
//! repost SLE/GLE masa depan, billing percentage Delivery Note, blanket order, retur, dan biaya material proyek.

use std::collections::{BTreeSet, HashMap};

use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Error, Result, query};

use crate::accounts_controller::is_stock_receipt;
use crate::value::{flag, float, record, rows, rows_mut, set, text, throw, to_float};

/// `STOCK_ITEM_TABLES`.
pub const STOCK_ITEM_TABLES: [&str; 4] = ["items", "packed_items", "supplied_items", "stock_items"];
/// `STOCK_WAREHOUSE_FIELDS`.
pub const STOCK_WAREHOUSE_FIELDS: [&str; 6] = [
    "warehouse",
    "s_warehouse",
    "t_warehouse",
    "rejected_warehouse",
    "target_warehouse",
    "from_warehouse",
];
/// `PARENT_WAREHOUSE_FIELDS`.
pub const PARENT_WAREHOUSE_FIELDS: [&str; 7] = [
    "set_warehouse",
    "set_target_warehouse",
    "set_from_warehouse",
    "rejected_warehouse",
    "supplier_warehouse",
    "from_warehouse",
    "to_warehouse",
];

/// `frappe.bold`.
fn bold(text: &str) -> String {
    format!("<strong>{text}</strong>")
}

/// `value == 0` Python untuk nilai angka (teks angka dari PostgreSQL ikut); `None` tidak sama dengan 0.
fn equals_zero(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Number(n)) => n.as_f64() == Some(0.0),
        Some(Value::String(s)) => s.parse::<f64>().is_ok_and(|f| f == 0.0),
        Some(Value::Bool(b)) => !b,
        _ => false,
    }
}

/// `validate_items_exist`: semua `item_code` baris harus ada di Item.
pub fn validate_items_exist(ctx: &mut Ctx<'_>, doc: &Value) -> Result<()> {
    let mut missing: Vec<&str> = Vec::new();
    for row in rows(doc, "items") {
        let code = text(row, "item_code");
        if !missing.contains(&code) && record(ctx, "Item", code)?.is_none() {
            missing.push(code);
        }
    }
    if missing.is_empty() || !ctx.registry.has("Item") {
        return Ok(());
    }
    throw(format!(
        "Items {} do not exist in the Item master.",
        missing.join(", ")
    ))
}

/// `reset_conversion_factor`: baris bersatuan stok selalu berfaktor 1. Mengembalikan pesan pemberitahuan per
/// baris yang diubah (`msgprint(alert=True)`).
pub fn reset_conversion_factor(doc: &mut Value) -> Vec<String> {
    let mut messages = Vec::new();
    for row in rows_mut(doc, "items").into_iter().flatten() {
        if text(row, "uom") != text(row, "stock_uom") || float(row, "conversion_factor") == 1.0 {
            continue;
        }
        if let Some(map) = row.as_object_mut() {
            map.insert("conversion_factor".into(), Value::from(1.0));
        }
        messages.push(format!(
            "Conversion factor for item {} has been reset to 1.0 as the uom {} is same as stock uom {}.",
            bold(text(row, "item_code")),
            bold(text(row, "uom")),
            bold(text(row, "stock_uom")),
        ));
    }
    messages
}

/// `set_rate_of_stock_uom`: `stock_uom_rate = rate / (conversion_factor or 1)` untuk dokumen jual/beli.
pub fn set_rate_of_stock_uom(doctype: &str, doc: &mut Value) {
    const DOCTYPES: [&str; 7] = [
        "Purchase Receipt",
        "Purchase Invoice",
        "Purchase Order",
        "Sales Invoice",
        "Sales Order",
        "Delivery Note",
        "Quotation",
    ];
    if !DOCTYPES.contains(&doctype) {
        return;
    }
    for row in rows_mut(doc, "items").into_iter().flatten() {
        let factor = match float(row, "conversion_factor") {
            f if f != 0.0 => f,
            _ => 1.0,
        };
        let rate = float(row, "rate") / factor;
        if let Some(map) = row.as_object_mut() {
            map.insert("stock_uom_rate".into(), Value::from(rate));
        }
    }
}

/// `validate_customer_provided_item`: item dari customer boleh bervaluasi nol.
pub fn validate_customer_provided_item(ctx: &mut Ctx<'_>, doc: &mut Value) -> Result<()> {
    let codes: Vec<String> = rows(doc, "items")
        .iter()
        .map(|r| text(r, "item_code").to_string())
        .collect();
    let mut provided = Vec::with_capacity(codes.len());
    for code in &codes {
        provided.push(record(ctx, "Item", code)?.is_some_and(|i| flag(&i, "is_customer_provided_item")));
    }
    for (row, provided) in rows_mut(doc, "items").into_iter().flatten().zip(provided) {
        if provided {
            if let Some(map) = row.as_object_mut() {
                map.insert("allow_zero_valuation_rate".into(), Value::from(1));
            }
        }
    }
    Ok(())
}

/// `check_zero_rate` (hook `on_update`): peringatan untuk baris item stok bervaluasi nol tanpa
/// `allow_zero_valuation_rate` (`frappe.toast`).
pub fn check_zero_rate(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<Vec<String>> {
    const DOCTYPES: [&str; 6] = [
        "Purchase Invoice",
        "Sales Invoice",
        "Delivery Note",
        "Purchase Receipt",
        "Stock Entry",
        "Stock Reconciliation",
    ];
    let mut messages = Vec::new();
    if !DOCTYPES.contains(&doctype) {
        return Ok(messages);
    }
    // `self.get("update_stock", 1)`: 1 bila field tidak ada di dokumen
    let update_stock = doc.get("update_stock").is_none_or(|v| to_float(v) != 0.0);
    let child = format!("{doctype} Item");
    let label = ctx
        .doctype(&child)
        .ok()
        .and_then(|m| m.field("allow_zero_valuation_rate"))
        .and_then(|f| f.label.clone())
        .unwrap_or_else(|| "Allow Zero Valuation Rate".into());
    for row in rows(doc, "items") {
        let zero =
            equals_zero(row.get("valuation_rate")) || (equals_zero(row.get("incoming_rate")) && update_stock);
        if zero
            && equals_zero(row.get("allow_zero_valuation_rate"))
            && record(ctx, "Item", text(row, "item_code"))?.is_some_and(|i| flag(&i, "is_stock_item"))
        {
            messages.push(format!(
                "Row #{}: Item {} has zero rate but '{label}' is not enabled.",
                text_or_number(row, "idx"),
                bold(text(row, "item_code")),
            ));
        }
    }
    Ok(messages)
}

fn text_or_number(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// `validate_warehouse`: gudang baris item dan packed item tidak nonaktif, milik company dokumen, dan bukan grup.
pub fn validate_warehouse(ctx: &mut Ctx<'_>, doc: &Value) -> Result<()> {
    let company = text(doc, "company");
    let warehouses: BTreeSet<&str> = rows(doc, "items")
        .iter()
        .chain(rows(doc, "packed_items"))
        .flat_map(|row| ["warehouse", "target_warehouse", "from_warehouse"].map(|f| text(row, f)))
        .filter(|w| !w.is_empty())
        .collect();
    for warehouse in warehouses {
        let Some(row) = record(ctx, "Warehouse", warehouse)? else {
            continue;
        };
        if flag(&row, "disabled") {
            return throw(format!(
                "Disabled Warehouse {warehouse} cannot be used for this transaction."
            ));
        }
        if let Some(owner) = set(&row, "company") {
            if owner != company {
                return Err(Error::validation_kind(
                    "InvalidWarehouseCompany",
                    format!("Warehouse {warehouse} does not belong to company {company}"),
                ));
            }
        }
        if flag(&row, "is_group") {
            return throw("Group node warehouse is not allowed to select for transactions");
        }
    }
    Ok(())
}

/// `has_stock_update`: dokumen ini memposting stok (selalu, kecuali faktur tanpa `update_stock` dan POS Invoice).
pub fn has_stock_update(ctx: &Ctx<'_>, doctype: &str, doc: &Value) -> bool {
    if doctype == "POS Invoice" {
        return false;
    }
    let has_field = ctx.registry.has(doctype)
        && ctx
            .doctype(doctype)
            .is_ok_and(|m| m.field("update_stock").is_some());
    !has_field || flag(doc, "update_stock")
}

/// `get_stock_qty_sign`: 1 untuk penerimaan barang, -1 untuk pengeluaran.
pub fn get_stock_qty_sign(doctype: &str, doc: &Value) -> i32 {
    if is_stock_receipt(doctype, doc) { 1 } else { -1 }
}

/// `get_item_warehouses`: pasangan (item, gudang) dari tabel stok dan gudang induk, untuk `lock_bins`.
pub fn get_item_warehouses(doc: &Value) -> BTreeSet<(String, String)> {
    let parent: Vec<&str> = PARENT_WAREHOUSE_FIELDS.iter().map(|f| text(doc, f)).collect();
    let mut out = BTreeSet::new();
    for table in STOCK_ITEM_TABLES {
        for row in rows(doc, table) {
            let item = set(row, "rm_item_code").or_else(|| set(row, "item_code"));
            let Some(item) = item else {
                continue;
            };
            let own = STOCK_WAREHOUSE_FIELDS.iter().map(|f| text(row, f));
            for warehouse in parent.iter().copied().chain(own).filter(|w| !w.is_empty()) {
                out.insert((item.to_string(), warehouse.to_string()));
            }
        }
    }
    out
}

/// `check_for_on_hold_or_closed_status(ref_doctype, ref_fieldname, exclude_if_field)`: dokumen referensi baris
/// tidak boleh berstatus Closed atau On Hold (`InvalidStatusError`).
pub fn check_for_on_hold_or_closed_status(
    ctx: &mut Ctx<'_>,
    doc: &Value,
    ref_doctype: &str,
    ref_fieldname: &str,
    exclude_if_field: Option<&str>,
) -> Result<()> {
    let mut names: Vec<&str> = Vec::new();
    for row in rows(doc, "items") {
        let Some(name) = set(row, ref_fieldname) else {
            continue;
        };
        if exclude_if_field.is_some_and(|f| crate::value::truthy(row.get(f))) {
            continue;
        }
        if !names.contains(&name) {
            names.push(name);
        }
    }
    if names.is_empty() || !ctx.registry.has(ref_doctype) {
        return Ok(());
    }
    let list = query::ListQuery::filtered(vec![query::Filter::new(
        "name",
        "in",
        Value::from(names.iter().map(|n| Value::from(*n)).collect::<Vec<_>>()),
    )])
    .fields(&["name", "status"]);
    let status: HashMap<String, String> = query::get_all(ctx, ref_doctype, &list)?
        .into_iter()
        .map(|r| {
            let r = Value::Object(r);
            (text(&r, "name").to_string(), text(&r, "status").to_string())
        })
        .collect();
    let errors: Vec<String> = names
        .iter()
        .filter_map(|name| {
            let status = status.get(*name)?;
            matches!(status.as_str(), "Closed" | "On Hold")
                .then(|| format!("{} {} status is {}.", bold(ref_doctype), bold(name), bold(status)))
        })
        .collect();
    if errors.is_empty() {
        return Ok(());
    }
    Err(Error::validation_kind("InvalidStatusError", errors.join("<br>")))
}

/// Bagian `StockController.validate` yang sudah diport, dalam urutan Python: item dari customer, faktor konversi,
/// lalu rate per satuan stok. Mengembalikan pesan pemberitahuan.
pub fn validate(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value) -> Result<Vec<String>> {
    validate_customer_provided_item(ctx, doc)?;
    let messages = reset_conversion_factor(doc);
    set_rate_of_stock_uom(doctype, doc);
    Ok(messages)
}
