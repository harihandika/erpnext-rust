//! Script Report Quality Management (QMS-07-001), port `quality_management/report/review/review.py`.

use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::report::{Column, Report, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Registry, Result};

/// Mendaftarkan laporan Quality.
pub fn register(reg: &mut Registry) {
    reg.report(Report {
        name: "Review",
        ref_doctype: "Quality Action",
        roles: &["System Manager", "Quality Manager"],
        add_total_row: false,
        execute: review,
    });
}

fn column(fieldname: &str, label: &str, fieldtype: &str, options: Option<&str>, width: u32) -> Column {
    Column {
        fieldname: fieldname.into(),
        label: label.into(),
        fieldtype: fieldtype.into(),
        options: options.map(str::to_string),
        width: Some(width),
        disable_total: false,
    }
}

/// Review: Quality Action yang berasal dari Quality Review.
pub fn review(ctx: &mut Ctx<'_>, _filters: &Row) -> Result<ReportResult> {
    let query = ListQuery {
        fields: ["name", "corrective_preventive", "review", "date", "status"]
            .map(String::from)
            .to_vec(),
        filters: vec![Filter::new("review", "is", "set")],
        ..ListQuery::default()
    };
    Ok(ReportResult {
        columns: vec![
            column("name", "Name", "Link", Some("Quality Action"), 200),
            column("corrective_preventive", "Action", "Data", None, 200),
            column("review", "Review", "Link", Some("Quality Review"), 200),
            column("date", "Date", "Date", None, 120),
            column("status", "Status", "Data", None, 150),
        ],
        result: query::get_list(ctx, "Quality Action", &query)?,
        ..ReportResult::default()
    })
}
