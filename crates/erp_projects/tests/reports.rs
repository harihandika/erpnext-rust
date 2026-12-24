//! Laporan Projects (PRJ-07) di atas baris yang disisipkan langsung ke store. Berjalan di memori dan PostgreSQL.

use frappe_core::meta::chrono::{NaiveDate, NaiveDateTime};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::report::{self, ReportResult};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store};

fn clock() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 3, 31)
        .and_then(|d| d.and_hms_opt(9, 0, 0))
        .unwrap_or_default()
}

// PostgreSQL di CI kehabisan lock bila banyak skema tes dibuat sekaligus; sementara sampai `frappe_core`
// membuat skema secara bertahap, tes di file ini berjalan satu per satu.
static DB: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock_db() -> std::sync::MutexGuard<'static, ()> {
    DB.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_stock::register(&mut reg)?;
    erp_accounts::register(&mut reg)?;
    erp_selling::register(&mut reg)?;
    erp_buying::register(&mut reg)?;
    reg.load_json(erp_party::DOCTYPE_JSON)?;
    erp_projects::register(&mut reg)?;
    Ok(reg)
}

fn put(ctx: &mut Ctx<'_>, doctype: &str, name: &str, value: Value) -> Result<()> {
    let mut row = value.as_object().cloned().unwrap_or_default();
    row.insert("name".into(), name.into());
    for (key, default) in [
        ("creation", json!("2026-01-01 00:00:00")),
        ("modified", json!("2026-01-01 00:00:00")),
        ("owner", json!("Administrator")),
        ("modified_by", json!("Administrator")),
        ("docstatus", json!(0)),
        ("idx", json!(0)),
    ] {
        row.entry(key).or_insert(default);
    }
    ctx.store.insert(doctype, row)
}

fn run(ctx: &mut Ctx<'_>, name: &str, filters: Value) -> Result<ReportResult> {
    let filters = filters.as_object().cloned().unwrap_or_default();
    report::run(ctx, name, &filters)
}

fn with_store(test: fn(&mut Ctx<'_>) -> Result<()>) -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    test(&mut ctx)
}

fn get(row: Option<&Row>, key: &str) -> Value {
    row.and_then(|r| r.get(key)).cloned().unwrap_or(Value::Null)
}

fn num(row: Option<&Row>, key: &str) -> f64 {
    let value = get(row, key);
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(-1.0)
}

fn column_values(out: &ReportResult, key: &str) -> Vec<String> {
    out.result
        .iter()
        .map(|r| get(Some(r), key).as_str().unwrap_or("").to_string())
        .collect()
}

fn timesheets(ctx: &mut Ctx<'_>) -> Result<()> {
    for (name, docstatus, employee) in [("TS1", 1, "EMP1"), ("TS2", 1, "EMP2"), ("TS3", 0, "EMP1")] {
        put(
            ctx,
            "Timesheet",
            name,
            json!({"docstatus": docstatus, "employee": employee, "employee_name": employee,
                "status": "Submitted"}),
        )?;
    }
    for (name, parent, project, from, hours, billed) in [
        ("D1", "TS1", "P1", "2026-02-02 09:00:00", 2.0, 100.0),
        ("D2", "TS2", "P2", "2026-02-01 09:00:00", 3.0, 0.0),
        ("D3", "TS1", "P1", "2026-03-10 09:00:00", 1.0, 50.0),
        ("D4", "TS3", "P1", "2026-02-03 09:00:00", 4.0, 0.0),
    ] {
        put(
            ctx,
            "Timesheet Detail",
            name,
            json!({"parent": parent, "parenttype": "Timesheet", "parentfield": "time_logs",
                "project": project, "from_time": from, "to_time": from, "hours": hours,
                "billing_hours": hours, "base_billing_amount": billed}),
        )?;
    }
    let out = run(
        ctx,
        "Daily Timesheet Summary",
        json!({"from_date": "2026-02-01", "to_date": "2026-02-28"}),
    )?;
    assert_eq!(column_values(&out, "timesheet"), ["TS1", "TS2"]);

    let out = run(ctx, "Timesheet Billing Summary", json!({"employee": "EMP1"}))?;
    assert_eq!(column_values(&out, "timesheet"), ["TS1", "TS1"]);
    assert!(!out.add_total_row);
    let out = run(
        ctx,
        "Timesheet Billing Summary",
        json!({"group_by": "project", "include_draft_timesheets": 1}),
    )?;
    assert_eq!(out.columns.first().map(|c| c.fieldname.as_str()), Some("project"));
    // Kelompok P1 (tiga baris) lalu P2 (satu baris).
    assert_eq!(out.result.len(), 6);
    assert_eq!(get(out.result.first(), "project"), json!("P1"));
    assert_eq!(num(out.result.first(), "hours"), 7.0);
    assert_eq!(num(out.result.first(), "billing_amount"), 150.0);
    assert_eq!(get(out.result.get(4), "project"), json!("P2"));
    Ok(())
}

fn tasks_and_projects(ctx: &mut Ctx<'_>) -> Result<()> {
    for (name, project, status, end, done, template) in [
        ("T1", "P1", "Open", "2026-03-01", Value::Null, 0),
        ("T2", "P1", "Completed", "2026-03-01", json!("2026-03-05"), 0),
        ("T3", "P1", "Completed", "2026-03-01", Value::Null, 0),
        ("T4", "P2", "Cancelled", "2026-03-01", Value::Null, 0),
        ("T5", "P2", "Overdue", "2026-04-10", Value::Null, 0),
        ("T6", "P2", "Open", "2026-03-01", Value::Null, 1),
    ] {
        put(
            ctx,
            "Task",
            name,
            json!({"project": project, "subject": name, "status": status, "exp_start_date": "2026-02-01",
                "exp_end_date": end, "completed_on": done, "is_template": template,
                "creation": "2026-01-01 00:00:00"}),
        )?;
    }
    let out = run(ctx, "Delayed Tasks Summary", json!({}))?;
    assert_eq!(column_values(&out, "name"), ["T1", "T2", "T3", "T5"]);
    assert_eq!(num(out.result.first(), "delay"), 30.0);
    assert_eq!(num(out.result.get(1), "delay"), 4.0);
    assert_eq!(num(out.result.get(3), "delay"), -10.0);
    let chart = out.chart.unwrap_or(Value::Null);
    assert_eq!(chart["data"]["datasets"][0]["values"], json!([2, 2]));

    for (name, end, percent) in [("P1", "2026-05-01", 60.0), ("P2", "2026-04-01", 20.0)] {
        put(
            ctx,
            "Project",
            name,
            json!({"project_name": name, "status": "Open", "expected_end_date": end,
                "percent_complete": percent}),
        )?;
    }
    let out = run(ctx, "Project Summary", json!({"status": "Open", "company": ""}))?;
    assert_eq!(column_values(&out, "name"), ["P2", "P1"]);
    assert_eq!(num(out.result.get(1), "total_tasks"), 3.0);
    assert_eq!(num(out.result.get(1), "completed_tasks"), 2.0);
    assert_eq!(num(out.result.first(), "overdue_tasks"), 1.0);
    let summary = out.report_summary.unwrap_or(Value::Null);
    assert_eq!(summary[0]["value"], json!(40.0));
    assert_eq!(summary[0]["indicator"], json!("Red"));
    Ok(())
}

fn stock_tracking(ctx: &mut Ctx<'_>) -> Result<()> {
    put(
        ctx,
        "Project",
        "P1",
        json!({"project_name": "Gedung", "status": "Open", "estimated_costing": 1000.0}),
    )?;
    let child = |parent: &str, parenttype: &str, mut extra: Value| {
        extra["parent"] = json!(parent);
        extra["parenttype"] = json!(parenttype);
        extra["parentfield"] = json!("items");
        extra
    };
    put(
        ctx,
        "Purchase Receipt Item",
        "PRI",
        child(
            "PR1",
            "Purchase Receipt",
            json!({"project": "P1", "docstatus": 1, "base_net_amount": 100.0}),
        ),
    )?;
    put(
        ctx,
        "Purchase Invoice",
        "PI1",
        json!({"docstatus": 1, "update_stock": 1}),
    )?;
    put(
        ctx,
        "Purchase Invoice Item",
        "PII",
        child(
            "PI1",
            "Purchase Invoice",
            json!({"project": "P1", "docstatus": 1, "base_net_amount": 50.0}),
        ),
    )?;
    put(
        ctx,
        "Stock Entry",
        "SE1",
        json!({"docstatus": 1, "project": "P1"}),
    )?;
    for (name, amount, target) in [("SED1", 30.0, ""), ("SED2", 99.0, "Gudang")] {
        put(
            ctx,
            "Stock Entry Detail",
            name,
            child(
                "SE1",
                "Stock Entry",
                json!({"amount": amount, "t_warehouse": target}),
            ),
        )?;
    }
    put(
        ctx,
        "Delivery Note Item",
        "DNI",
        child("DN1", "Delivery Note", json!({"project": "P1"})),
    )?;
    put(
        ctx,
        "Stock Ledger Entry",
        "SLE1",
        json!({"voucher_type": "Delivery Note", "voucher_detail_no": "DNI", "is_cancelled": 0,
            "stock_value_difference": -70.0}),
    )?;
    let out = run(ctx, "Project wise Stock Tracking", json!({}))?;
    let row = out.result.first();
    assert_eq!(get(row, "project_id"), json!("P1"));
    assert_eq!(num(row, "cost_of_purchased_items"), 150.0);
    assert_eq!(num(row, "cost_of_issued_items"), 30.0);
    assert_eq!(num(row, "cost_of_delivered_items"), 70.0);
    assert_eq!(num(row, "project_value"), 1000.0);
    Ok(())
}

#[test]
fn timesheet_reports() -> Result<()> {
    with_store(timesheets)
}

#[test]
fn delayed_tasks_and_project_summary() -> Result<()> {
    with_store(tasks_and_projects)
}

#[test]
fn project_wise_stock_tracking() -> Result<()> {
    with_store(stock_tracking)
}
