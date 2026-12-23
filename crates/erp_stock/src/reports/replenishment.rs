//! Laporan kebutuhan ulang: Item Balance (Simple) (STK-07-016), Items To Be Requested (024), Itemwise
//! Recommended Reorder Level (025), Material Requests tanpa Supplier Quotation (027), dan Requested Items To
//! Be Transferred (031).

use std::collections::{HashMap, HashSet};

use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::report::{Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result, nestedset};

use super::inventory::{permitted, result, row};
use super::{
    allowed_companies, allowed_warehouses, column, date_range, filter, flag, json_number, number, text,
};

const MR_ROLES: &[&str] = &["Purchase Manager", "Stock Manager", "Stock User", "Purchase User"];

/// Laporan di berkas ini.
pub const REPORTS: [Report; 5] = [
    Report {
        name: "Item Balance (Simple)",
        ref_doctype: "Bin",
        roles: &["Sales User", "Purchase User", "Stock User"],
        add_total_row: false,
        execute: item_balance,
    },
    Report {
        name: "Items To Be Requested",
        ref_doctype: "Material Request",
        roles: MR_ROLES,
        add_total_row: false,
        execute: to_be_requested,
    },
    Report {
        name: "Itemwise Recommended Reorder Level",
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
        add_total_row: false,
        execute: reorder_level,
    },
    Report {
        name: "Material Requests for which Supplier Quotations are not created",
        ref_doctype: "Material Request",
        roles: MR_ROLES,
        add_total_row: false,
        execute: without_quotation,
    },
    Report {
        name: "Requested Items To Be Transferred",
        ref_doctype: "Stock Entry",
        roles: &[
            "Stock User",
            "Manufacturing User",
            "Manufacturing Manager",
            "Stock Manager",
        ],
        add_total_row: true,
        execute: to_be_transferred,
    },
];

type Spec = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    u32,
);

fn table(columns: &[Spec], rows: Vec<Row>) -> ReportResult {
    result(
        columns
            .iter()
            .map(|(f, l, t, o, w)| column(f, l, t, *o, *w))
            .collect(),
        rows,
    )
}

fn value(row: &Row, key: &str) -> Value {
    row.get(key).cloned().unwrap_or(Value::Null)
}

fn item_balance(ctx: &mut Ctx<'_>, _filters: &Row) -> Result<ReportResult> {
    let warehouses = allowed_warehouses(ctx)?;
    let items = permitted(ctx, "Item")?;
    let bins = ctx.store.find("Bin", &[])?;
    let mut out = Vec::new();
    for item in ctx.store.find("Item", &[])? {
        let code = text(&item, "item_code");
        if items
            .as_ref()
            .is_some_and(|i| !i.iter().any(|n| n == text(&item, "name")))
        {
            continue;
        }
        let mut stock: Vec<Option<&Row>> = bins
            .iter()
            .filter(|b| {
                text(b, "item_code") == code
                    && warehouses
                        .as_ref()
                        .is_none_or(|w| w.iter().any(|n| n == text(b, "warehouse")))
            })
            .map(Some)
            .collect();
        if stock.is_empty() {
            stock.push(None);
        }
        for bin in stock {
            out.push(row(vec![
                ("item_code", json!(code)),
                ("item_name", value(&item, "item_name")),
                ("item_group", value(&item, "item_group")),
                ("brand", value(&item, "brand")),
                ("description", value(&item, "description")),
                ("warehouse", bin.map_or(Value::Null, |b| value(b, "warehouse"))),
                (
                    "actual_qty",
                    bin.map_or(Value::Null, |b| json_number(number(b, "actual_qty"))),
                ),
            ]));
        }
    }
    Ok(table(
        &[
            ("item_code", "Item", "Link", Some("Item"), 120),
            ("item_name", "Item Name", "Data", None, 150),
            ("item_group", "Item Group", "Link", Some("Item Group"), 120),
            ("brand", "Brand", "Link", Some("Brand"), 120),
            ("description", "Description", "Data", None, 150),
            ("warehouse", "Warehouse", "Link", Some("Warehouse"), 120),
            ("actual_qty", "Balance Qty", "Float", None, 140),
        ],
        out,
    ))
}

fn to_be_requested(ctx: &mut Ctx<'_>, _filters: &Row) -> Result<ReportResult> {
    let warehouses = allowed_warehouses(ctx)?;
    let items = permitted(ctx, "Item")?;
    let enabled: HashSet<String> = ctx
        .store
        .find("Item", &[])?
        .iter()
        .filter(|i| !flag(i, "disabled"))
        .map(|i| text(i, "name").to_string())
        .collect();
    let mut bins = ctx.store.find("Bin", &[])?;
    bins.retain(|b| {
        let code = text(b, "item_code");
        number(b, "projected_qty") < Decimal::ZERO
            && enabled.contains(code)
            && items.as_ref().is_none_or(|i| i.iter().any(|n| n == code))
            && warehouses
                .as_ref()
                .is_none_or(|w| w.iter().any(|n| n == text(b, "warehouse")))
    });
    bins.sort_by_key(|b| number(b, "projected_qty"));
    let out = bins
        .iter()
        .map(|b| {
            let qty = |key| json_number(number(b, key));
            row(vec![
                ("item_code", value(b, "item_code")),
                ("warehouse", value(b, "warehouse")),
                ("actual_qty", qty("actual_qty")),
                ("indented_qty", qty("indented_qty")),
                ("reserved_qty", qty("reserved_qty")),
                ("ordered_qty", qty("ordered_qty")),
                ("projected_qty", qty("projected_qty")),
            ])
        })
        .collect();
    Ok(table(
        &[
            ("item_code", "Item", "Link", Some("Item"), 120),
            ("warehouse", "Warehouse", "Link", Some("Warehouse"), 120),
            ("actual_qty", "Actual", "Float", None, 90),
            ("indented_qty", "Requested", "Float", None, 90),
            ("reserved_qty", "Reserved", "Float", None, 90),
            ("ordered_qty", "Ordered", "Float", None, 90),
            ("projected_qty", "Projected", "Float", None, 90),
        ],
        out,
    ))
}

/// Qty keluar per item dalam rentang tanggal: `(konsumsi, pengiriman)`.
fn outgoing(ctx: &mut Ctx<'_>, from: &str, to: &str) -> Result<HashMap<String, (Decimal, Decimal)>> {
    const NOT_CONSUMPTION: [&str; 5] = [
        "Delivery Note",
        "Sales Invoice",
        "Purchase Receipt",
        "Purchase Invoice",
        "Stock Reconciliation",
    ];
    const NOT_PURPOSE: [&str; 3] = [
        "Material Transfer for Manufacture",
        "Material Transfer",
        "Send to Subcontractor",
    ];
    let companies = allowed_companies(ctx, "Stock Ledger Entry")?;
    let mut out: HashMap<String, (Decimal, Decimal)> = HashMap::new();
    let mut transfers: HashMap<String, bool> = HashMap::new();
    for sle in ctx
        .store
        .find("Stock Ledger Entry", &[("is_cancelled", Value::from(0))])?
    {
        let date = text(&sle, "posting_date");
        let permitted = companies
            .as_ref()
            .is_none_or(|c| c.iter().any(|n| n == text(&sle, "company")));
        if date < from || date > to || !permitted {
            continue;
        }
        let kind = text(&sle, "voucher_type");
        let code = text(&sle, "item_code").to_string();
        let qty = number(&sle, "actual_qty");
        if matches!(kind, "Delivery Note" | "Sales Invoice") {
            out.entry(code).or_default().1 -= qty;
            continue;
        }
        if qty >= Decimal::ZERO || NOT_CONSUMPTION.contains(&kind) {
            continue;
        }
        let voucher = text(&sle, "voucher_no").to_string();
        let skipped = match transfers.get(&voucher) {
            Some(found) => *found,
            None => {
                let mut found = false;
                if kind == "Stock Entry" && ctx.registry.has("Stock Entry") {
                    found = store::get(ctx.store, "Stock Entry", &voucher)?
                        .is_some_and(|e| NOT_PURPOSE.contains(&text(&e, "purpose")));
                } else if kind == "Subcontracting Receipt" && ctx.registry.has(kind) {
                    found = store::get(ctx.store, kind, &voucher)?.is_some_and(|r| flag(&r, "is_return"));
                }
                transfers.insert(voucher, found);
                found
            }
        };
        if !skipped {
            // ERPNext: `abs(sum(actual_qty))` atas baris negatif
            out.entry(code).or_default().0 -= qty;
        }
    }
    Ok(out)
}

fn reorder_level(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let (from, to) = date_range(filters)?;
    let parse = |v: &str| super::inventory::date(v);
    let days = match (parse(from), parse(to)) {
        (Some(a), Some(b)) => Decimal::from((b - a).num_days() + 1),
        _ => Decimal::ONE,
    };
    let groups = match filter(filters, "item_group") {
        Some(group) => {
            let mut groups = vec![group.to_string()];
            if store::get(ctx.store, "Item Group", group)?.is_some() {
                groups.extend(nestedset::descendants_of(ctx, "Item Group", group)?);
            }
            Some(groups)
        }
        None => None,
    };
    let brand = filter(filters, "brand");
    let allowed = permitted(ctx, "Item")?;
    let used = outgoing(ctx, from, to)?;
    let precision = match ctx.numbers.float_precision.unwrap_or(0) {
        0 => 3,
        p => p,
    };
    let mut out = Vec::new();
    for item in ctx.store.find("Item", &[("is_stock_item", Value::from(1))])? {
        let name = text(&item, "name");
        if flag(&item, "disabled")
            || brand.is_some_and(|b| b != text(&item, "brand"))
            || groups
                .as_ref()
                .is_some_and(|g| !g.iter().any(|n| n == text(&item, "item_group")))
            || allowed.as_ref().is_some_and(|i| !i.iter().any(|n| n == name))
        {
            continue;
        }
        let (consumed, delivered) = used.get(name).copied().unwrap_or_default();
        let total = consumed + delivered;
        let daily = frappe_core::num::rounded(total / days, precision, ctx.numbers.rounding);
        let level = daily * number(&item, "lead_time_days") + number(&item, "safety_stock");
        out.push(row(vec![
            ("item", json!(name)),
            ("item_name", value(&item, "item_name")),
            ("item_group", value(&item, "item_group")),
            ("brand", value(&item, "brand")),
            ("description", value(&item, "description")),
            ("safety_stock", json_number(number(&item, "safety_stock"))),
            ("lead_time_days", json_number(number(&item, "lead_time_days"))),
            ("consumed", json_number(consumed)),
            ("delivered", json_number(delivered)),
            ("total_outgoing", json_number(total)),
            ("avg_daily_outgoing", json_number(daily)),
            ("reorder_level", json_number(level)),
        ]));
    }
    Ok(table(
        &[
            ("item", "Item", "Link", Some("Item"), 120),
            ("item_name", "Item Name", "Data", None, 120),
            ("item_group", "Item Group", "Link", Some("Item Group"), 100),
            ("brand", "Brand", "Link", Some("Brand"), 100),
            ("description", "Description", "Data", None, 160),
            ("safety_stock", "Safety Stock", "Float", None, 160),
            ("lead_time_days", "Lead Time Days", "Float", None, 120),
            ("consumed", "Consumed", "Float", None, 120),
            ("delivered", "Delivered", "Float", None, 120),
            ("total_outgoing", "Total Outgoing", "Float", None, 120),
            ("avg_daily_outgoing", "Avg Daily Outgoing", "Float", None, 160),
            ("reorder_level", "Reorder Level", "Float", None, 120),
        ],
        out,
    ))
}

/// Baris Material Request tersubmit (tidak Stopped) berjenis `kinds`, urut tanggal transaksi.
fn requested_lines(ctx: &mut Ctx<'_>, kinds: &[&str]) -> Result<Vec<(Row, Row)>> {
    let mut requests = ctx
        .store
        .find("Material Request", &[("docstatus", Value::from(1))])?;
    requests.retain(|r| kinds.contains(&text(r, "material_request_type")) && text(r, "status") != "Stopped");
    requests.sort_by(|a, b| {
        (text(a, "transaction_date"), text(a, "name")).cmp(&(text(b, "transaction_date"), text(b, "name")))
    });
    let lines = ctx.store.find("Material Request Item", &[])?;
    let mut out = Vec::new();
    for request in &requests {
        let mut own: Vec<&Row> = lines
            .iter()
            .filter(|l| text(l, "parent") == text(request, "name"))
            .collect();
        own.sort_by_key(|l| number(l, "idx"));
        out.extend(own.into_iter().map(|l| (request.clone(), l.clone())));
    }
    Ok(out)
}

fn request_row(request: &Row, line: &Row, extra: Vec<(&str, Value)>) -> Row {
    let mut out = row(vec![
        ("material_request", value(request, "name")),
        ("date", value(request, "transaction_date")),
        ("item_code", value(line, "item_code")),
        ("item_name", value(line, "item_name")),
        ("description", value(line, "description")),
        ("company", value(request, "company")),
    ]);
    out.extend(extra.into_iter().map(|(k, v)| (k.to_string(), v)));
    out
}

fn without_quotation(ctx: &mut Ctx<'_>, _filters: &Row) -> Result<ReportResult> {
    let quoted: HashSet<String> = if ctx.registry.has("Supplier Quotation Item") {
        ctx.store
            .find("Supplier Quotation Item", &[("docstatus", Value::from(1))])?
            .iter()
            .map(|r| text(r, "material_request_item").to_string())
            .collect()
    } else {
        HashSet::new()
    };
    let out = requested_lines(ctx, &["Purchase"])?
        .iter()
        .filter(|(_, line)| !quoted.contains(text(line, "name")))
        .map(|(request, line)| request_row(request, line, vec![("qty", json_number(number(line, "qty")))]))
        .collect();
    Ok(table(
        &[
            (
                "material_request",
                "Material Request",
                "Link",
                Some("Material Request"),
                120,
            ),
            ("date", "Date", "Date", None, 100),
            ("item_code", "Item Code", "Link", Some("Item"), 120),
            ("qty", "Qty", "Float", None, 100),
            ("item_name", "Item Name", "Data", None, 150),
            ("description", "Description", "Data", None, 200),
            ("company", "Company", "Link", Some("Company"), 120),
        ],
        out,
    ))
}

fn to_be_transferred(ctx: &mut Ctx<'_>, _filters: &Row) -> Result<ReportResult> {
    let out = requested_lines(ctx, &["Material Transfer", "Material Issue"])?
        .iter()
        .filter(|(_, line)| number(line, "ordered_qty") < number(line, "stock_qty"))
        .map(|(request, line)| {
            let (qty, done) = (number(line, "stock_qty"), number(line, "ordered_qty"));
            request_row(
                request,
                line,
                vec![
                    ("qty", json_number(qty)),
                    ("stock_uom", value(line, "stock_uom")),
                    ("transferred_qty", json_number(done)),
                    ("qty_to_transfer", json_number(qty - done)),
                ],
            )
        })
        .collect();
    Ok(table(
        &[
            (
                "material_request",
                "Material Request",
                "Link",
                Some("Material Request"),
                120,
            ),
            ("date", "Date", "Date", None, 100),
            ("item_code", "Item Code", "Link", Some("Item"), 120),
            ("qty", "Qty", "Float", None, 100),
            ("stock_uom", "Stock UOM", "Link", Some("UOM"), 80),
            ("transferred_qty", "Transferred Qty", "Float", None, 100),
            ("qty_to_transfer", "Qty to Transfer", "Float", None, 100),
            ("item_name", "Item Name", "Data", None, 150),
            ("description", "Description", "Data", None, 200),
            ("company", "Company", "Link", Some("Company"), 120),
        ],
        out,
    ))
}
