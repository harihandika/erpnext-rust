//! Script Report Projects (PRJ-07), port `erpnext/projects/report/*`: Daily Timesheet Summary, Delayed Tasks
//! Summary, Project Summary, Project wise Stock Tracking, dan Timesheet Billing Summary.
//!
//! DocType dari modul lain (Purchase Receipt Item, Stock Ledger Entry, ...) dibaca bila terdaftar.

use std::collections::{BTreeMap, HashMap};

use frappe_core::meta::chrono::{Duration, NaiveDate};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::num::cint;
use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::report::{Column, Report, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Registry, Result};

use crate::util::text;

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

const MANAGERS: &[&str] = &["Projects User", "Projects Manager"];

/// Mendaftarkan laporan Projects.
pub fn register(reg: &mut Registry) -> &mut Registry {
    for item in [
        report(
            "Daily Timesheet Summary",
            "Timesheet",
            &["Projects User", "HR User", "Manufacturing User", "Accounts User"],
            daily_timesheet_summary,
        ),
        report("Delayed Tasks Summary", "Task", MANAGERS, delayed_tasks_summary),
        report("Project Summary", "Project", MANAGERS, project_summary),
        report(
            "Project wise Stock Tracking",
            "Project",
            MANAGERS,
            project_stock_tracking,
        ),
        report(
            "Timesheet Billing Summary",
            "Timesheet",
            &[
                "Projects User",
                "Employee",
                "Accounts User",
                "Manufacturing User",
                "HR User",
                "Employee Self Service",
            ],
            timesheet_billing_summary,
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

fn number(row: &Row, key: &str) -> f64 {
    match row.get(key) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn value(row: &Row, key: &str) -> Value {
    row.get(key).cloned().unwrap_or(Value::Null)
}

fn date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.get(..10).unwrap_or(value), "%Y-%m-%d").ok()
}

fn validate_date_range(filters: &Row) -> Result<()> {
    match (date(text(filters, "from_date")), date(text(filters, "to_date"))) {
        (Some(from), Some(to)) if from > to => Err(Error::validation("From Date must be before To Date")),
        _ => Ok(()),
    }
}

/// Batas `from_time`: `[from 00:00, to + 1 hari 00:00)`.
fn time_range(filters: &Row, field: &str) -> Vec<Filter> {
    let mut out = Vec::new();
    if let Some(from) = date(text(filters, "from_date")) {
        out.push(Filter::new(field, ">=", format!("{from} 00:00:00")));
    }
    if let Some(to) = date(text(filters, "to_date")) {
        let next = to + Duration::days(1);
        out.push(Filter::new(field, "<", format!("{next} 00:00:00")));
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

/// `frappe.get_list` (dengan permission).
fn visible(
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

/// `frappe.get_all` (tanpa permission).
fn all(ctx: &mut Ctx<'_>, doctype: &str, filters: Vec<Filter>, order_by: Option<&str>) -> Result<Vec<Row>> {
    if !ctx.registry.has(doctype) {
        return Ok(Vec::new());
    }
    query::get_all(ctx, doctype, &list_query(filters, order_by))
}

fn within(field: &str, values: &[String]) -> Filter {
    Filter::new(field, "in", Value::from(values.to_vec()))
}

fn names(rows: &[Row]) -> Vec<String> {
    rows.iter().map(|r| text(r, "name").to_string()).collect()
}

fn details(ctx: &mut Ctx<'_>, timesheets: &[Row], extra: Vec<Filter>) -> Result<Vec<Row>> {
    if timesheets.is_empty() {
        return Ok(Vec::new());
    }
    let mut filters = extra;
    filters.push(Filter::eq("parenttype", "Timesheet"));
    filters.push(within("parent", &names(timesheets)));
    all(ctx, "Timesheet Detail", filters, Some("idx asc"))
}

/// Daily Timesheet Summary: baris log semua Timesheet submit dalam periode.
pub fn daily_timesheet_summary(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let columns = vec![
        column("timesheet", "Timesheet", "Link", Some("Timesheet"), 120),
        column("employee", "Employee", "Data", None, 150),
        column("employee_name", "Employee Name", "Data", None, 150),
        column("from_datetime", "From Datetime", "Data", None, 140),
        column("to_datetime", "To Datetime", "Data", None, 140),
        column("hours", "Hours", "Data", None, 70),
        column("activity_type", "Activity Type", "Data", None, 120),
        column("task", "Task", "Link", Some("Task"), 150),
        column("project", "Project", "Link", Some("Project"), 120),
        column("status", "Status", "Data", None, 70),
    ];
    let timesheets = visible(
        ctx,
        "Timesheet",
        vec![Filter::eq("docstatus", 1)],
        Some("name asc"),
    )?;
    let logs = details(ctx, &timesheets, time_range(filters, "from_time"))?;
    let mut result = Vec::new();
    for sheet in &timesheets {
        for log in logs.iter().filter(|l| text(l, "parent") == text(sheet, "name")) {
            let mut row = Row::new();
            row.insert("timesheet".into(), value(sheet, "name"));
            for key in ["employee", "employee_name", "status"] {
                row.insert(key.into(), value(sheet, key));
            }
            row.insert("from_datetime".into(), value(log, "from_time"));
            row.insert("to_datetime".into(), value(log, "to_time"));
            for key in ["hours", "activity_type", "task", "project"] {
                row.insert(key.into(), value(log, key));
            }
            result.push(row);
        }
    }
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}

/// Delayed Tasks Summary: task beserta keterlambatan (hari), terlambat paling lama dulu.
pub fn delayed_tasks_summary(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let mut query = vec![Filter::eq("is_template", 0)];
    if text(filters, "status").is_empty() {
        query.push(Filter::new("status", "!=", "Cancelled"));
    }
    for key in ["priority", "status", "project"] {
        if !text(filters, key).is_empty() {
            query.push(Filter::eq(key, text(filters, key)));
        }
    }
    if let Some(from) = date(text(filters, "from_date")) {
        query.push(Filter::new("exp_end_date", ">=", from.to_string()));
    }
    if let Some(to) = date(text(filters, "to_date")) {
        let next = to + Duration::days(1);
        query.push(Filter::new("exp_start_date", "<", next.to_string()));
    }
    let today = ctx.now().date();
    let mut result = Vec::new();
    for task in visible(ctx, "Task", query, Some("creation asc"))? {
        let delay = match date(text(&task, "exp_end_date")) {
            Some(end) => match date(text(&task, "completed_on")) {
                Some(done) => (done - end).num_days(),
                None if text(&task, "status") == "Completed" => 0,
                None => (today - end).num_days(),
            },
            None => 0,
        };
        let mut row = Row::new();
        for key in [
            "name",
            "subject",
            "project",
            "status",
            "priority",
            "progress",
            "exp_start_date",
            "exp_end_date",
            "completed_on",
        ] {
            row.insert(key.into(), value(&task, key));
        }
        row.insert("delay".into(), Value::from(delay));
        result.push((delay, row));
    }
    result.sort_by_key(|(delay, _)| std::cmp::Reverse(*delay));
    let late = result.iter().filter(|(delay, _)| *delay > 0).count();
    let on_track = result.len() - late;
    let mut labels = Vec::new();
    let mut values = Vec::new();
    let mut colors = Vec::new();
    if on_track > 0 {
        labels.push("On Track");
        values.push(on_track);
        colors.push("#84D5BA");
    }
    if late > 0 {
        labels.push("Delayed");
        values.push(late);
        colors.push("#CB4B5F");
    }
    let columns = vec![
        column("name", "Task", "Link", Some("Task"), 150),
        column("subject", "Subject", "Data", None, 200),
        column("project", "Project", "Link", Some("Project"), 150),
        column("status", "Status", "Data", None, 100),
        column("priority", "Priority", "Data", None, 80),
        column("progress", "Progress (%)", "Data", None, 120),
        column("exp_start_date", "Expected Start Date", "Date", None, 150),
        column("exp_end_date", "Expected End Date", "Date", None, 150),
        column("completed_on", "Actual End Date", "Date", None, 130),
        column("delay", "Delay (In Days)", "Data", None, 120),
    ];
    Ok(ReportResult {
        columns,
        result: result.into_iter().map(|(_, row)| row).collect(),
        chart: Some(
            json!({"data": {"labels": labels, "datasets": [{"name": "Delayed", "values": values}]},
            "type": "percentage", "colors": colors}),
        ),
        ..ReportResult::default()
    })
}

/// Project Summary: jumlah task (total, selesai, terlambat) per Project.
pub fn project_summary(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let given: Row = filters
        .iter()
        .filter(|(_, v)| !matches!(v, Value::Null) && v.as_str() != Some(""))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let query = query::filters_from_json("Project", &Value::Object(given))?;
    let projects = visible(ctx, "Project", query, Some("expected_end_date asc"))?;
    let mut counts: HashMap<(String, String), i64> = HashMap::new();
    if !projects.is_empty() {
        for task in all(ctx, "Task", vec![within("project", &names(&projects))], None)? {
            *counts
                .entry((
                    text(&task, "project").to_string(),
                    text(&task, "status").to_string(),
                ))
                .or_insert(0) += 1;
        }
    }
    let mut result = Vec::new();
    let (mut labels, mut totals, mut completed, mut overdue) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut completion_sum = 0.0;
    for project in &projects {
        let name = text(project, "name");
        let total: i64 = counts
            .iter()
            .filter(|((p, _), _)| p == name)
            .map(|(_, n)| n)
            .sum();
        let of = |status: &str| {
            counts
                .get(&(name.to_string(), status.to_string()))
                .copied()
                .unwrap_or(0)
        };
        let mut row = Row::new();
        for key in [
            "name",
            "project_name",
            "status",
            "percent_complete",
            "expected_start_date",
            "expected_end_date",
            "project_type",
        ] {
            row.insert(key.into(), value(project, key));
        }
        row.insert("total_tasks".into(), Value::from(total));
        row.insert("completed_tasks".into(), Value::from(of("Completed")));
        row.insert("overdue_tasks".into(), Value::from(of("Overdue")));
        labels.push(value(project, "project_name"));
        totals.push(total);
        completed.push(of("Completed"));
        overdue.push(of("Overdue"));
        completion_sum += number(project, "percent_complete");
        result.push(row);
    }
    labels.truncate(30);
    let chart = json!({"data": {"labels": labels, "datasets": [
        {"name": "Overdue", "values": overdue.iter().take(30).collect::<Vec<_>>()},
        {"name": "Completed", "values": completed.iter().take(30).collect::<Vec<_>>()},
        {"name": "Total Tasks", "values": totals.iter().take(30).collect::<Vec<_>>()}]},
        "type": "bar", "colors": ["#fc4f51", "#78d6ff", "#7575ff"], "barOptions": {"stacked": true}});
    let summary = (!result.is_empty()).then(|| {
        let average = completion_sum / result.len() as f64;
        let late: i64 = overdue.iter().sum();
        json!([
            {"value": average, "indicator": if average > 50.0 { "Green" } else { "Red" },
                "label": "Average Completion", "datatype": "Percent"},
            {"value": totals.iter().sum::<i64>(), "indicator": "Blue", "label": "Total Tasks",
                "datatype": "Int"},
            {"value": completed.iter().sum::<i64>(), "indicator": "Green", "label": "Completed Tasks",
                "datatype": "Int"},
            {"value": late, "indicator": if late == 0 { "Green" } else { "Red" },
                "label": "Overdue Tasks", "datatype": "Int"}
        ])
    });
    let columns = vec![
        column("name", "Project", "Link", Some("Project"), 200),
        column("project_name", "Project Name", "Data", None, 200),
        column("project_type", "Type", "Link", Some("Project Type"), 120),
        column("status", "Status", "Data", None, 120),
        column("total_tasks", "Total Tasks", "Data", None, 120),
        column("completed_tasks", "Tasks Completed", "Data", None, 120),
        column("overdue_tasks", "Tasks Overdue", "Data", None, 120),
        column("percent_complete", "Completion", "Data", None, 120),
        column("expected_start_date", "Start Date", "Date", None, 120),
        column("expected_end_date", "End Date", "Date", None, 120),
    ];
    Ok(ReportResult {
        columns,
        result,
        chart: Some(chart),
        report_summary: summary,
        ..ReportResult::default()
    })
}

fn add(map: &mut HashMap<String, f64>, project: &str, amount: f64) {
    if !project.is_empty() {
        *map.entry(project.to_string()).or_insert(0.0) += amount;
    }
}

/// Baris anak submit `child` yang punya `project`, dijumlahkan `base_net_amount`.
fn item_amounts(ctx: &mut Ctx<'_>, child: &str, map: &mut HashMap<String, f64>) -> Result<()> {
    let filters = vec![Filter::eq("docstatus", 1), Filter::new("project", "is", "set")];
    for row in all(ctx, child, filters, None)? {
        add(map, text(&row, "project"), number(&row, "base_net_amount"));
    }
    Ok(())
}

fn purchased_cost(ctx: &mut Ctx<'_>) -> Result<HashMap<String, f64>> {
    let mut out = HashMap::new();
    item_amounts(ctx, "Purchase Receipt Item", &mut out)?;
    let invoices = all(
        ctx,
        "Purchase Invoice",
        vec![Filter::eq("docstatus", 1), Filter::eq("update_stock", 1)],
        None,
    )?;
    if !invoices.is_empty() {
        let filters = vec![
            within("parent", &names(&invoices)),
            Filter::new("project", "is", "set"),
        ];
        for row in all(ctx, "Purchase Invoice Item", filters, None)? {
            add(&mut out, text(&row, "project"), number(&row, "base_net_amount"));
        }
    }
    Ok(out)
}

fn issued_cost(ctx: &mut Ctx<'_>) -> Result<HashMap<String, f64>> {
    let mut out = HashMap::new();
    let entries = all(ctx, "Stock Entry", vec![Filter::eq("docstatus", 1)], None)?;
    if entries.is_empty() {
        return Ok(out);
    }
    let header: HashMap<String, String> = entries
        .iter()
        .map(|e| (text(e, "name").to_string(), text(e, "project").to_string()))
        .collect();
    for row in all(
        ctx,
        "Stock Entry Detail",
        vec![within("parent", &names(&entries))],
        None,
    )? {
        if !text(&row, "t_warehouse").is_empty() {
            continue;
        }
        let project = match text(&row, "project") {
            "" => header.get(text(&row, "parent")).map_or("", String::as_str),
            own => own,
        };
        add(&mut out, project, number(&row, "amount"));
    }
    Ok(out)
}

fn delivered_cost(ctx: &mut Ctx<'_>) -> Result<HashMap<String, f64>> {
    let filters = vec![
        within(
            "voucher_type",
            &["Delivery Note".to_string(), "Sales Invoice".to_string()],
        ),
        Filter::eq("is_cancelled", 0),
    ];
    let ledger = all(ctx, "Stock Ledger Entry", filters, None)?;
    let mut lines: HashMap<(String, String), String> = HashMap::new();
    for (voucher, child) in [
        ("Delivery Note", "Delivery Note Item"),
        ("Sales Invoice", "Sales Invoice Item"),
    ] {
        let ids: Vec<String> = ledger
            .iter()
            .filter(|e| text(e, "voucher_type") == voucher)
            .map(|e| text(e, "voucher_detail_no").to_string())
            .filter(|n| !n.is_empty())
            .collect();
        if ids.is_empty() {
            continue;
        }
        for row in all(ctx, child, vec![within("name", &ids)], None)? {
            lines.insert(
                (voucher.to_string(), text(&row, "name").to_string()),
                text(&row, "project").to_string(),
            );
        }
    }
    let mut out = HashMap::new();
    for entry in &ledger {
        let key = (
            text(entry, "voucher_type").to_string(),
            text(entry, "voucher_detail_no").to_string(),
        );
        let project = match lines.get(&key).map(String::as_str) {
            Some(p) if !p.is_empty() => p,
            _ => text(entry, "project"),
        };
        add(&mut out, project, -number(entry, "stock_value_difference"));
    }
    Ok(out)
}

/// Project wise Stock Tracking: biaya barang dibeli, dikeluarkan, dan dikirim per Project.
pub fn project_stock_tracking(ctx: &mut Ctx<'_>, _filters: &Row) -> Result<ReportResult> {
    let columns = vec![
        column("project_id", "Project Id", "Link", Some("Project"), 140),
        column(
            "cost_of_purchased_items",
            "Cost of Purchased Items",
            "Currency",
            None,
            160,
        ),
        column(
            "cost_of_issued_items",
            "Cost of Issued Items",
            "Currency",
            None,
            160,
        ),
        column(
            "cost_of_delivered_items",
            "Cost of Delivered Items",
            "Currency",
            None,
            160,
        ),
        column("project_name", "Project Name", "Data", None, 120),
        column("project_status", "Project Status", "Data", None, 120),
        column("company", "Company", "Link", Some("Company"), 100),
        column("customer", "Customer", "Link", Some("Customer"), 140),
        column("project_value", "Project Value", "Currency", None, 120),
        column("project_start_date", "Project Start Date", "Date", None, 120),
        column("completion_date", "Completion Date", "Date", None, 120),
    ];
    let projects = all(ctx, "Project", Vec::new(), None)?;
    let purchased = purchased_cost(ctx)?;
    let issued = issued_cost(ctx)?;
    let delivered = delivered_cost(ctx)?;
    let mut result = Vec::new();
    for project in &projects {
        let name = text(project, "name");
        let amount = |map: &HashMap<String, f64>| Value::from(map.get(name).copied().unwrap_or(0.0));
        let mut row = Row::new();
        row.insert("project_id".into(), Value::from(name));
        row.insert("cost_of_purchased_items".into(), amount(&purchased));
        row.insert("cost_of_issued_items".into(), amount(&issued));
        row.insert("cost_of_delivered_items".into(), amount(&delivered));
        for (field, source) in [
            ("project_name", "project_name"),
            ("project_status", "status"),
            ("company", "company"),
            ("customer", "customer"),
            ("project_value", "estimated_costing"),
            ("project_start_date", "expected_start_date"),
            ("completion_date", "expected_end_date"),
        ] {
            row.insert(field.into(), value(project, source));
        }
        result.push(row);
    }
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}

const TOTAL_FIELDS: [&str; 3] = ["hours", "billing_hours", "billing_amount"];

fn group_rows(data: Vec<Row>, field: &str) -> Vec<Row> {
    // Kunci `(tanpa nilai, nilai)` mengurutkan nilai kosong di akhir.
    let mut groups: BTreeMap<(bool, String), Vec<Row>> = BTreeMap::new();
    for row in data {
        let raw = text(&row, field);
        let key = if field == "date" {
            date(raw).map(|d| d.to_string()).unwrap_or_default()
        } else {
            raw.to_string()
        };
        groups.entry((key.is_empty(), key)).or_default().push(row);
    }
    let mut out = Vec::new();
    for ((empty, key), rows) in groups {
        let mut header = Row::new();
        header.insert(
            field.to_string(),
            if empty { Value::Null } else { Value::from(key) },
        );
        for total in TOTAL_FIELDS {
            let sum: f64 = rows.iter().map(|r| number(r, total)).sum();
            header.insert(total.into(), Value::from(sum));
        }
        header.insert("indent".into(), Value::from(0));
        header.insert("is_group".into(), Value::from(1));
        if field == "employee" {
            if let Some(first) = rows.first() {
                header.insert("employee_name".into(), value(first, "employee_name"));
            }
        }
        out.push(header);
        for mut row in rows {
            row.insert(field.to_string(), Value::Null);
            row.insert("indent".into(), Value::from(1));
            row.insert("is_group".into(), Value::from(0));
            out.push(row);
        }
    }
    out
}

/// Timesheet Billing Summary: jam kerja, jam tagih, dan nilai tagihan per baris Timesheet, bisa dikelompokkan.
pub fn timesheet_billing_summary(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let group = text(filters, "group_by").to_string();
    let mut query = Vec::new();
    if !text(filters, "employee").is_empty() {
        query.push(Filter::eq("employee", text(filters, "employee")));
    }
    if cint(&value(filters, "include_draft_timesheets"), 0) != 0 {
        query.push(Filter::new("docstatus", "in", Value::from(vec![0, 1])));
    } else {
        query.push(Filter::eq("docstatus", 1));
    }
    let timesheets = visible(ctx, "Timesheet", query, None)?;
    let mut extra = time_range(filters, "from_time");
    if !text(filters, "project").is_empty() {
        extra.push(Filter::eq("project", text(filters, "project")));
    }
    let mut logs = details(ctx, &timesheets, extra)?;
    logs.sort_by(|a, b| text(a, "from_time").cmp(text(b, "from_time")));
    let by_name: HashMap<&str, &Row> = timesheets.iter().map(|t| (text(t, "name"), t)).collect();
    let mut data = Vec::new();
    for log in &logs {
        let Some(sheet) = by_name.get(text(log, "parent")) else {
            continue;
        };
        let mut row = Row::new();
        row.insert("timesheet".into(), value(sheet, "name"));
        row.insert("employee".into(), value(sheet, "employee"));
        row.insert("employee_name".into(), value(sheet, "employee_name"));
        row.insert("date".into(), value(log, "from_time"));
        row.insert("project".into(), value(log, "project"));
        row.insert("hours".into(), Value::from(number(log, "hours")));
        row.insert("billing_hours".into(), Value::from(number(log, "billing_hours")));
        row.insert(
            "billing_amount".into(),
            Value::from(number(log, "base_billing_amount")),
        );
        data.push(row);
    }
    let summary = (!data.is_empty()).then(|| {
        let total = |field: &str| data.iter().map(|r| number(r, field)).sum::<f64>();
        json!([
            {"value": total("hours"), "indicator": "Blue", "label": "Total Working Hours",
                "datatype": "Float"},
            {"value": total("billing_hours"), "indicator": "Blue", "label": "Total Billing Hours",
                "datatype": "Float"},
            {"value": total("billing_amount"), "indicator": "Green", "label": "Total Billing Amount",
                "datatype": "Currency"}
        ])
    });
    let mut kinds = vec!["date", "project", "employee"];
    if let Some(at) = kinds.iter().position(|k| *k == group) {
        let first = kinds.remove(at);
        kinds.insert(0, first);
    }
    let mut columns: Vec<Column> = kinds
        .into_iter()
        .map(|kind| match kind {
            "date" => column("date", "Date", "Date", None, 150),
            "project" => column("project", "Project", "Link", Some("Project"), 200),
            _ => column("employee", "Employee ID", "Link", Some("Employee"), 200),
        })
        .collect();
    columns.extend([
        column("employee_name", "Employee Name", "Data", None, 150),
        column("timesheet", "Timesheet", "Link", Some("Timesheet"), 150),
        column("hours", "Working Hours", "Float", None, 150),
        column("billing_hours", "Billing Hours", "Float", None, 150),
        column("billing_amount", "Billing Amount", "Currency", None, 150),
    ]);
    let grouped = matches!(group.as_str(), "date" | "project" | "employee");
    Ok(ReportResult {
        columns,
        result: if grouped { group_rows(data, &group) } else { data },
        report_summary: summary,
        skip_total_row: true,
        ..ReportResult::default()
    })
}
