//! Laporan Support (SUP-07) di atas baris yang disisipkan langsung ke store. Berjalan di memori dan PostgreSQL.

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::report::{self, ReportResult};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store};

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
    erp_support::register(&mut reg)?;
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

fn find<'r>(out: &'r ReportResult, key: &str, value: &str) -> Option<&'r Row> {
    out.result
        .iter()
        .find(|r| r.get(key).and_then(Value::as_str) == Some(value))
}

fn num(row: Option<&Row>, key: &str) -> f64 {
    row.and_then(|r| r.get(key))
        .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
        .unwrap_or(-1.0)
}

fn fields(out: &ReportResult) -> Vec<&str> {
    out.columns.iter().map(|c| c.fieldname.as_str()).collect()
}

fn issues(ctx: &mut Ctx<'_>) -> Result<()> {
    put(
        ctx,
        "Fiscal Year",
        "2026",
        json!({"year": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31"}),
    )?;
    put(
        ctx,
        "Issue",
        "I1",
        json!({"creation": "2026-01-05 10:00:00", "first_responded_on": "2026-01-05 10:10:00",
            "opening_date": "2026-01-05", "status": "Open", "issue_type": "Bug",
            "service_level_agreement": "SLA", "agreement_status": "Fulfilled",
            "first_response_time": 600.0, "_assign": "[\"a@example.com\"]"}),
    )?;
    put(
        ctx,
        "Issue",
        "I2",
        json!({"creation": "2026-01-05 13:00:00", "first_responded_on": "2026-01-05 13:30:00",
            "opening_date": "2026-01-05", "status": "Closed", "first_response_time": 1800.0}),
    )?;
    put(
        ctx,
        "Issue",
        "I3",
        json!({"creation": "2026-02-10 01:00:00", "opening_date": "2026-02-10", "status": "Replied",
            "issue_type": "Bug"}),
    )
}

#[test]
fn response_time_and_hour_distribution() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    issues(&mut ctx)?;
    let period = json!({"from_date": "2026-01-01", "to_date": "2026-02-28"});
    let out = run(&mut ctx, "First Response Time for Issues", period)?;
    assert_eq!(out.result.len(), 1);
    assert_eq!(num(out.result.first(), "first_response_time"), 1200.0);

    let out = run(
        &mut ctx,
        "Support Hour Distribution",
        json!({"from_date": "2026-01-05", "to_date": "2026-01-06"}),
    )?;
    assert_eq!(out.result.len(), 2);
    assert_eq!(num(out.result.first(), "9AM - 12PM"), 1.0);
    assert_eq!(num(out.result.first(), "12PM - 3PM"), 1.0);
    assert_eq!(num(out.result.get(1), "9AM - 12PM"), 0.0);
    Ok(())
}

#[test]
fn analytics_and_summary() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    issues(&mut ctx)?;
    let mut filters = json!({"based_on": "Issue Type", "range": "Monthly", "from_date": "2026-01-01",
        "to_date": "2026-02-28"});
    let out = run(&mut ctx, "Issue Analytics", filters.clone())?;
    assert_eq!(fields(&out), ["issue_type", "jan", "feb", "total"]);
    // Dua entitas dan satu baris total.
    assert_eq!(out.result.len(), 3);
    let bug = find(&out, "issue_type", "Bug");
    assert_eq!(num(bug, "jan"), 1.0);
    assert_eq!(num(bug, "feb"), 1.0);
    assert_eq!(num(find(&out, "issue_type", "Not Specified"), "total"), 1.0);
    assert_eq!(num(find(&out, "issue_type", "Total"), "total"), 3.0);

    filters["range"] = json!("Yearly");
    let out = run(&mut ctx, "Issue Analytics", filters.clone())?;
    assert_eq!(fields(&out), ["issue_type", "2026", "total"]);

    filters["based_on"] = json!("Assigned To");
    filters["range"] = json!("Weekly");
    filters["from_date"] = json!("2026-01-05");
    filters["to_date"] = json!("2026-01-18");
    let out = run(&mut ctx, "Issue Analytics", filters)?;
    assert_eq!(fields(&out), ["user", "week_2", "week_3", "total"]);
    assert_eq!(num(find(&out, "user", "a@example.com"), "week_2"), 1.0);
    assert_eq!(num(find(&out, "user", "Not Assigned"), "week_2"), 1.0);

    let out = run(
        &mut ctx,
        "Issue Summary",
        json!({"based_on": "Issue Type", "from_date": "2026-01-01", "to_date": "2026-02-28"}),
    )?;
    let bug = find(&out, "issue_type", "Bug");
    assert_eq!(num(bug, "open"), 1.0);
    assert_eq!(num(bug, "replied"), 1.0);
    assert_eq!(num(bug, "total_issues"), 2.0);
    assert_eq!(num(bug, "fulfilled"), 1.0);
    assert_eq!(num(bug, "avg_first_response_time"), 600.0);
    assert_eq!(
        num(
            find(&out, "issue_type", "Not Specified"),
            "avg_first_response_time"
        ),
        1800.0
    );
    let summary = out.report_summary.unwrap_or(Value::Null);
    assert_eq!(summary[0]["value"], json!(1.0));
    assert!(run(&mut ctx, "Issue Summary", json!({"based_on": "Issue Type"})).is_err());
    Ok(())
}
