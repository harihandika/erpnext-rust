//! Delayed Item Report (STK-07-008) dan Delayed Order Report (STK-07-009).

use std::collections::{HashMap, HashSet};

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::report::{Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, nestedset};

use super::inventory::{date, result, row};
use super::{column, date_range, filter, flag, json_number, number, text};

const ROLES: &[&str] = &[
    "Accounts User",
    "Sales User",
    "Stock Manager",
    "Stock User",
    "Maintenance User",
];

/// Laporan di berkas ini.
pub const REPORTS: [Report; 2] = [
    Report {
        name: "Delayed Item Report",
        ref_doctype: "Delivery Note",
        roles: ROLES,
        add_total_row: false,
        execute: delayed_items,
    },
    Report {
        name: "Delayed Order Report",
        ref_doctype: "Delivery Note",
        roles: ROLES,
        add_total_row: false,
        execute: delayed_orders,
    },
];

fn value(row: &Row, key: &str) -> Value {
    row.get(key).cloned().unwrap_or(Value::Null)
}

/// Satu baris pengiriman yang terlambat.
struct Late {
    order: String,
    posting_date: String,
    delivery_date: String,
    days: i64,
    parent: Row,
    line: Row,
}

fn group_set(ctx: &mut Ctx<'_>, doctype: &str, group: Option<&str>) -> Result<Option<HashSet<String>>> {
    let Some(group) = group else {
        return Ok(None);
    };
    let mut set: HashSet<String> = nestedset::descendants_of(ctx, doctype, group)?
        .into_iter()
        .collect();
    set.insert(group.to_string());
    Ok(Some(set))
}

/// Baris Delivery Note / Sales Invoice yang dikirim sesudah tanggal janji di Sales Order. `consolidated`
/// memakai tanggal di Sales Order, bukan di barisnya.
fn late_lines(ctx: &mut Ctx<'_>, filters: &Row, consolidated: bool) -> Result<Vec<Late>> {
    let (from, to) = date_range(filters)?;
    let doctype = filter(filters, "based_on").unwrap_or("Delivery Note");
    let order_field = match doctype {
        "Sales Invoice" => "sales_order",
        "Delivery Note" => "against_sales_order",
        other => return Err(Error::validation(format!("Invalid Based On {other}"))),
    };
    let child = format!("{doctype} Item");
    if !ctx.registry.has(doctype) || !ctx.registry.has(&child) {
        return Ok(Vec::new());
    }
    let items = group_set(ctx, "Item Group", filter(filters, "item_group"))?;
    let customers = group_set(ctx, "Customer Group", filter(filters, "customer_group"))?;
    let order = filter(filters, "sales_order");
    let parents: HashMap<String, Row> = ctx
        .store
        .find(doctype, &[("docstatus", Value::from(1))])?
        .into_iter()
        .filter(|p| {
            let posted = text(p, "posting_date");
            !flag(p, "is_return")
                && posted >= from
                && posted <= to
                && (doctype != "Sales Invoice" || (flag(p, "update_stock") && !flag(p, "is_pos")))
                && ["customer", "company"]
                    .iter()
                    .all(|f| filter(filters, f).is_none_or(|v| v == text(p, f)))
                && customers
                    .as_ref()
                    .is_none_or(|g| g.contains(text(p, "customer_group")))
        })
        .map(|p| (text(&p, "name").to_string(), p))
        .collect();
    let mut promised: HashMap<String, String> = HashMap::new();
    let mut out = Vec::new();
    for line in ctx.store.find(&child, &[("parenttype", Value::from(doctype))])? {
        let sales_order = text(&line, order_field).to_string();
        let Some(parent) = parents.get(text(&line, "parent")) else {
            continue;
        };
        if sales_order.is_empty()
            || order.is_some_and(|o| o != sales_order)
            || items
                .as_ref()
                .is_some_and(|g| !g.contains(text(&line, "item_group")))
        {
            continue;
        }
        let key = if consolidated {
            sales_order.clone()
        } else {
            text(&line, "so_detail").to_string()
        };
        let delivery_date = match promised.get(&key) {
            Some(found) => found.clone(),
            None => {
                let source = if consolidated {
                    "Sales Order"
                } else {
                    "Sales Order Item"
                };
                let found = store::get(ctx.store, source, &key)?
                    .filter(|r| consolidated || text(r, "parent") == sales_order)
                    .map(|r| text(&r, "delivery_date").to_string())
                    .unwrap_or_default();
                promised.insert(key, found.clone());
                found
            }
        };
        let posting_date = text(parent, "posting_date").to_string();
        let days = match (date(&posting_date), date(&delivery_date)) {
            (Some(sent), Some(due)) => (sent - due).num_days(),
            _ => 0,
        };
        if days > 0 {
            out.push(Late {
                order: sales_order,
                posting_date,
                delivery_date,
                days,
                parent: parent.clone(),
                line,
            });
        }
    }
    out.sort_by(|a, b| {
        (text(&a.parent, "name"), number(&a.line, "idx"))
            .cmp(&(text(&b.parent, "name"), number(&b.line, "idx")))
    });
    Ok(out)
}

fn late_row(late: &Late) -> Row {
    row(vec![
        ("name", value(&late.parent, "name")),
        ("customer", value(&late.parent, "customer")),
        (
            "shipping_address_name",
            value(&late.parent, "shipping_address_name"),
        ),
        ("delivery_date", json!(late.delivery_date)),
        ("posting_date", json!(late.posting_date)),
        ("item_code", value(&late.line, "item_code")),
        ("item_name", value(&late.line, "item_name")),
        ("qty", value(&late.line, "qty")),
        ("rate", value(&late.line, "rate")),
        ("amount", value(&late.line, "amount")),
        ("grand_total", value(&late.parent, "grand_total")),
        ("delayed_days", json!(late.days)),
        ("sales_order", json!(late.order)),
        ("po_no", value(&late.parent, "po_no")),
    ])
}

type Spec = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    u32,
);

fn table(filters: &Row, middle: &[Spec], rows: Vec<Row>) -> ReportResult {
    let based_on = filter(filters, "based_on").unwrap_or("Delivery Note");
    let head: [Spec; 4] = [
        ("customer", "Customer", "Link", Some("Customer"), 200),
        (
            "shipping_address_name",
            "Shipping Address",
            "Link",
            Some("Address"),
            120,
        ),
        ("delivery_date", "Expected Delivery Date", "Date", None, 100),
        ("posting_date", "Actual Delivery Date", "Date", None, 100),
    ];
    let mut columns = vec![column("name", based_on, "Link", Some(based_on), 100)];
    columns.extend(
        head.iter()
            .chain(middle)
            .map(|(f, l, t, o, w)| column(f, l, t, *o, *w)),
    );
    result(columns, rows)
}

fn delayed_items(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let rows = late_lines(ctx, filters, false)?.iter().map(late_row).collect();
    Ok(table(
        filters,
        &[
            ("item_code", "Item Code", "Link", Some("Item"), 100),
            ("item_name", "Item Name", "Data", None, 100),
            ("qty", "Quantity", "Float", None, 100),
            ("rate", "Rate", "Currency", None, 100),
            ("amount", "Amount", "Currency", None, 100),
            ("delayed_days", "Delayed Days", "Int", None, 100),
            ("sales_order", "Sales Order", "Link", Some("Sales Order"), 100),
            ("po_no", "Customer PO", "Data", None, 100),
        ],
        rows,
    ))
}

fn delayed_orders(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let late = late_lines(ctx, filters, true)?;
    // pengiriman terakhir per Sales Order (baris retur/nol diabaikan)
    let mut last: Vec<&Late> = Vec::new();
    for line in late.iter().filter(|l| number(&l.line, "qty").is_sign_positive()) {
        if number(&line.line, "qty").is_zero() {
            continue;
        }
        match last.iter_mut().find(|l| l.order == line.order) {
            Some(found) => {
                if line.posting_date > found.posting_date {
                    *found = line;
                }
            }
            None => last.push(line),
        }
    }
    let mut rows = Vec::new();
    for line in last {
        let mut out = late_row(line);
        let total = store::get(ctx.store, "Sales Order", &line.order)?
            .map(|o| json_number(number(&o, "grand_total")))
            .unwrap_or(Value::Null);
        out.insert("grand_total".to_string(), total);
        rows.push(out);
    }
    Ok(table(
        filters,
        &[
            ("grand_total", "Amount", "Currency", None, 100),
            ("delayed_days", "Delayed Days", "Int", None, 100),
            ("sales_order", "Sales Order", "Link", Some("Sales Order"), 150),
            ("po_no", "Customer PO", "Data", None, 110),
        ],
        rows,
    ))
}
