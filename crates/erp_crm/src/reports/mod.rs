//! Script Report CRM (CRM-07), port `erpnext/crm/report/*` di atas kerangka `frappe_core::report`.
//!
//! DocType dari modul lain (Quotation, Sales Invoice, Communication, ...) dibaca bila terdaftar di registry;
//! bila tidak, barisnya dianggap kosong.

use std::collections::HashMap;

use frappe_core::meta::chrono::{Duration, NaiveDate};
use frappe_core::meta::serde_json::Value;
use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::report::{Column, Report, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Registry, Result};

pub mod leads;
pub mod opportunities;
pub mod pipeline;

const ROLES: &[&str] = &["Sales User", "Sales Manager"];
const LEAD_ROLES: &[&str] = &["Sales User", "Sales Manager", "System Manager"];

type Execute = fn(&mut Ctx<'_>, &Row) -> Result<ReportResult>;

const fn report(
    name: &'static str,
    ref_doctype: &'static str,
    roles: &'static [&'static str],
    execute: Execute,
) -> Report {
    Report {
        name,
        ref_doctype,
        roles,
        add_total_row: false,
        execute,
    }
}

/// Mendaftarkan laporan CRM.
pub fn register(reg: &mut Registry) -> &mut Registry {
    for item in [
        report(
            "Campaign Efficiency",
            "Lead",
            LEAD_ROLES,
            leads::campaign_efficiency,
        ),
        report(
            "Lead Owner Efficiency",
            "Lead",
            LEAD_ROLES,
            leads::lead_owner_efficiency,
        ),
        report("Lead Details", "Lead", LEAD_ROLES, leads::lead_details),
        report(
            "Prospects Engaged But Not Converted",
            "Lead",
            LEAD_ROLES,
            leads::prospects_engaged,
        ),
        report(
            "First Response Time for Opportunity",
            "Opportunity",
            ROLES,
            opportunities::first_response_time,
        ),
        report(
            "Lead Conversion Time",
            "Opportunity",
            ROLES,
            opportunities::lead_conversion_time,
        ),
        report(
            "Lost Opportunity",
            "Opportunity",
            ROLES,
            opportunities::lost_opportunity,
        ),
        report(
            "Opportunity Summary by Sales Stage",
            "Opportunity",
            ROLES,
            pipeline::summary_by_sales_stage,
        ),
        report(
            "Sales Pipeline Analytics",
            "Opportunity",
            ROLES,
            pipeline::sales_pipeline_analytics,
        ),
    ] {
        reg.report(item);
    }
    reg
}

pub(crate) fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `flt` sebagai `f64` (kolom desimal bisa berupa angka atau teks).
pub(crate) fn number(row: &Row, key: &str) -> f64 {
    match row.get(key) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Bagian tanggal (`YYYY-MM-DD`) dari teks tanggal atau waktu.
pub(crate) fn date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.get(..10).unwrap_or(value), "%Y-%m-%d").ok()
}

/// `validate_date_range` di `accounts/report/utils.py`.
pub(crate) fn validate_date_range(filters: &Row) -> Result<()> {
    match (date(text(filters, "from_date")), date(text(filters, "to_date"))) {
        (Some(from), Some(to)) if from > to => Err(Error::validation("From Date must be before To Date")),
        _ => Ok(()),
    }
}

/// Filter `creation` di antara `from_date` dan `to_date` (seluruh hari `to_date`).
pub(crate) fn creation_range(filters: &Row) -> Vec<Filter> {
    let mut out = Vec::new();
    if let Some(from) = date(text(filters, "from_date")) {
        out.push(Filter::new("creation", ">=", format!("{from} 00:00:00")));
    }
    if let Some(to) = date(text(filters, "to_date")) {
        let next = to + Duration::days(1);
        out.push(Filter::new("creation", "<", format!("{next} 00:00:00")));
    }
    out
}

fn list_query(filters: Vec<Filter>, order_by: Option<&str>) -> ListQuery {
    ListQuery {
        fields: vec!["*".into()],
        filters,
        order_by: order_by.map(str::to_string),
        ..ListQuery::default()
    }
}

/// `frappe.get_list`: hanya baris yang boleh dilihat pengguna.
pub(crate) fn visible(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    filters: Vec<Filter>,
    order_by: Option<&str>,
) -> Result<Vec<Row>> {
    if !ctx.registry.has(doctype) {
        return Ok(Vec::new());
    }
    query::get_list(ctx, doctype, &list_query(filters, order_by))
}

/// `frappe.get_all` / `frappe.qb`: tanpa pemeriksaan permission.
pub(crate) fn all(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    filters: Vec<Filter>,
    order_by: Option<&str>,
) -> Result<Vec<Row>> {
    if !ctx.registry.has(doctype) {
        return Ok(Vec::new());
    }
    query::get_all(ctx, doctype, &list_query(filters, order_by))
}

/// Filter `field in (values)`.
pub(crate) fn within(field: &str, values: &[String]) -> Filter {
    Filter::new(field, "in", Value::from(values.to_vec()))
}

/// Kolom dengan lebar.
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

/// Kelompokkan baris menurut teks kolom `key`, urutan kemunculan pertama dipertahankan.
pub(crate) fn group_by(rows: Vec<Row>, key: &str) -> Vec<(String, Vec<Row>)> {
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<(String, Vec<Row>)> = Vec::new();
    for row in rows {
        let value = text(&row, key).to_string();
        let at = *index.entry(value.clone()).or_insert_with(|| {
            out.push((value, Vec::new()));
            out.len() - 1
        });
        out[at].1.push(row);
    }
    out
}
