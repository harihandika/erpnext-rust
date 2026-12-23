//! Laporan Maintenance Schedules (MNT-07-001). Di ERPNext berupa Query Report; di sini Script Report dengan
//! kolom dan urutan yang sama.

use frappe_core::meta::serde_json::Value;
use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::report::{Column, Report, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Registry, Result};

/// Mendaftarkan laporan Maintenance.
pub fn register(reg: &mut Registry) {
    reg.report(Report {
        name: "Maintenance Schedules",
        ref_doctype: "Maintenance Schedule",
        roles: &[],
        add_total_row: false,
        execute: maintenance_schedules,
    });
}

fn column(fieldname: &str, label: &str, fieldtype: &str, options: Option<&str>) -> Column {
    Column {
        fieldname: fieldname.into(),
        label: label.into(),
        fieldtype: fieldtype.into(),
        options: options.map(str::to_string),
        width: Some(120),
        disable_total: false,
    }
}

fn all(ctx: &mut Ctx<'_>, doctype: &str, filters: Vec<Filter>) -> Result<Vec<Row>> {
    let query = ListQuery {
        fields: vec!["*".into()],
        filters,
        order_by: Some("idx asc".into()),
        ..ListQuery::default()
    };
    query::get_all(ctx, doctype, &query)
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn value(row: Option<&Row>, key: &str) -> Value {
    row.and_then(|r| r.get(key)).cloned().unwrap_or(Value::Null)
}

/// Jadwal kunjungan dari Maintenance Schedule yang sudah submit, urut tanggal lalu item.
pub fn maintenance_schedules(ctx: &mut Ctx<'_>, _filters: &Row) -> Result<ReportResult> {
    let columns = vec![
        column("schedule_date", "Schedule Date", "Date", None),
        column("item_code", "Item Code", "Link", Some("Item")),
        column("item_name", "Item Name", "Data", None),
        column("serial_no", "Serial No", "Data", None),
        column("sales_person", "Sales Person", "Data", None),
        column("customer", "Customer", "Link", Some("Customer")),
        column("customer_name", "Customer Name", "Data", None),
        column("customer_address", "Customer Address", "Data", None),
        column("sales_order", "Sales Order", "Link", Some("Sales Order")),
        column("company", "Company", "Link", Some("Company")),
    ];
    let mut lines: Vec<(String, String, Row)> = Vec::new();
    for schedule in all(ctx, "Maintenance Schedule", vec![Filter::eq("docstatus", 1)])? {
        let parent = vec![Filter::eq("parent", text(&schedule, "name"))];
        let items = all(ctx, "Maintenance Schedule Item", parent.clone())?;
        for detail in all(ctx, "Maintenance Schedule Detail", parent)? {
            let reference = text(&detail, "item_reference");
            let matched: Vec<&Row> = items
                .iter()
                .filter(|item| {
                    if reference.is_empty() {
                        text(item, "item_code") == text(&detail, "item_code")
                    } else {
                        text(item, "name") == reference
                    }
                })
                .collect();
            // LEFT JOIN: tanpa item yang cocok tetap satu baris.
            let matched: Vec<Option<&Row>> = if matched.is_empty() {
                vec![None]
            } else {
                matched.into_iter().map(Some).collect()
            };
            for item in matched {
                let mut row = Row::new();
                for (field, source) in [
                    ("schedule_date", "scheduled_date"),
                    ("item_code", "item_code"),
                    ("item_name", "item_name"),
                    ("serial_no", "serial_no"),
                    ("sales_person", "sales_person"),
                ] {
                    row.insert(field.into(), value(Some(&detail), source));
                }
                for (field, source) in [
                    ("customer", "customer"),
                    ("customer_name", "customer_name"),
                    ("customer_address", "address_display"),
                    ("company", "company"),
                ] {
                    row.insert(field.into(), value(Some(&schedule), source));
                }
                row.insert("sales_order".into(), value(item, "sales_order"));
                lines.push((
                    text(&detail, "scheduled_date").to_string(),
                    text(&detail, "item_code").to_string(),
                    row,
                ));
            }
        }
    }
    lines.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    Ok(ReportResult {
        columns,
        result: lines.into_iter().map(|(_, _, row)| row).collect(),
        ..ReportResult::default()
    })
}
