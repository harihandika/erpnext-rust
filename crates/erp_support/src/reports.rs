//! Script Report Support (SUP-07), port `erpnext/support/report/*`: First Response Time for Issues, Issue
//! Analytics, Issue Summary, dan Support Hour Distribution.

use std::collections::{BTreeMap, HashMap};

use frappe_core::meta::chrono::{Datelike, Duration, Months, NaiveDate, NaiveDateTime, Timelike};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::report::{Column, Report, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Registry, Result};

use crate::util::text;

type Execute = fn(&mut Ctx<'_>, &Row) -> Result<ReportResult>;

const fn report(
    name: &'static str,
    roles: &'static [&'static str],
    add_total_row: bool,
    execute: Execute,
) -> Report {
    Report {
        name,
        ref_doctype: "Issue",
        roles,
        add_total_row,
        execute,
    }
}

const TEAM: &[&str] = &["Support Team"];

/// Mendaftarkan laporan Support.
pub fn register(reg: &mut Registry) -> &mut Registry {
    for item in [
        report("First Response Time for Issues", TEAM, false, first_response_time),
        report("Issue Analytics", TEAM, true, issue_analytics),
        report("Issue Summary", TEAM, false, issue_summary),
        report(
            "Support Hour Distribution",
            &["Support Team", "System Manager"],
            false,
            support_hour_distribution,
        ),
    ] {
        reg.report(item);
    }
    reg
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

/// `frappe.scrub`.
fn scrub(value: &str) -> String {
    value.replace([' ', '-'], "_").to_lowercase()
}

fn number(row: &Row, key: &str) -> Option<f64> {
    match row.get(key) {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    }
}

fn date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.get(..10).unwrap_or(value), "%Y-%m-%d").ok()
}

fn datetime(value: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f").ok()
}

fn validate_date_range(filters: &Row) -> Result<()> {
    match (date(text(filters, "from_date")), date(text(filters, "to_date"))) {
        (Some(from), Some(to)) if from > to => Err(Error::validation("From Date must be before To Date")),
        _ => Ok(()),
    }
}

fn period_filter(filters: &Row) -> Option<(NaiveDate, NaiveDate)> {
    Some((date(text(filters, "from_date"))?, date(text(filters, "to_date"))?))
}

/// `frappe.get_list("Issue", ...)`.
fn issues(ctx: &mut Ctx<'_>, filters: Vec<Filter>) -> Result<Vec<Row>> {
    let query = ListQuery {
        fields: vec!["*".into()],
        filters,
        ..ListQuery::default()
    };
    query::get_list(ctx, "Issue", &query)
}

/// Daftar penerima tugas dari kolom `_assign`.
fn assignees(row: &Row) -> Vec<String> {
    serde_json::from_str(text(row, "_assign")).unwrap_or_default()
}

fn assigned_filter(user: &str) -> Filter {
    let pattern = user.replace('%', "\\%").replace('_', "\\_");
    Filter::new("_assign", "like", format!("%\"{pattern}\"%"))
}

/// First Response Time for Issues: rata-rata (detik) per tanggal dibuat, terbaru dulu.
pub fn first_response_time(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let columns = vec![
        column("creation_date", "Date", "Date", None, 300),
        column(
            "first_response_time",
            "First Response Time",
            "Duration",
            None,
            300,
        ),
    ];
    let mut by_day: BTreeMap<NaiveDate, (i64, i64)> = BTreeMap::new();
    if let Some((from, to)) = period_filter(filters) {
        let mut query = Vec::new();
        if !text(filters, "company").is_empty() {
            query.push(Filter::eq("company", text(filters, "company")));
        }
        for issue in issues(ctx, query)? {
            let (Some(created), Some(responded)) = (
                datetime(text(&issue, "creation")),
                datetime(text(&issue, "first_responded_on")),
            ) else {
                continue;
            };
            let day = created.date();
            let seconds = responded.and_utc().timestamp() - created.and_utc().timestamp();
            if day < from || day > to || seconds <= 0 {
                continue;
            }
            let entry = by_day.entry(day).or_insert((0, 0));
            entry.0 += seconds;
            entry.1 += 1;
        }
    }
    let result = by_day
        .into_iter()
        .rev()
        .map(|(day, (sum, count))| {
            let mut row = Row::new();
            row.insert("creation_date".into(), Value::from(day.to_string()));
            row.insert(
                "first_response_time".into(),
                Value::from(sum as f64 / count as f64),
            );
            row
        })
        .collect();
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}

/// Filter yang sama untuk Issue Analytics dan Issue Summary.
fn common_filters(filters: &Row, from: NaiveDate, to: NaiveDate, escape: bool) -> Vec<Filter> {
    let mut query = vec![Filter::new(
        "opening_date",
        "between",
        Value::from(vec![from.to_string(), to.to_string()]),
    )];
    let user = text(filters, "assigned_to");
    if !user.is_empty() {
        query.push(if escape {
            assigned_filter(user)
        } else {
            Filter::new("_assign", "like", format!("%\"{user}\"%"))
        });
    }
    for entry in ["company", "status", "priority", "customer", "project"] {
        if !text(filters, entry).is_empty() {
            query.push(Filter::eq(entry, text(filters, entry)));
        }
    }
    query
}

/// (`based_on`, kolom Issue, kunci baris).
fn based_on(filters: &Row) -> Result<(&'static str, &'static str)> {
    Ok(match text(filters, "based_on") {
        "Customer" => ("customer", "customer"),
        "Assigned To" => ("_assign", "user"),
        "Issue Type" => ("issue_type", "issue_type"),
        "Issue Priority" => ("priority", "priority"),
        other => return Err(Error::validation(format!("Invalid Based On: {other}"))),
    })
}

fn entity_column(key: &str) -> Column {
    match key {
        "customer" => column("customer", "Customer", "Link", Some("Customer"), 200),
        "user" => column("user", "User", "Link", Some("User"), 200),
        "issue_type" => column("issue_type", "Issue Type", "Link", Some("Issue Type"), 200),
        _ => column("priority", "Issue Priority", "Link", Some("Issue Priority"), 200),
    }
}

/// Nama tahun buku yang memuat `day` beserta tanggal awalnya (`get_fiscal_year`).
fn fiscal_year(ctx: &mut Ctx<'_>, day: NaiveDate, company: &str) -> Result<(String, NaiveDate)> {
    if ctx.registry.has("Fiscal Year") {
        for year in ctx.store.find("Fiscal Year", &[])? {
            let (Some(start), Some(end)) = (
                date(text(&year, "year_start_date")),
                date(text(&year, "year_end_date")),
            ) else {
                continue;
            };
            if day < start || day > end || number(&year, "disabled").unwrap_or(0.0) != 0.0 {
                continue;
            }
            let name = text(&year, "name").to_string();
            if !company.is_empty() && ctx.registry.has("Fiscal Year Company") {
                let limited = ctx
                    .store
                    .find("Fiscal Year Company", &[("parent", Value::from(name.as_str()))])?;
                if !limited.is_empty() && !limited.iter().any(|r| text(r, "company") == company) {
                    continue;
                }
            }
            return Ok((name, start));
        }
    }
    Err(Error::validation(format!(
        "Date {day} is not in any active Fiscal Year"
    )))
}

struct Periods {
    ends: Vec<NaiveDate>,
    labels: Vec<String>,
}

fn periods(ctx: &mut Ctx<'_>, filters: &Row, from: NaiveDate, to: NaiveDate) -> Result<Periods> {
    let range = text(filters, "range");
    let company = text(filters, "company").to_string();
    let increment = match range {
        "Quarterly" => 3,
        "Half-Yearly" => 6,
        "Yearly" => 12,
        _ => 1,
    };
    let weekly = range == "Weekly";
    let mut start = match range {
        "Monthly" => from.with_day(1).unwrap_or(from),
        "Quarterly" => NaiveDate::from_ymd_opt(from.year(), from.month0() / 3 * 3 + 1, 1).unwrap_or(from),
        "Yearly" => fiscal_year(ctx, from, "")?.1,
        _ => from - Duration::days(i64::from(from.weekday().num_days_from_monday())),
    };
    let mut ends = Vec::new();
    loop {
        let next = if weekly {
            start.checked_add_signed(Duration::days(7))
        } else {
            start.checked_add_months(Months::new(increment))
        };
        let end = next.and_then(|n| n.pred_opt()).map_or(to, |e| e.min(to));
        ends.push(end);
        if end >= to {
            break;
        }
        start = end.succ_opt().unwrap_or(to);
    }
    let weeks_span_years = ends.iter().any(|e| {
        ends.first()
            .is_some_and(|f| f.iso_week().year() != e.iso_week().year())
    });
    let mut labels = Vec::new();
    for end in &ends {
        let label = if weekly {
            let week = end.iso_week();
            if weeks_span_years {
                format!("Week {} {}", week.week(), week.year())
            } else {
                format!("Week {}", week.week())
            }
        } else {
            let mut label = match range {
                "Monthly" => end.format("%b").to_string(),
                "Quarterly" => format!("Quarter {}", end.month0() / 3 + 1),
                _ => fiscal_year(ctx, *end, &company)?.0,
            };
            if from.year() != to.year() && range != "Yearly" {
                label = format!("{label} {}", end.year());
            }
            label
        };
        labels.push(label);
    }
    Ok(Periods { ends, labels })
}

/// Kelompok nilai menurut urutan kemunculan.
#[derive(Default)]
struct Grouped<T> {
    order: Vec<String>,
    items: HashMap<String, T>,
}

impl<T: Default> Grouped<T> {
    fn entry(&mut self, key: &str) -> &mut T {
        if !self.items.contains_key(key) {
            self.order.push(key.to_string());
        }
        self.items.entry(key.to_string()).or_default()
    }
}

/// Entitas satu Issue: penerima tugas, atau nilai kolom (`Not Specified` bila kosong).
fn entities(issue: &Row, field: &str, unassigned: Option<&str>) -> Vec<String> {
    if field == "_assign" {
        let list = assignees(issue);
        return match unassigned {
            Some(label) if list.is_empty() => vec![label.to_string()],
            _ => list,
        };
    }
    match text(issue, field) {
        "" => vec!["Not Specified".to_string()],
        value => vec![value.to_string()],
    }
}

/// Issue Analytics: jumlah Issue per periode menurut Customer, penerima tugas, tipe, atau prioritas.
pub fn issue_analytics(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let Some((from, to)) = period_filter(filters) else {
        return Err(Error::validation("From Date and To Date are mandatory"));
    };
    let (field, key) = based_on(filters)?;
    let periods = periods(ctx, filters, from, to)?;
    let mut counts: Grouped<HashMap<String, f64>> = Grouped::default();
    for issue in issues(ctx, common_filters(filters, from, to, false))? {
        let Some(opened) = date(text(&issue, "opening_date")) else {
            continue;
        };
        let at = periods.ends.partition_point(|end| *end < opened);
        let Some(label) = periods.labels.get(at) else {
            continue;
        };
        for entity in entities(&issue, field, Some("Not Assigned")) {
            *counts.entry(&entity).entry(label.clone()).or_insert(0.0) += 1.0;
        }
    }
    let mut columns = vec![entity_column(key)];
    if key == "user" {
        columns = vec![column("user", "User", "Dynamic Link", Some("user_doctype"), 200)];
    }
    for label in &periods.labels {
        columns.push(column(&scrub(label), label, "Int", None, 120));
    }
    columns.push(column("total", "Total", "Int", None, 120));
    let mut result = Vec::new();
    for entity in &counts.order {
        let data = counts.items.get(entity);
        let mut row = Row::new();
        row.insert(key.to_string(), Value::from(entity.as_str()));
        if key == "user" {
            let doctype = if entity == "Not Assigned" {
                Value::Null
            } else {
                Value::from("User")
            };
            row.insert("user_doctype".into(), doctype);
        }
        let mut total = 0.0;
        for label in &periods.labels {
            let amount = data.and_then(|d| d.get(label)).copied().unwrap_or(0.0);
            row.insert(scrub(label), Value::from(amount));
            total += amount;
        }
        row.insert("total".into(), Value::from(total));
        result.push(row);
    }
    let chart = json!({"data": {"labels": periods.labels, "datasets": []}, "type": "line"});
    Ok(ReportResult {
        columns,
        result,
        chart: Some(chart),
        ..ReportResult::default()
    })
}

const STATUSES: [&str; 5] = ["Open", "Replied", "On Hold", "Resolved", "Closed"];
const SLA_STATUSES: [(&str, &str); 4] = [
    ("SLA Failed", "failed"),
    ("SLA Fulfilled", "fulfilled"),
    ("First Response Due", "first_response_due"),
    ("Resolution Due", "resolution_due"),
];
/// (judul, kolom Issue).
const METRICS: [(&str, &str); 5] = [
    ("Avg First Response Time", "first_response_time"),
    ("Avg Response Time", "avg_response_time"),
    ("Avg Hold Time", "total_hold_time"),
    ("Avg Resolution Time", "resolution_time"),
    ("Avg User Resolution Time", "user_resolution_time"),
];

#[derive(Default)]
struct Summary {
    counts: HashMap<String, f64>,
    total: f64,
    /// (jumlah, banyaknya) per metrik.
    metrics: [(f64, f64); 5],
}

/// Issue Summary: jumlah per status dan status SLA serta rata-rata waktu per entitas.
pub fn issue_summary(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let Some((from, to)) = period_filter(filters) else {
        return Err(Error::validation("From Date and To Date are mandatory"));
    };
    let (field, key) = based_on(filters)?;
    let mut grouped: Grouped<Summary> = Grouped::default();
    for issue in issues(ctx, common_filters(filters, from, to, true))? {
        let status = text(&issue, "status").to_string();
        let agreement = if text(&issue, "service_level_agreement").is_empty() {
            None
        } else {
            Some(scrub(text(&issue, "agreement_status")))
        };
        for entity in entities(&issue, field, None) {
            let summary = grouped.entry(&entity);
            *summary.counts.entry(status.clone()).or_insert(0.0) += 1.0;
            if let Some(agreement) = &agreement {
                *summary.counts.entry(agreement.clone()).or_insert(0.0) += 1.0;
            }
            summary.total += 1.0;
            for (slot, (_, column)) in summary.metrics.iter_mut().zip(METRICS) {
                if let Some(value) = number(&issue, column) {
                    slot.0 += value;
                    slot.1 += 1.0;
                }
            }
        }
    }
    let mut columns = vec![entity_column(key)];
    for status in STATUSES {
        columns.push(column(&scrub(status), status, "Int", None, 80));
    }
    columns.push(column("total_issues", "Total Issues", "Int", None, 100));
    for (label, fieldname) in SLA_STATUSES {
        columns.push(column(fieldname, label, "Int", None, 100));
    }
    for (label, _) in METRICS {
        columns.push(column(&scrub(label), label, "Duration", None, 170));
    }
    let mut result = Vec::new();
    for entity in &grouped.order {
        let Some(summary) = grouped.items.get(entity) else {
            continue;
        };
        let count = |name: &str| Value::from(summary.counts.get(name).copied().unwrap_or(0.0));
        let mut row = Row::new();
        row.insert(key.to_string(), Value::from(entity.as_str()));
        for status in STATUSES {
            row.insert(scrub(status), count(status));
        }
        row.insert("total_issues".into(), Value::from(summary.total));
        for (_, fieldname) in SLA_STATUSES {
            row.insert(fieldname.into(), count(fieldname));
        }
        for ((label, _), (sum, n)) in METRICS.iter().zip(summary.metrics) {
            let average = if n > 0.0 { sum / n } else { 0.0 };
            row.insert(scrub(label), Value::from(average));
        }
        result.push(row);
    }
    let labels: Vec<&String> = grouped.order.iter().take(30).collect();
    let datasets: Vec<Value> = STATUSES
        .iter()
        .map(|status| {
            let field = scrub(status);
            let values: Vec<f64> = result
                .iter()
                .take(30)
                .map(|r| number(r, &field).unwrap_or(0.0))
                .collect();
            json!({"name": status, "values": values})
        })
        .collect();
    let chart = json!({"data": {"labels": labels, "datasets": datasets}, "type": "bar",
        "barOptions": {"stacked": true}});
    let summary: Vec<Value> = STATUSES
        .iter()
        .zip(["Red", "Grey", "Grey", "Green", "Green"])
        .map(|(status, indicator)| {
            let field = scrub(status);
            let total: f64 = result.iter().map(|r| number(r, &field).unwrap_or(0.0)).sum();
            json!({"value": total, "indicator": indicator, "label": status, "datatype": "Int"})
        })
        .collect();
    Ok(ReportResult {
        columns,
        result,
        chart: Some(chart),
        report_summary: Some(Value::from(summary)),
        ..ReportResult::default()
    })
}

const SLOTS: [&str; 8] = [
    "12AM - 3AM",
    "3AM - 6AM",
    "6AM - 9AM",
    "9AM - 12PM",
    "12PM - 3PM",
    "3PM - 6PM",
    "6PM - 9PM",
    "9PM - 12AM",
];

/// Support Hour Distribution: jumlah Issue per tanggal dan rentang tiga jam.
pub fn support_hour_distribution(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let Some((from, to)) = period_filter(filters) else {
        return Err(Error::validation("From Date and To Date are mandatory"));
    };
    let next = to + Duration::days(1);
    let mut query = vec![
        Filter::new("creation", ">=", format!("{from} 00:00:00")),
        Filter::new("creation", "<", format!("{next} 00:00:00")),
    ];
    if !text(filters, "company").is_empty() {
        query.push(Filter::eq("company", text(filters, "company")));
    }
    let mut counts: HashMap<(NaiveDate, usize), i64> = HashMap::new();
    for issue in issues(ctx, query)? {
        if let Some(created) = datetime(text(&issue, "creation")) {
            let slot = created.hour() as usize / 3;
            *counts.entry((created.date(), slot)).or_insert(0) += 1;
        }
    }
    let mut result = Vec::new();
    let mut totals = [0i64; 8];
    let mut day = from;
    while day <= to {
        let mut row = Row::new();
        row.insert("date".into(), Value::from(day.to_string()));
        for (slot, (label, total)) in SLOTS.iter().zip(totals.iter_mut()).enumerate() {
            let count = counts.get(&(day, slot)).copied().unwrap_or(0);
            row.insert((*label).into(), Value::from(count));
            *total += count;
        }
        result.push(row);
        let Some(following) = day.succ_opt() else {
            break;
        };
        day = following;
    }
    let mut columns = vec![column("date", "Date", "Date", None, 100)];
    for label in SLOTS {
        columns.push(column(label, label, "Data", None, 120));
    }
    let chart = json!({"data": {"labels": SLOTS, "datasets": [{"values": totals}]}, "type": "line"});
    Ok(ReportResult {
        columns,
        result,
        chart: Some(chart),
        ..ReportResult::default()
    })
}
