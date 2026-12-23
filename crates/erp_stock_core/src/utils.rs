//! Sebagian `stock/utils.py` (STK-04-005): nilai dan saldo stok per tanggal, gudang anak.

use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::ToPrimitive;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::{cint, flt};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result, nestedset};

use crate::{StockLedgerEntry, Warehouse};

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn is_group(row: &Row) -> bool {
    row.get("is_group").is_some_and(|v| cint(v, 0) != 0)
}

/// `get_child_warehouses`: gudang itu sendiri dan semua keturunannya.
pub fn child_warehouses(ctx: &mut Ctx<'_>, warehouse: &str) -> Result<Vec<String>> {
    let mut out = vec![warehouse.to_string()];
    if store::get(ctx.store, Warehouse::DOCTYPE, warehouse)?.is_some() {
        out.extend(nestedset::descendants_of(ctx, Warehouse::DOCTYPE, warehouse)?);
    }
    Ok(out)
}

/// `get_leaf_warehouses` (Quick Stock Balance): gudang non-grup di bawah gudang grup, atau gudang itu sendiri.
pub fn leaf_warehouses(ctx: &mut Ctx<'_>, warehouse: &str) -> Result<Vec<String>> {
    let row = store::get(ctx.store, Warehouse::DOCTYPE, warehouse)?.unwrap_or_default();
    if !is_group(&row) {
        return Ok(vec![warehouse.to_string()]);
    }
    let mut leaves = Vec::new();
    for name in nestedset::descendants_of(ctx, Warehouse::DOCTYPE, warehouse)? {
        let child = store::get(ctx.store, Warehouse::DOCTYPE, &name)?.unwrap_or_default();
        if !is_group(&child) {
            leaves.push(name);
        }
    }
    if leaves.is_empty() {
        leaves.push(warehouse.to_string());
    }
    Ok(leaves)
}

fn active_entries(ctx: &mut Ctx<'_>, item_code: Option<&str>, posting_date: &str) -> Result<Vec<Row>> {
    let mut filters = vec![("is_cancelled", Value::from(0))];
    if let Some(item_code) = item_code {
        filters.push(("item_code", Value::from(item_code)));
    }
    let mut rows = ctx.store.find(StockLedgerEntry::DOCTYPE, &filters)?;
    rows.retain(|r| {
        let date = text(r, "posting_date");
        !date.is_empty() && date <= posting_date
    });
    Ok(rows)
}

/// `get_stock_value_on`: jumlah `stock_value_difference` sampai `posting_date` (gudang grup ikut anaknya).
pub fn stock_value_on(
    ctx: &mut Ctx<'_>,
    warehouses: &[&str],
    posting_date: &str,
    item_code: Option<&str>,
    company: Option<&str>,
) -> Result<f64> {
    let mut all: Vec<String> = Vec::new();
    for &warehouse in warehouses {
        let row = store::get(ctx.store, Warehouse::DOCTYPE, warehouse)?.unwrap_or_default();
        let names = if is_group(&row) {
            child_warehouses(ctx, warehouse)?
        } else {
            vec![warehouse.to_string()]
        };
        for name in names {
            if !all.contains(&name) {
                all.push(name);
            }
        }
    }
    let rows = active_entries(ctx, item_code, posting_date)?;
    let total: Decimal = rows
        .iter()
        .filter(|r| warehouses.is_empty() || all.iter().any(|w| w == text(r, "warehouse")))
        .filter(|r| company.is_none_or(|c| text(r, "company") == c))
        .map(|r| flt(r.get("stock_value_difference").unwrap_or(&Value::Null)))
        .sum();
    Ok(total.to_f64().unwrap_or(0.0))
}

/// `get_balance_qty` (Quick Stock Balance): jumlah saldo terakhir tiap gudang daun sampai `posting_date`.
pub fn balance_qty_on(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    warehouse: &str,
    posting_date: &str,
) -> Result<f64> {
    let leaves = leaf_warehouses(ctx, warehouse)?;
    let mut rows = active_entries(ctx, Some(item_code), posting_date)?;
    rows.retain(|r| leaves.iter().any(|w| w == text(r, "warehouse")));
    rows.sort_by(|a, b| {
        (text(a, "posting_datetime"), text(a, "creation"))
            .cmp(&(text(b, "posting_datetime"), text(b, "creation")))
    });
    let mut last: Vec<(String, Decimal)> = Vec::new();
    for row in rows {
        let qty = flt(row.get("qty_after_transaction").unwrap_or(&Value::Null));
        let warehouse = text(&row, "warehouse").to_string();
        match last.iter_mut().find(|(w, _)| *w == warehouse) {
            Some(slot) => slot.1 = qty,
            None => last.push((warehouse, qty)),
        }
    }
    let total: Decimal = last.iter().map(|(_, q)| *q).sum();
    Ok(total.to_f64().unwrap_or(0.0))
}
