//! Laporan stok (Script Report, STK-07): Stock Projected Qty, Stock Ledger, dan Stock Balance.
//!
//! Tiap laporan mengisi [`Report`] dan didaftarkan lewat [`register`]; filter dibaca dari [`Row`] seperti
//! `frappe._dict(filters)`.

use std::collections::HashSet;

use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::num::flt;
use frappe_core::query::{Condition, Kind, Op, Order, StoreQuery};
use frappe_core::report::Column;
use frappe_core::{Ctx, Error, Registry, Result, Row, permissions};

pub mod accounting;
pub mod ageing;
pub mod analytics;
pub mod batch_balance;
pub mod integrity;
pub mod inventory;
pub mod lists;
pub mod movement;
pub mod orders;
pub mod pricing;
pub mod projected_qty;
pub mod replenishment;
pub mod reservation;
pub mod serial_batch;
pub mod serial_checks;
pub mod stock_balance;
pub mod stock_ledger;
pub mod structure;
pub mod traceability;
pub mod trends;

pub(crate) use crate::common::flag;

/// Mendaftarkan semua laporan stok.
pub fn register(reg: &mut Registry) -> &mut Registry {
    reg.report(projected_qty::REPORT)
        .report(stock_ledger::REPORT)
        .report(stock_balance::REPORT)
        .report(ageing::REPORT)
        .report(reservation::REPORT)
        .report(batch_balance::REPORT)
        .report(lists::SERIAL_NO_STATUS)
        .report(lists::SERIAL_NO_WARRANTY_EXPIRY)
        .report(lists::SERIAL_NO_SERVICE_CONTRACT_EXPIRY)
        .report(lists::ITEM_WISE_PRICE_LIST_RATE)
        .report(traceability::REPORT);
    for report in integrity::REPORTS {
        reg.report(report);
    }
    let groups = [
        &accounting::REPORTS[..],
        &analytics::REPORTS[..],
        &inventory::REPORTS[..],
        &movement::REPORTS[..],
        &orders::REPORTS[..],
        &structure::REPORTS[..],
        &trends::REPORTS[..],
        &pricing::REPORTS[..],
        &replenishment::REPORTS[..],
        &serial_batch::REPORTS[..],
        &serial_checks::REPORTS[..],
    ];
    for report in groups.into_iter().flatten() {
        reg.report(*report);
    }
    serial_checks::register(reg);
    reg
}

/// Nilai teks sebuah kolom (`None`/`null` jadi kosong).
pub(crate) fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Filter teks yang terisi.
pub(crate) fn filter<'r>(filters: &'r Row, key: &str) -> Option<&'r str> {
    filters
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

/// Filter berupa teks tunggal, daftar, atau teks JSON daftar.
pub(crate) fn list(filters: &Row, key: &str) -> Vec<String> {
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

/// `apply_warehouse_filter`: nama gudang di subtree gudang `names`; nama yang tidak dikenal ditolak.
pub(crate) fn in_subtrees(all: &[Row], names: &[String]) -> Result<Vec<String>> {
    let ranges: Vec<(Decimal, Decimal)> = all
        .iter()
        .filter(|w| names.iter().any(|n| n == text(w, "name")))
        .map(|w| (number(w, "lft"), number(w, "rgt")))
        .collect();
    let mut unique = names.to_vec();
    unique.sort();
    unique.dedup();
    if ranges.len() != unique.len() {
        return Err(Error::validation("Invalid warehouse filter"));
    }
    Ok(all
        .iter()
        .filter(|w| {
            let (lft, rgt) = (number(w, "lft"), number(w, "rgt"));
            ranges.iter().any(|(l, r)| lft >= *l && rgt <= *r)
        })
        .map(|w| text(w, "name").to_string())
        .collect())
}

fn report_date(date: &str) -> Result<&str> {
    if date.len() != 10
        || date.starts_with("0000")
        || !NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok_and(|d| d.to_string() == date)
    {
        return Err(Error::validation("Expected date in YYYY-MM-DD format"));
    }
    Ok(date)
}

fn condition(column: &str, kind: Kind, op: Op, value: impl Into<Value>) -> Condition {
    Condition {
        column: column.into(),
        kind,
        op,
        values: vec![value.into()],
        fallback: None,
    }
}

/// `text` menganggap NULL lebih awal dari semua tanggal. Biarkan kolom bebas dari coalesce agar bisa memakai indeks.
fn upper_bound(query: &mut StoreQuery, bound: Condition) {
    let missing = Condition {
        op: Op::IsNull,
        values: Vec::new(),
        ..bound.clone()
    };
    query.or_conditions = vec![bound, missing];
}

/// Pertahankan urutan `find` untuk waktu posting dan creation yang sama.
fn sle_query() -> StoreQuery {
    StoreQuery {
        conditions: vec![condition("is_cancelled", Kind::Number, Op::Eq, 0)],
        order: [("idx", Kind::Number), ("name", Kind::Text)]
            .map(|(column, kind)| Order {
                column: column.into(),
                kind,
                desc: false,
            })
            .into(),
        ..StoreQuery::default()
    }
}

/// `None` tidak membatasi, sedangkan daftar kosong tidak meloloskan satu baris pun.
fn active_entries(
    ctx: &mut Ctx<'_>,
    mut query: StoreQuery,
    items: Option<&[String]>,
    warehouses: Option<&[String]>,
) -> Result<Vec<Row>> {
    query.conditions.push(Condition {
        fallback: Some(Value::from(0)),
        ..condition("docstatus", Kind::Number, Op::Lt, 2)
    });
    let mut large = Vec::new();
    for (column, names) in [("item_code", items), ("warehouse", warehouses)] {
        let Some(names) = names else { continue };
        if names.is_empty() {
            return Ok(Vec::new());
        }
        // Dua daftar harus muat bersama parameter lain dalam batas 65.535 parameter PostgreSQL.
        if names.len() > 30_000 {
            large.push((column, names.iter().map(String::as_str).collect::<HashSet<_>>()));
        } else {
            query.conditions.push(Condition {
                column: column.into(),
                kind: Kind::Text,
                op: Op::In,
                values: names.iter().map(|s| Value::from(s.as_str())).collect(),
                fallback: names.iter().any(String::is_empty).then(|| Value::from("")),
            });
        }
    }
    let mut rows = ctx.store.query("Stock Ledger Entry", &query)?;
    for (column, names) in large {
        rows.retain(|r| names.contains(text(r, column)));
    }
    Ok(rows)
}

/// `flt(row.key)` sebagai Decimal.
pub(crate) fn number(row: &Row, key: &str) -> Decimal {
    row.get(key).map_or(Decimal::ZERO, flt)
}

/// Decimal sebagai angka JSON tanpa nol berlebih.
pub(crate) fn json_number(value: Decimal) -> Value {
    serde_json::from_str(&value.normalize().to_string()).unwrap_or(Value::Null)
}

/// Kolom laporan dengan lebar.
pub(crate) fn column(
    fieldname: &str,
    label: &str,
    fieldtype: &str,
    options: Option<&str>,
    width: u32,
) -> Column {
    Column {
        fieldname: fieldname.into(),
        label: label.into(),
        fieldtype: fieldtype.into(),
        options: options.map(str::to_string),
        width: Some(width),
        disable_total: false,
    }
}

/// `frappe.scrub`.
pub(crate) fn scrub(text: &str) -> String {
    text.replace([' ', '-'], "_").to_lowercase()
}

/// `get_allowed_warehouses_condition`: gudang milik Company yang diizinkan User Permission (`None` = bebas).
pub(crate) fn allowed_warehouses(ctx: &mut Ctx<'_>) -> Result<Option<Vec<String>>> {
    let rules = permissions::user_permissions(ctx)?;
    let Some(companies) = rules.get("Company") else {
        return Ok(None);
    };
    let companies: Vec<&str> = companies
        .iter()
        .filter(|r| r.applicable_for.is_empty() || r.applicable_for == "Warehouse")
        .map(|r| r.doc.as_str())
        .collect();
    if companies.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        ctx.store
            .find("Warehouse", &[])?
            .iter()
            .filter(|w| companies.contains(&text(w, "company")))
            .map(|w| text(w, "name").to_string())
            .collect(),
    ))
}

/// `is_reposting_item_valuation_in_progress`: pesan bila ada Repost Item Valuation yang antre/berjalan.
pub(crate) fn reposting_message(ctx: &mut Ctx<'_>) -> Result<Option<String>> {
    let queued = ctx
        .store
        .find("Repost Item Valuation", &[("docstatus", Value::from(1))])?
        .iter()
        .any(|r| matches!(text(r, "status"), "Queued" | "In Progress"));
    Ok(queued.then(|| {
        "Item valuation reposting in progress. Report might show incorrect item valuation.".to_string()
    }))
}

/// `update_included_uom_in_report`: kolom `convertible` diikuti kolom per UOM pilihan. `kinds` memetakan
/// fieldname ke jenis konversi (`qty` dibagi faktor, `rate` dikali), `factors` satu per baris.
pub(crate) fn include_uom(
    columns: &mut Vec<Column>,
    rows: &mut [Row],
    uom: Option<&str>,
    kinds: &[(&str, &str)],
    factors: &[Option<Decimal>],
) {
    let Some(uom) = uom else {
        return;
    };
    if factors.is_empty() {
        return;
    }
    let suffix = scrub(uom);
    let mut out = Vec::with_capacity(columns.len() * 2);
    for c in columns.drain(..) {
        let kind = kinds.iter().find(|(f, _)| *f == c.fieldname).map(|(_, k)| *k);
        let added = kind.map(|kind| Column {
            fieldname: format!("{}_{suffix}", c.fieldname),
            label: format!("{} (per {uom})", c.label),
            fieldtype: if kind == "rate" { "Currency" } else { "Float" }.into(),
            ..Column::default()
        });
        out.push(c);
        out.extend(added);
    }
    *columns = out;
    for (row, factor) in rows.iter_mut().zip(factors) {
        for (field, kind) in kinds {
            if !row.contains_key(*field) {
                continue;
            }
            let value = number(row, field);
            let converted = match factor.filter(|f| !f.is_zero()) {
                None => Value::Null,
                Some(f) if *kind == "rate" => json_number(value * f),
                Some(f) => json_number(value / f),
            };
            row.insert(format!("{field}_{suffix}"), converted);
        }
    }
}

/// `get_allowed_companies`: Company yang diizinkan User Permission untuk `doctype` (`None` = bebas).
pub(crate) fn allowed_companies(ctx: &mut Ctx<'_>, doctype: &str) -> Result<Option<Vec<String>>> {
    let rules = permissions::user_permissions(ctx)?;
    let companies: Vec<String> = rules
        .get("Company")
        .into_iter()
        .flatten()
        .filter(|r| r.applicable_for.is_empty() || r.applicable_for == doctype)
        .map(|r| r.doc.clone())
        .collect();
    Ok((!companies.is_empty()).then_some(companies))
}

/// `validate_date_range`.
pub(crate) fn date_range(filters: &Row) -> Result<(&str, &str)> {
    let (Some(from), Some(to)) = (filter(filters, "from_date"), filter(filters, "to_date")) else {
        return Err(Error::validation("From Date and To Date are mandatory"));
    };
    if from > to {
        return Err(Error::validation("To Date cannot be before From Date."));
    }
    Ok((from, to))
}
