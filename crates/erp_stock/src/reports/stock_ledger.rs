//! Laporan Stock Ledger (STK-07-043). Port inti `stock/report/stock_ledger/stock_ledger.py`.
//!
//! Baris saldo awal (`'Opening'`, bila filter item dan gudang terisi; Stock Reconciliation `Opening Stock` pada
//! tanggal awal ikut saldo awal), lalu tiap Stock Ledger Entry dalam rentang tanggal dengan qty masuk/keluar,
//! rate keluar, dan qty masuk/keluar Stock Reconciliation yang dihitung dari saldo sebelumnya.
//!
//! Belum: Inventory Dimension (kolom, filter, dan saldo per dimensi), filter `batch_no` dan
//! `segregate_serial_batch_bundle` (isi Serial and Batch Bundle), serta kolom label nomor seri/batch
//! (`prepare_serial_batch_report`).

use std::collections::HashMap;

use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::report::{Column, Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, permissions};

use super::{column, filter, include_uom, json_number, number, reposting_message, text};

/// Definisi laporan.
pub const REPORT: Report = Report {
    name: "Stock Ledger",
    ref_doctype: "Stock Ledger Entry",
    roles: &["Stock User", "Accounts Manager"],
    add_total_row: false,
    execute,
};

/// Field Stock Ledger Entry yang dibaca (`get_stock_ledger_entries`).
const SLE_FIELDS: &[&str] = &[
    "item_code",
    "warehouse",
    "posting_date",
    "posting_time",
    "actual_qty",
    "incoming_rate",
    "valuation_rate",
    "company",
    "voucher_type",
    "qty_after_transaction",
    "stock_value_difference",
    "serial_and_batch_bundle",
    "voucher_no",
    "stock_value",
    "batch_no",
    "serial_no",
    "project",
    "creation",
];

const ITEM_FIELDS: &[&str] = &["item_name", "description", "item_group", "brand", "stock_uom"];

/// Kolom yang ikut dikonversi `include_uom`.
const CONVERTIBLE: &[(&str, &str)] = &[
    ("in_qty", "qty"),
    ("out_qty", "qty"),
    ("qty_after_transaction", "qty"),
    ("incoming_rate", "rate"),
    ("valuation_rate", "rate"),
    ("in_out_rate", "rate"),
];

const CURRENCY: &str = "Company:company:default_currency";

fn columns(filters: &Row) -> Vec<Column> {
    let valuation = filter(filters, "valuation_field_type").unwrap_or("Currency");
    let valuation_options = (valuation == "Currency").then_some(CURRENCY);
    vec![
        column("date", "Date", "Datetime", None, 150),
        column("item_code", "Item", "Link", Some("Item"), 100),
        column("item_name", "Item Name", "Data", None, 100),
        column("stock_uom", "Stock UOM", "Link", Some("UOM"), 90),
        column("in_qty", "In Qty", "Float", None, 80),
        column("out_qty", "Out Qty", "Float", None, 80),
        column("qty_after_transaction", "Balance Qty", "Float", None, 100),
        column("warehouse", "Warehouse", "Link", Some("Warehouse"), 150),
        column("item_group", "Item Group", "Link", Some("Item Group"), 100),
        column("brand", "Brand", "Link", Some("Brand"), 100),
        column("description", "Description", "Data", None, 200),
        column("incoming_rate", "Incoming Rate", "Currency", Some(CURRENCY), 110),
        column(
            "valuation_rate",
            "Avg Rate (Balance Stock)",
            valuation,
            valuation_options,
            180,
        ),
        column("in_out_rate", "Outgoing Rate", valuation, valuation_options, 140),
        column("stock_value", "Balance Value", "Currency", Some(CURRENCY), 110),
        column(
            "stock_value_difference",
            "Value Change",
            "Currency",
            Some(CURRENCY),
            110,
        ),
        column("voucher_type", "Voucher Type", "Link", Some("DocType"), 110),
        column(
            "voucher_no",
            "Voucher #",
            "Dynamic Link",
            Some("voucher_type"),
            100,
        ),
        column(
            "serial_and_batch_bundle",
            "Serial and Batch Bundle",
            "Link",
            Some("Serial and Batch Bundle"),
            150,
        ),
        column("batch_no", "Batch", "Link", Some("Batch"), 100),
        column("serial_no", "Serial No", "Link", Some("Serial No"), 100),
        column("project", "Project", "Link", Some("Project"), 100),
        column("company", "Company", "Link", Some("Company"), 110),
    ]
}

/// Filter berupa teks tunggal, daftar, atau teks JSON daftar.
fn list(filters: &Row, key: &str) -> Vec<String> {
    match filters.get(key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect(),
        Some(Value::String(s)) if s.trim_start().starts_with('[') => {
            serde_json::from_str::<Vec<String>>(s).unwrap_or_default()
        }
        Some(Value::String(s)) if !s.trim().is_empty() => vec![s.trim().to_string()],
        _ => Vec::new(),
    }
}

fn is_group(row: &Row) -> bool {
    row.get("is_group")
        .is_some_and(|v| frappe_core::num::cint(v, 0) != 0)
}

/// `get_matching_warehouses`: gudang dan semua gudang di subtree-nya (bila tidak ada yang dikenal, daftar asal).
fn matching_warehouses(all: &[Row], names: &[String]) -> Vec<String> {
    let ranges: Vec<(Decimal, Decimal)> = all
        .iter()
        .filter(|w| names.iter().any(|n| n == text(w, "name")))
        .map(|w| (number(w, "lft"), number(w, "rgt")))
        .collect();
    if ranges.is_empty() {
        return names.to_vec();
    }
    let matching: Vec<String> = all
        .iter()
        .filter(|w| {
            let (lft, rgt) = (number(w, "lft"), number(w, "rgt"));
            ranges.iter().any(|(l, r)| lft >= *l && rgt <= *r)
        })
        .map(|w| text(w, "name").to_string())
        .collect();
    if matching.is_empty() {
        names.to_vec()
    } else {
        matching
    }
}

/// `get_items`: Item yang boleh dibaca menurut filter item, brand, atau item group (`None` = tanpa batas).
fn items(ctx: &mut Ctx<'_>, filters: &Row) -> Result<Option<Vec<String>>> {
    let codes = list(filters, "item_code");
    let brands = list(filters, "brand");
    let group = filter(filters, "item_group");
    let mut groups: Option<Vec<String>> = None;
    if codes.is_empty() {
        if let Some(group) = group {
            if let Some(row) = store::get(ctx.store, "Item Group", group)? {
                let (lft, rgt) = (number(&row, "lft"), number(&row, "rgt"));
                groups = Some(
                    ctx.store
                        .find("Item Group", &[])?
                        .iter()
                        .filter(|g| number(g, "lft") >= lft && number(g, "rgt") <= rgt)
                        .map(|g| text(g, "name").to_string())
                        .collect(),
                );
            }
        }
    }
    if codes.is_empty() && brands.is_empty() && groups.is_none() {
        return Ok(None);
    }
    let rows = permissions::get_list(ctx, "Item", &[])?;
    Ok(Some(
        rows.iter()
            .filter(|i| {
                let name = text(i, "name");
                if !codes.is_empty() {
                    return codes.iter().any(|c| c == name);
                }
                (brands.is_empty() || brands.iter().any(|b| b == text(i, "brand")))
                    && groups
                        .as_ref()
                        .is_none_or(|g| g.iter().any(|g| g == text(i, "item_group")))
            })
            .map(|i| text(i, "name").to_string())
            .collect(),
    ))
}

/// `apply_permitted_warehouses`: dengan User Permission Warehouse, filter gudang dibatasi ke gudang non-grup yang
/// diizinkan. `None` = tidak ada gudang tersisa.
fn permitted_warehouses(
    ctx: &mut Ctx<'_>,
    all: &[Row],
    selected: Vec<String>,
) -> Result<Option<Vec<String>>> {
    let rules = permissions::user_permissions(ctx)?;
    let mut permitted: Vec<String> = rules
        .get("Warehouse")
        .into_iter()
        .flatten()
        .filter(|r| r.applicable_for.is_empty() || r.applicable_for == "Stock Ledger Entry")
        .map(|r| r.doc.clone())
        .collect();
    if permitted.is_empty() {
        return Ok(Some(selected));
    }
    if !selected.is_empty() {
        let matching = matching_warehouses(all, &selected);
        permitted.retain(|w| matching.contains(w));
    }
    let leaves: Vec<String> = all
        .iter()
        .filter(|w| permitted.iter().any(|p| p == text(w, "name")) && !is_group(w))
        .map(|w| text(w, "name").to_string())
        .collect();
    Ok((!leaves.is_empty()).then_some(leaves))
}

/// Kondisi bersama SLE: belum dibatalkan, item, dan filter `voucher_no`/`project`/`company`.
fn base_entries(ctx: &mut Ctx<'_>, filters: &Row, items: Option<&[String]>) -> Result<Vec<Row>> {
    let mut rows = ctx
        .store
        .find("Stock Ledger Entry", &[("is_cancelled", Value::from(0))])?;
    rows.retain(|r| number(r, "docstatus") < Decimal::TWO);
    if let Some(items) = items {
        rows.retain(|r| items.iter().any(|i| i == text(r, "item_code")));
    }
    for field in ["voucher_no", "project", "company"] {
        if let Some(value) = filter(filters, field) {
            rows.retain(|r| text(r, field) == value);
        }
    }
    Ok(rows)
}

fn sort(rows: &mut [Row]) {
    rows.sort_by(|a, b| {
        (text(a, "posting_datetime"), text(a, "creation"))
            .cmp(&(text(b, "posting_datetime"), text(b, "creation")))
    });
}

/// `get_stock_ledger_entries`.
fn entries(
    ctx: &mut Ctx<'_>,
    filters: &Row,
    items: Option<&[String]>,
    all: &[Row],
    warehouses: &[String],
) -> Result<Vec<Row>> {
    let from = filter(filters, "from_date").map(|d| format!("{d} 00:00:00"));
    let to = filter(filters, "to_date").map(|d| format!("{d} 23:59:59.999999"));
    let mut rows = base_entries(ctx, filters, items)?;
    rows.retain(|r| {
        let at = text(r, "posting_datetime");
        from.as_deref().is_none_or(|f| at >= f) && to.as_deref().is_none_or(|t| at <= t)
    });
    if !warehouses.is_empty() {
        // `apply_warehouse_filter`
        let ranges: Vec<(Decimal, Decimal)> = all
            .iter()
            .filter(|w| warehouses.iter().any(|n| n == text(w, "name")))
            .map(|w| (number(w, "lft"), number(w, "rgt")))
            .collect();
        let mut unique = warehouses.to_vec();
        unique.sort();
        unique.dedup();
        if ranges.len() != unique.len() {
            return Err(Error::validation("Invalid warehouse filter"));
        }
        let allowed: Vec<&str> = all
            .iter()
            .filter(|w| {
                let (lft, rgt) = (number(w, "lft"), number(w, "rgt"));
                ranges.iter().any(|(l, r)| lft >= *l && rgt <= *r)
            })
            .map(|w| text(w, "name"))
            .collect();
        rows.retain(|r| allowed.contains(&text(r, "warehouse")));
    }
    sort(&mut rows);
    Ok(rows
        .into_iter()
        .map(|r| {
            let mut out = Row::new();
            out.insert(
                "date".into(),
                r.get("posting_datetime").cloned().unwrap_or(Value::Null),
            );
            for field in SLE_FIELDS {
                out.insert((*field).into(), r.get(*field).cloned().unwrap_or(Value::Null));
            }
            out.insert(
                "stock_ledger_entry".into(),
                r.get("name").cloned().unwrap_or(Value::Null),
            );
            out
        })
        .collect())
}

/// `get_opening_balance`: jumlah saldo terakhir tiap (item, gudang) sebelum `from_date`.
fn opening(
    ctx: &mut Ctx<'_>,
    filters: &Row,
    all: &[Row],
    warehouses: &[String],
    entries: &mut Vec<Row>,
) -> Result<Option<Row>> {
    let codes = list(filters, "item_code");
    let from_date = filter(filters, "from_date");
    let Some(from_date) = from_date.filter(|_| !codes.is_empty() && !warehouses.is_empty()) else {
        return Ok(None);
    };
    let warehouses = matching_warehouses(all, warehouses);
    let mut rows = base_entries(ctx, &Row::new(), Some(&codes))?;
    rows.retain(|r| warehouses.iter().any(|w| w == text(r, "warehouse")));
    // Stock Reconciliation `Opening Stock` pada tanggal awal dihitung sebagai saldo awal
    let mut opening_vouchers: Vec<String> = Vec::new();
    for r in &rows {
        let voucher = text(r, "voucher_no");
        if text(r, "voucher_type") == "Stock Reconciliation"
            && text(r, "posting_date") == from_date
            && !opening_vouchers.iter().any(|v| v == voucher)
        {
            let purpose = store::get(ctx.store, "Stock Reconciliation", voucher)?
                .is_some_and(|d| text(&d, "purpose") == "Opening Stock");
            if purpose {
                opening_vouchers.push(voucher.to_string());
            }
        }
    }
    if !opening_vouchers.is_empty() {
        entries.retain(|e| !opening_vouchers.iter().any(|v| v == text(e, "voucher_no")));
    }
    rows.retain(|r| {
        let date = text(r, "posting_date");
        date < from_date || (date == from_date && opening_vouchers.iter().any(|v| v == text(r, "voucher_no")))
    });
    for field in ["voucher_no", "project", "company"] {
        if let Some(value) = filter(filters, field) {
            rows.retain(|r| text(r, field) == value);
        }
    }
    rows.sort_by(|a, b| {
        (text(a, "posting_datetime"), text(a, "creation"), text(a, "name")).cmp(&(
            text(b, "posting_datetime"),
            text(b, "creation"),
            text(b, "name"),
        ))
    });
    let mut last: HashMap<(String, String), (Decimal, Decimal)> = HashMap::new();
    for r in &rows {
        let key = (text(r, "item_code").to_string(), text(r, "warehouse").to_string());
        last.insert(
            key,
            (number(r, "qty_after_transaction"), number(r, "stock_value")),
        );
    }
    let qty: Decimal = last.values().map(|(q, _)| *q).sum();
    let value: Decimal = last.values().map(|(_, v)| *v).sum();
    let rate = if qty.is_zero() { Decimal::ZERO } else { value / qty };
    let mut row = Row::new();
    row.insert("item_code".into(), Value::from("'Opening'"));
    row.insert("qty_after_transaction".into(), json_number(qty));
    row.insert("valuation_rate".into(), json_number(rate));
    row.insert("stock_value".into(), json_number(value));
    Ok(Some(row))
}

/// `get_qty_before_entry`: saldo item-gudang tepat sebelum entri ini.
fn qty_before(ctx: &mut Ctx<'_>, entry: &Row) -> Result<Decimal> {
    let (date, creation) = (text(entry, "date"), text(entry, "creation"));
    let filters = [
        ("item_code", Value::from(text(entry, "item_code"))),
        ("warehouse", Value::from(text(entry, "warehouse"))),
        ("is_cancelled", Value::from(0)),
    ];
    let mut rows = ctx.store.find("Stock Ledger Entry", &filters)?;
    rows.retain(|r| {
        let at = text(r, "posting_datetime");
        at < date || (at == date && text(r, "creation") < creation)
    });
    sort(&mut rows);
    Ok(rows
        .last()
        .map_or(Decimal::ZERO, |r| number(r, "qty_after_transaction")))
}

fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    if let (Some(from), Some(to)) = (filter(filters, "from_date"), filter(filters, "to_date")) {
        if from > to {
            return Err(Error::validation("From Date must be before To Date"));
        }
    }
    let message = reposting_message(ctx)?;
    let uom = filter(filters, "include_uom");
    let mut columns = columns(filters);
    let empty = |columns: Vec<Column>, message: Option<String>| ReportResult {
        columns,
        message,
        ..ReportResult::default()
    };
    let items = items(ctx, filters)?;
    if items.as_ref().is_some_and(Vec::is_empty) {
        return Ok(empty(columns, message));
    }
    let all = ctx.store.find("Warehouse", &[])?;
    let Some(warehouses) = permitted_warehouses(ctx, &all, list(filters, "warehouse"))? else {
        return Ok(empty(columns, message));
    };
    let mut entries = entries(ctx, filters, items.as_deref(), &all, &warehouses)?;

    // `get_item_details`
    let mut codes: Vec<String> = items.clone().unwrap_or_default();
    if codes.is_empty() {
        for e in &entries {
            let code = text(e, "item_code");
            if !codes.iter().any(|c| c == code) {
                codes.push(code.to_string());
            }
        }
    }
    let mut details: HashMap<String, (Row, Option<Decimal>)> = HashMap::new();
    for code in &codes {
        let Some(item) = store::get(ctx.store, "Item", code)? else {
            continue;
        };
        let factor = match uom {
            Some(uom) => ctx
                .store
                .find("UOM Conversion Detail", &[("parent", Value::from(code.as_str()))])?
                .iter()
                .find(|d| text(d, "uom") == uom)
                .map(|d| number(d, "conversion_factor")),
            None => None,
        };
        details.insert(code.clone(), (item, factor));
    }

    let opening_row = opening(ctx, filters, &all, &warehouses, &mut entries)?;
    let mut data = Vec::new();
    let mut factors = Vec::new();
    if let Some(row) = opening_row {
        data.push(row);
        // `get_opening_conversion_factor`: hanya bila filter tepat satu Item
        let codes = list(filters, "item_code");
        let factor = match codes.as_slice() {
            [one] => details.get(one).and_then(|(_, f)| *f),
            _ => None,
        };
        factors.push(factor);
    }
    let mut previous: HashMap<(String, String), Decimal> = HashMap::new();
    for mut sle in entries {
        let code = text(&sle, "item_code").to_string();
        let detail = details.get(&code);
        for field in ITEM_FIELDS {
            let value = detail
                .and_then(|(i, _)| i.get(*field))
                .cloned()
                .unwrap_or(Value::Null);
            sle.insert((*field).into(), value);
        }
        let actual = number(&sle, "actual_qty");
        let (mut in_qty, mut out_qty) = (actual.max(Decimal::ZERO), actual.min(Decimal::ZERO));
        if actual < Decimal::ZERO {
            let rate = number(&sle, "stock_value_difference") / actual;
            sle.insert("in_out_rate".into(), json_number(rate));
            sle.insert("incoming_rate".into(), Value::from(0));
        }
        let key = (code.clone(), text(&sle, "warehouse").to_string());
        if text(&sle, "voucher_type") == "Stock Reconciliation" && in_qty.is_zero() && out_qty.is_zero() {
            // `set_reconciliation_in_out_qty`
            let before = match previous.get(&key) {
                Some(qty) => *qty,
                None => qty_before(ctx, &sle)?,
            };
            let qty = number(&sle, "qty_after_transaction") - before;
            if qty > Decimal::ZERO {
                in_qty = qty;
            } else if qty < Decimal::ZERO {
                out_qty = qty;
            }
        }
        sle.insert("in_qty".into(), json_number(in_qty));
        sle.insert("out_qty".into(), json_number(out_qty));
        previous.insert(key, number(&sle, "qty_after_transaction"));
        data.push(sle);
        if uom.is_some() {
            factors.push(detail.and_then(|(_, f)| *f));
        }
    }
    if uom.is_none() {
        factors.clear();
    }
    include_uom(&mut columns, &mut data, uom, CONVERTIBLE, &factors);
    Ok(ReportResult {
        columns,
        result: data,
        message,
        ..ReportResult::default()
    })
}
