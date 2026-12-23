//! Laporan Stock Projected Qty (STK-07-047). Port `stock/report/stock_projected_qty/stock_projected_qty.py`.
//!
//! Satu baris per Bin: qty aktual, rencana, diminta, dipesan, dicadangkan (termasuk POS Invoice yang belum
//! dikonsolidasi), proyeksi, level reorder gudang, dan kekurangan.

use std::collections::HashMap;

use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::report::{Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result, nestedset};

use super::{allowed_warehouses, column, filter, include_uom, json_number, number, reposting_message, text};

/// Definisi laporan.
pub const REPORT: Report = Report {
    name: "Stock Projected Qty",
    ref_doctype: "Item",
    roles: &[
        "Item Manager",
        "Stock Manager",
        "Stock User",
        "Sales User",
        "Purchase User",
        "Maintenance User",
        "Accounts User",
        "Manufacturing User",
    ],
    add_total_row: true,
    execute,
};

/// Kolom Bin yang dibawa apa adanya, urut kolom laporan.
const BIN_QTY: &[&str] = &[
    "actual_qty",
    "planned_qty",
    "indented_qty",
    "ordered_qty",
    "reserved_qty",
    "reserved_qty_for_production",
    "reserved_qty_for_production_plan",
    "reserved_qty_for_sub_contract",
];

const QTY_COLUMNS: &[(&str, &str, u32)] = &[
    ("actual_qty", "Actual Qty", 100),
    ("planned_qty", "Planned Qty", 100),
    ("indented_qty", "Requested Qty", 110),
    ("ordered_qty", "Ordered Qty", 100),
    ("reserved_qty", "Reserved Qty", 100),
    ("reserved_qty_for_production", "Reserved for Production", 100),
    (
        "reserved_qty_for_production_plan",
        "Reserved for Production Plan",
        100,
    ),
    (
        "reserved_qty_for_sub_contract",
        "Reserved for Sub Contracting",
        100,
    ),
    ("reserved_qty_for_pos", "Reserved for POS Transactions", 100),
    ("reserved_stock", "Reserved Stock", 100),
    ("projected_qty", "Projected Qty", 100),
    ("re_order_level", "Reorder Level", 100),
    ("re_order_qty", "Reorder Qty", 100),
    ("shortage_qty", "Shortage Qty", 100),
];

fn columns() -> Vec<frappe_core::report::Column> {
    let mut out = vec![
        column("item_code", "Item Code", "Link", Some("Item"), 200),
        column("item_name", "Item Name", "Data", None, 200),
        column("description", "Description", "Data", None, 100),
        column("item_group", "Item Group", "Link", Some("Item Group"), 100),
        column("brand", "Brand", "Link", Some("Brand"), 100),
        column("warehouse", "Warehouse", "Link", Some("Warehouse"), 120),
        column("stock_uom", "UOM", "Link", Some("UOM"), 100),
    ];
    out.extend(
        QTY_COLUMNS
            .iter()
            .map(|(field, label, width)| column(field, label, "Float", None, *width)),
    );
    out
}

/// `get_bin_list`: Bin urut item lalu gudang, disaring item, company, dan subtree gudang.
fn bins(ctx: &mut Ctx<'_>, filters: &Row) -> Result<Vec<Row>> {
    let mut query = Vec::new();
    if let Some(item) = filter(filters, "item_code") {
        query.push(("item_code", Value::from(item)));
    }
    let mut rows = ctx.store.find("Bin", &query)?;
    let warehouses = ctx.store.find("Warehouse", &[])?;
    let warehouse = |name: &str| warehouses.iter().find(|w| text(w, "name") == name);
    if let Some(company) = filter(filters, "company") {
        rows.retain(|b| warehouse(text(b, "warehouse")).is_some_and(|w| text(w, "company") == company));
    }
    if let Some(parent) = filter(filters, "warehouse").and_then(warehouse) {
        let (lft, rgt) = (number(parent, "lft"), number(parent, "rgt"));
        rows.retain(|b| {
            warehouse(text(b, "warehouse"))
                .is_some_and(|w| number(w, "lft") >= lft && number(w, "rgt") <= rgt)
        });
    }
    if let Some(allowed) = allowed_warehouses(ctx)? {
        rows.retain(|b| allowed.iter().any(|w| w == text(b, "warehouse")));
    }
    rows.sort_by(|a, b| {
        (text(a, "item_code"), text(a, "warehouse")).cmp(&(text(b, "item_code"), text(b, "warehouse")))
    });
    Ok(rows)
}

fn flag(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(|v| cint(v, 0) != 0)
}

/// `get_item_map`: Item stok aktif yang punya Bin, beserta level reorder dan faktor UOM pilihan.
struct Items {
    items: HashMap<String, Row>,
    reorder: HashMap<String, Vec<Row>>,
    factors: HashMap<String, Decimal>,
}

fn items(ctx: &mut Ctx<'_>, item_code: Option<&str>, uom: Option<&str>, bins: &[Row]) -> Result<Items> {
    let today = ctx.now().date().format("%Y-%m-%d").to_string();
    let mut query = Vec::new();
    if let Some(item) = item_code {
        query.push(("item_code", Value::from(item)));
    }
    let items = ctx
        .store
        .find("Item", &query)?
        .into_iter()
        .filter(|i| flag(i, "is_stock_item") && !flag(i, "disabled"))
        .filter(|i| {
            let eol = text(i, "end_of_life");
            eol.is_empty() || eol > today.as_str() || eol == "0000-00-00"
        })
        .filter(|i| bins.iter().any(|b| text(b, "item_code") == text(i, "name")))
        .map(|i| (text(&i, "name").to_string(), i))
        .collect();
    let mut factors = HashMap::new();
    if let Some(uom) = uom {
        for row in ctx
            .store
            .find("UOM Conversion Detail", &[("uom", Value::from(uom))])?
        {
            factors
                .entry(text(&row, "parent").to_string())
                .or_insert(number(&row, "conversion_factor"));
        }
    }
    let mut query = Vec::new();
    if let Some(item) = item_code {
        query.push(("parent", Value::from(item)));
    }
    let mut reorder: HashMap<String, Vec<Row>> = HashMap::new();
    for row in ctx.store.find("Item Reorder", &query)? {
        reorder
            .entry(text(&row, "parent").to_string())
            .or_default()
            .push(row);
    }
    Ok(Items {
        items,
        reorder,
        factors,
    })
}

/// `get_pos_reserved_qty_map`: qty POS Invoice terkirim yang belum dikonsolidasi, per (item, gudang).
fn pos_reserved(ctx: &mut Ctx<'_>) -> Result<HashMap<(String, String), Decimal>> {
    let mut out = HashMap::new();
    if !ctx.registry.has("POS Invoice") {
        return Ok(out);
    }
    let open: Vec<String> = ctx
        .store
        .find("POS Invoice", &[])?
        .iter()
        .filter(|r| text(r, "consolidated_invoice").is_empty())
        .map(|r| text(r, "name").to_string())
        .collect();
    for (child, qty) in [("POS Invoice Item", "stock_qty"), ("Packed Item", "qty")] {
        if !ctx.registry.has(child) {
            continue;
        }
        for row in ctx.store.find(child, &[("docstatus", Value::from(1))])? {
            if open.iter().any(|p| p == text(&row, "parent")) {
                let key = (
                    text(&row, "item_code").to_string(),
                    text(&row, "warehouse").to_string(),
                );
                *out.entry(key).or_insert(Decimal::ZERO) += number(&row, qty);
            }
        }
    }
    Ok(out)
}

fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let message = reposting_message(ctx)?;
    let uom = filter(filters, "include_uom");
    let mut columns = columns();
    let bins = bins(ctx, filters)?;
    let items = items(ctx, filter(filters, "item_code"), uom, &bins)?;
    let mut groups = Vec::new();
    if let Some(group) = filter(filters, "item_group") {
        groups.push(group.to_string());
        if store::get(ctx.store, "Item Group", group)?.is_some() {
            groups.extend(nestedset::descendants_of(ctx, "Item Group", group)?);
        }
    }
    let pos = pos_reserved(ctx)?;
    let (mut data, mut factors) = (Vec::new(), Vec::new());
    for bin in &bins {
        let item_code = text(bin, "item_code");
        let Some(item) = items.items.get(item_code) else {
            continue; // kemungkinan Item yang sudah end of life
        };
        if filter(filters, "brand").is_some_and(|b| b != text(item, "brand")) {
            continue;
        }
        if !groups.is_empty() && !groups.iter().any(|g| g == text(item, "item_group")) {
            continue;
        }
        let warehouse = text(bin, "warehouse");
        let (mut level, mut reorder_qty) = (Decimal::ZERO, Decimal::ZERO);
        for d in items.reorder.get(item_code).into_iter().flatten() {
            if text(d, "warehouse") == warehouse {
                level = number(d, "warehouse_reorder_level");
                reorder_qty = number(d, "warehouse_reorder_qty");
            }
        }
        let reserved_pos = pos
            .get(&(item_code.to_string(), warehouse.to_string()))
            .copied()
            .unwrap_or(Decimal::ZERO);
        let projected = number(bin, "projected_qty") - reserved_pos;
        let shortage = if (!level.is_zero() || !reorder_qty.is_zero()) && level > projected {
            level - projected
        } else {
            Decimal::ZERO
        };
        let mut row = Row::new();
        row.insert("item_code".into(), Value::from(text(item, "name")));
        for field in ["item_name", "description", "item_group", "brand"] {
            row.insert(field.into(), item.get(field).cloned().unwrap_or(Value::Null));
        }
        row.insert("warehouse".into(), Value::from(warehouse));
        row.insert(
            "stock_uom".into(),
            item.get("stock_uom").cloned().unwrap_or(Value::Null),
        );
        for field in BIN_QTY {
            row.insert((*field).into(), json_number(number(bin, field)));
        }
        row.insert("reserved_qty_for_pos".into(), json_number(reserved_pos));
        row.insert(
            "reserved_stock".into(),
            json_number(number(bin, "reserved_stock")),
        );
        row.insert("projected_qty".into(), json_number(projected));
        row.insert("re_order_level".into(), json_number(level));
        row.insert("re_order_qty".into(), json_number(reorder_qty));
        row.insert("shortage_qty".into(), json_number(shortage));
        data.push(row);
        if uom.is_some() {
            factors.push(items.factors.get(item_code).copied());
        }
    }
    let kinds: Vec<(&str, &str)> = QTY_COLUMNS.iter().map(|(f, _, _)| (*f, "qty")).collect();
    include_uom(&mut columns, &mut data, uom, &kinds, &factors);
    Ok(ReportResult {
        columns,
        result: data,
        message,
        ..ReportResult::default()
    })
}
