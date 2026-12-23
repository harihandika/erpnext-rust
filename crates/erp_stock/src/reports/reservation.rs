//! Reserved Stock (STK-07-032): Stock Reservation Entry submitted dalam rentang tanggal dibuat.

use std::collections::HashMap;

use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::report::{Report, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Result, permissions};

use super::inventory::{result, row};
use super::{column, date_range, filter, json_number, number, text};

/// Laporan Reserved Stock.
pub const REPORT: Report = Report {
    name: "Reserved Stock",
    ref_doctype: "Stock Reservation Entry",
    roles: &["System Manager", "Stock Manager", "Stock User"],
    add_total_row: false,
    execute,
};

const COLUMNS: [(&str, &str, &str, Option<&str>, u32); 18] = [
    ("date", "Date", "Datetime", None, 150),
    ("warehouse", "Warehouse", "Link", Some("Warehouse"), 150),
    ("item_code", "Item", "Link", Some("Item"), 100),
    ("stock_uom", "Stock UOM", "Link", Some("UOM"), 100),
    ("voucher_qty", "Voucher Qty", "Float", None, 110),
    ("reserved_qty", "Reserved Qty", "Float", None, 110),
    ("delivered_qty", "Delivered Qty", "Float", None, 110),
    ("transferred_qty", "Transferred Qty", "Float", None, 110),
    ("consumed_qty", "Consumed Qty", "Float", None, 110),
    ("available_qty", "Available Qty to Reserve", "Float", None, 120),
    ("voucher_type", "Voucher Type", "Link", Some("DocType"), 110),
    (
        "voucher_no",
        "Voucher No",
        "Dynamic Link",
        Some("voucher_type"),
        120,
    ),
    (
        "from_voucher_type",
        "From Voucher Type",
        "Link",
        Some("DocType"),
        110,
    ),
    (
        "from_voucher_no",
        "From Voucher No",
        "Dynamic Link",
        Some("from_voucher_type"),
        120,
    ),
    (
        "stock_reservation_entry",
        "Stock Reservation Entry",
        "Link",
        Some("Stock Reservation Entry"),
        150,
    ),
    ("status", "Status", "Data", None, 120),
    ("project", "Project", "Link", Some("Project"), 100),
    ("company", "Company", "Link", Some("Company"), 110),
];

const MATCHED: [&str; 9] = [
    "item_code",
    "warehouse",
    "voucher_type",
    "voucher_no",
    "from_voucher_type",
    "from_voucher_no",
    "reservation_based_on",
    "status",
    "project",
];

fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    for field in ["company", "from_date", "to_date"] {
        if filter(filters, field).is_none() {
            return Err(Error::validation(format!("Please set {field}")));
        }
    }
    let (from, to) = date_range(filters)?;
    let columns = COLUMNS
        .iter()
        .map(|(name, label, kind, options, width)| column(name, label, kind, *options, *width))
        .collect();
    let company = filter(filters, "company").unwrap_or_default();
    let mut wanted = vec![("docstatus", Value::from(1)), ("company", Value::from(company))];
    for field in MATCHED {
        if let Some(value) = filter(filters, field) {
            wanted.push((field, Value::from(value)));
        }
    }
    if let Some(name) = filter(filters, "stock_reservation_entry") {
        wanted.push(("name", Value::from(name)));
    }
    let mut entries = permissions::get_list(ctx, "Stock Reservation Entry", &wanted)?;
    entries.retain(|e| {
        let day = text(e, "creation").get(..10).unwrap_or("");
        day >= from && day <= to
    });
    entries.sort_by_key(|e| (text(e, "creation").to_string(), text(e, "name").to_string()));
    let mut free: HashMap<(String, String), Decimal> = HashMap::new();
    for bin in ctx.store.find("Bin", &[])? {
        free.insert(
            (text(&bin, "item_code").into(), text(&bin, "warehouse").into()),
            number(&bin, "actual_qty") - number(&bin, "reserved_stock"),
        );
    }
    let rows = entries
        .iter()
        .map(|entry| {
            let key = (
                text(entry, "item_code").to_string(),
                text(entry, "warehouse").to_string(),
            );
            let available = free.get(&key).copied().unwrap_or_default();
            row(COLUMNS
                .iter()
                .map(|(name, _, kind, _, _)| {
                    let value = match *name {
                        "date" => entry.get("creation").cloned().unwrap_or(Value::Null),
                        "available_qty" => json_number(available),
                        "stock_reservation_entry" => Value::from(text(entry, "name")),
                        field if *kind == "Float" => json_number(number(entry, field)),
                        field => entry.get(field).cloned().unwrap_or(Value::Null),
                    };
                    (*name, value)
                })
                .collect())
        })
        .collect();
    Ok(result(columns, rows))
}
