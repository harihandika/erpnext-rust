//! Scheduler (FRM-07-002, ADR-003) dengan job Quality yang terdaftar: jadwal `daily_maintenance` (offset site), log,
//! job gagal di-rollback, job `stopped`, dan job Python diteruskan lewat `Forwarder`. Store memori atau PostgreSQL.

mod common;

use common::{ctx, doc, freeze_at, row, setup};
use erp_quality::*;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::scheduler::{self, Forwarder, Frequency, JobRun, Outcome, SchedulerSettings};
use frappe_core::store::set_value;
use frappe_core::{Ctx, Error, Result, Row, document};

/// Offset job Maintenance untuk site ini 55 menit (`int(sha1(site), 16) % 60`).
const SITE: &str = "erp.example.com";

fn job_type(ctx: &mut Ctx<'_>, method: &str) -> Result<Row> {
    let mut rows = ctx
        .store
        .find("Scheduled Job Type", &[("method", Value::from(method))])?;
    assert_eq!(rows.len(), 1, "satu baris per method");
    Ok(rows.remove(0))
}

fn logs(ctx: &mut Ctx<'_>, job_type: &Row) -> Result<Vec<Row>> {
    ctx.store.find(
        "Scheduled Job Log",
        &[("scheduled_job_type", job_type["name"].clone())],
    )
}

fn text(row: &Row, key: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Satu tick tanpa penerus: baris milik Python dilewati.
fn run(ctx: &mut Ctx<'_>) -> Result<Vec<JobRun>> {
    scheduler::run_pending(ctx, &SchedulerSettings::new(SITE), None)
}

/// Penerus tes: mencatat nama baris per tick; `busy` meniru proses bench tick sebelumnya yang belum selesai.
#[derive(Debug, Default)]
struct Recorder {
    ticks: Vec<Vec<String>>,
    busy: bool,
}

impl Forwarder for Recorder {
    fn forward(&mut self, job_types: &[String]) -> Result<bool> {
        if !self.busy {
            self.ticks.push(job_types.to_vec());
        }
        Ok(!self.busy)
    }
}

fn python_job(ctx: &mut Ctx<'_>, name: &str, frequency: &str, stopped: i64) -> Result<()> {
    let job = json!({"name": name, "method": format!("erpnext.python.{name}"), "frequency": frequency,
        "creation": "2026-12-21 08:00:00", "stopped": stopped, "create_log": 1});
    ctx.store.insert("Scheduled Job Type", row(job))
}

#[test]
fn review_runs_daily_after_maintenance_offset() -> Result<()> {
    freeze_at("2026-12-21 08:00");
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let mut goal: QualityGoal = doc(json!({"goal": "Daily Goal", "frequency": "Daily",
        "objectives": [{"objective": "Check test cases", "target": "100", "uom": "Percent"}]}))?;
    document::insert(&mut ctx, &mut goal)?;
    scheduler::sync_jobs(&mut ctx)?;
    scheduler::sync_jobs(&mut ctx)?;
    let job = job_type(&mut ctx, REVIEW_JOB)?;
    assert_eq!(text(&job, "frequency"), "Daily Maintenance");
    assert_eq!(job["create_log"], json!(1));
    assert!(
        run(&mut ctx)?.is_empty(),
        "baris baru: tunggu jadwal berikutnya dari creation"
    );

    freeze_at("2026-12-22 00:54");
    assert!(run(&mut ctx)?.is_empty(), "belum lewat offset 55 menit");
    freeze_at("2026-12-22 00:55");
    let ok = JobRun {
        method: REVIEW_JOB.into(),
        outcome: Outcome::Complete,
    };
    assert_eq!(run(&mut ctx)?, [ok]);
    let reviews = ctx
        .store
        .find("Quality Review", &[("goal", Value::from("Daily Goal"))])?;
    assert_eq!(reviews.len(), 1);
    assert_eq!(text(&reviews[0], "date"), "2026-12-22");
    assert!(run(&mut ctx)?.is_empty(), "sekali sehari");

    let job = job_type(&mut ctx, REVIEW_JOB)?;
    assert!(text(&job, "last_execution").starts_with("2026-12-22 00:55"));
    let statuses: Vec<String> = logs(&mut ctx, &job)?.iter().map(|l| text(l, "status")).collect();
    assert_eq!(statuses, ["Complete"]);
    Ok(())
}

/// Membuat dokumen lalu gagal: semua tulisan job harus di-rollback.
fn failing(ctx: &mut Ctx<'_>) -> Result<()> {
    let mut g: QualityGoal = doc(json!({"goal": "Rolled Back", "frequency": "None"}))?;
    document::insert(ctx, &mut g)?;
    Err(Error::validation("job gagal"))
}

#[test]
fn failed_stopped_and_python_only_jobs() -> Result<()> {
    freeze_at("2026-12-21 08:00");
    let (mut reg, mut store) = setup()?;
    reg.scheduler_event(Frequency::Hourly, "test.failing", failing)
        .scheduler_event(Frequency::Cron("0/15 * * * *".into()), "test.stopped", failing);
    let mut ctx = ctx(&mut store, &reg);
    scheduler::sync_jobs(&mut ctx)?;
    let stopped = job_type(&mut ctx, "test.stopped")?;
    assert_eq!(stopped["create_log"], json!(0), "Cron tidak wajib log");
    set_value(
        ctx.store,
        "Scheduled Job Type",
        &text(&stopped, "name"),
        &[("stopped", Value::from(1))],
    )?;
    ctx.store.insert(
        "Scheduled Job Type",
        row(
            json!({"name": "py-job", "method": "erpnext.some.python.job", "frequency": "Daily",
            "creation": "2020-01-01 00:00:00", "stopped": 0, "create_log": 1}),
        ),
    )?;

    freeze_at("2026-12-21 09:00");
    let runs = run(&mut ctx)?;
    assert_eq!(runs.len(), 1, "stopped dan method Python dilewati");
    assert_eq!(runs[0].method, "test.failing");
    assert!(matches!(&runs[0].outcome, Outcome::Failed(e) if e.contains("job gagal")));
    assert!(
        ctx.store
            .find("Quality Goal", &[("name", Value::from("Rolled Back"))])?
            .is_empty()
    );

    let failed = job_type(&mut ctx, "test.failing")?;
    let log = logs(&mut ctx, &failed)?;
    assert_eq!(text(&log[0], "status"), "Failed");
    assert!(text(&log[0], "details").contains("job gagal"));
    assert!(text(&job_type(&mut ctx, "erpnext.some.python.job")?, "last_execution").is_empty());
    assert!(run(&mut ctx)?.is_empty(), "jadwal maju meski gagal");
    Ok(())
}

#[test]
fn python_jobs_are_forwarded_once_per_tick() -> Result<()> {
    freeze_at("2026-12-21 08:00");
    let (mut reg, mut store) = setup()?;
    reg.scheduler_event(Frequency::Hourly, "test.rust", |_| Ok(()));
    let mut ctx = ctx(&mut store, &reg);
    scheduler::sync_jobs(&mut ctx)?;
    python_job(&mut ctx, "py-hourly", "Hourly", 0)?;
    python_job(&mut ctx, "py-all", "All", 0)?;
    python_job(&mut ctx, "py-daily", "Daily", 0)?;
    python_job(&mut ctx, "py-stopped", "All", 1)?;
    let settings = SchedulerSettings::new(SITE);
    let mut bench = Recorder::default();

    freeze_at("2026-12-21 09:00");
    let runs = scheduler::run_pending(&mut ctx, &settings, Some(&mut bench))?;
    assert_eq!(
        bench.ticks,
        [["py-all", "py-hourly"]],
        "satu panggilan, tanpa stopped dan yang belum jatuh tempo"
    );
    let outcomes: Vec<(&str, &Outcome)> = runs.iter().map(|r| (r.method.as_str(), &r.outcome)).collect();
    assert_eq!(
        outcomes,
        [
            ("erpnext.python.py-all", &Outcome::Forwarded),
            ("erpnext.python.py-hourly", &Outcome::Forwarded),
            ("test.rust", &Outcome::Complete),
        ],
        "job Python diteruskan dulu, lalu job Rust"
    );
    assert!(
        text(&job_type(&mut ctx, "erpnext.python.py-all")?, "last_execution").is_empty(),
        "last_execution job Python ditulis Python sendiri"
    );

    bench.busy = true;
    let runs = scheduler::run_pending(&mut ctx, &settings, Some(&mut bench))?;
    assert!(
        runs.is_empty(),
        "bench masih sibuk dan job Rust sudah jalan jam ini"
    );
    assert_eq!(bench.ticks.len(), 1);
    Ok(())
}
