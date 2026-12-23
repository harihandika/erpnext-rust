//! `reserved_qty` dan `ordered_qty` di Bin (bagian `stock/stock_balance.py`: `get_reserved_qty`,
//! `get_ordered_qty`, `update_bin_qty`). Dihitung ulang dari baris Sales Order dan Purchase Order yang terbuka,
//! dipicu `doc_events` submit/cancel Sales Order, Purchase Order, Delivery Note, dan Purchase Receipt.
//!
//! Belum: packed item (Product Bundle), Subcontracting Order, `dont_reserve_sales_order_qty_on_sales_return`,
//! presisi UOM bilangan bulat, dan perubahan status pesanan tanpa save (Close/Hold lewat `set_value`).

use erp_stock_core::ledger::get_or_make_bin;
use frappe_core::document::DocEvent;
use frappe_core::meta::rust_decimal::prelude::ToPrimitive;
use frappe_core::meta::serde_json::{Number, Value};
use frappe_core::num::flt;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Registry, Result};

use crate::common::{flag, row_of, text};

fn amount(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| flt(v).to_f64().unwrap_or(0.0))
}

fn json(value: f64) -> Value {
    Number::from_f64(value).map_or(Value::from(0), Value::Number)
}

/// Baris pesanan yang cocok, beserta kepala dokumennya yang submit dan statusnya tidak termasuk `closed`.
fn open_rows(
    ctx: &mut Ctx<'_>,
    parent: &str,
    child: &str,
    item_code: &str,
    warehouse: &str,
    closed: &[&str],
) -> Result<Vec<Row>> {
    if !ctx.registry.has(parent) || !ctx.registry.has(child) {
        return Ok(Vec::new());
    }
    let filters = [
        ("item_code", Value::from(item_code)),
        ("warehouse", Value::from(warehouse)),
    ];
    let mut open = Vec::new();
    for row in ctx.store.find(child, &filters)? {
        if flag(&row, "delivered_by_supplier") || flag(&row, "closed") {
            continue;
        }
        let head = row_of(ctx, parent, text(&row, "parent"))?;
        if head.get("docstatus").is_some_and(|v| flt(v).to_i64() == Some(1))
            && !closed.contains(&text(&head, "status"))
        {
            open.push(row);
        }
    }
    Ok(open)
}

/// `get_reserved_qty`: sisa kirim Sales Order terbuka dalam stock UOM.
pub fn reserved_qty(ctx: &mut Ctx<'_>, item_code: &str, warehouse: &str) -> Result<f64> {
    let rows = open_rows(
        ctx,
        "Sales Order",
        "Sales Order Item",
        item_code,
        warehouse,
        &["On Hold", "Closed"],
    )?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let (qty, delivered) = (amount(r, "qty"), amount(r, "delivered_qty"));
            (qty != 0.0 && qty >= delivered).then(|| amount(r, "stock_qty") * (qty - delivered) / qty)
        })
        .sum())
}

/// `get_ordered_qty`: sisa terima Purchase Order terbuka dalam stock UOM.
pub fn ordered_qty(ctx: &mut Ctx<'_>, item_code: &str, warehouse: &str) -> Result<f64> {
    let rows = open_rows(
        ctx,
        "Purchase Order",
        "Purchase Order Item",
        item_code,
        warehouse,
        &["Closed", "Delivered"],
    )?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let (qty, received) = (amount(r, "qty"), amount(r, "received_qty"));
            (qty > received).then(|| (qty - received) * amount(r, "conversion_factor"))
        })
        .sum())
}

/// Hitung ulang `reserved_qty`, `ordered_qty`, dan `projected_qty` Bin item stok.
pub fn update(ctx: &mut Ctx<'_>, item_code: &str, warehouse: &str) -> Result<()> {
    if item_code.is_empty()
        || warehouse.is_empty()
        || !flag(&row_of(ctx, "Item", item_code)?, "is_stock_item")
    {
        return Ok(());
    }
    let reserved = reserved_qty(ctx, item_code, warehouse)?;
    let ordered = ordered_qty(ctx, item_code, warehouse)?;
    let name = get_or_make_bin(ctx, item_code, warehouse)?;
    let row = row_of(ctx, "Bin", &name)?;
    let projected =
        amount(&row, "actual_qty") + ordered + amount(&row, "indented_qty") + amount(&row, "planned_qty")
            - reserved
            - amount(&row, "reserved_qty_for_production")
            - amount(&row, "reserved_qty_for_sub_contract")
            - amount(&row, "reserved_qty_for_production_plan");
    store::set_value(
        ctx.store,
        "Bin",
        &name,
        &[
            ("reserved_qty", json(reserved)),
            ("ordered_qty", json(ordered)),
            ("projected_qty", json(projected)),
        ],
    )
}

/// `doc_events`: Bin setiap (item, gudang) yang tersentuh. Baris Delivery Note/Purchase Receipt memakai gudang
/// baris pesanan asalnya.
fn on_change(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Row) -> Result<()> {
    let link = match doctype {
        "Delivery Note" => Some(("so_detail", "Sales Order Item")),
        "Purchase Receipt" => Some(("purchase_order_item", "Purchase Order Item")),
        _ => None,
    };
    let items: Vec<Row> = doc
        .get("items")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(Value::as_object).cloned().collect())
        .unwrap_or_default();
    let mut keys: Vec<(String, String)> = Vec::new();
    for row in &items {
        let source = match link {
            Some((field, child)) => {
                let detail = text(row, field);
                if detail.is_empty() || !ctx.registry.has(child) {
                    continue;
                }
                row_of(ctx, child, detail)?
            }
            None => row.clone(),
        };
        let key = (
            text(&source, "item_code").to_string(),
            text(&source, "warehouse").to_string(),
        );
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    for (item_code, warehouse) in keys {
        update(ctx, &item_code, &warehouse)?;
    }
    Ok(())
}

/// Mendaftarkan `doc_events`.
pub fn register(reg: &mut Registry) -> &mut Registry {
    for doctype in [
        "Sales Order",
        "Purchase Order",
        "Delivery Note",
        "Purchase Receipt",
    ] {
        reg.doc_event(doctype, DocEvent::OnSubmit, on_change).doc_event(
            doctype,
            DocEvent::OnCancel,
            on_change,
        );
    }
    reg
}
