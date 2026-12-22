//! Cek scheduler aktif, site dorman, dan app nonaktif. Port dari `frappe/tests/test_scheduler.py`
//! (`test_is_dormant`, `test_once_a_day_for_dormant`) ditambah perilaku `is_scheduler_inactive` dan
//! `get_disabled_apps`.

use std::cell::Cell;

use frappe_core::meta::chrono::{Duration, NaiveDateTime};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::scheduler::{self, Forwarder, Frequency, JobRun, Outcome, SchedulerSettings};
use frappe_core::store::set_value;
use frappe_core::{Ctx, Registry, Result, Row, Store, defaults, single, test_store, users};

const LOCAL_SITE: &str = "erp.example.com";
const CLOUD_SITE: &str = "acme.frappe.cloud";
const LAST_ACTIVE: &str = "2026-12-01 10:00:00";

thread_local! {
    static NOW: Cell<NaiveDateTime> = Cell::new(at(LAST_ACTIVE));
}

fn at(s: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap_or_default()
}

fn clock() -> NaiveDateTime {
    NOW.with(Cell::get)
}

fn freeze(t: NaiveDateTime) {
    NOW.with(|n| n.set(t));
}

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(frappe_core::CORE_DOCTYPE_JSON)?;
    Ok(reg)
}

fn ctx<'a>(store: &'a mut dyn Store, reg: &'a Registry) -> Ctx<'a> {
    let mut ctx = Ctx::new(store, reg, "Administrator");
    ctx.clock = clock;
    ctx
}

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn settings(site: &str, conf: Value) -> SchedulerSettings {
    let mut settings = SchedulerSettings::new(site);
    settings.conf.values = row(conf);
    settings
}

fn active_user(ctx: &mut Ctx<'_>, email: &str, last_active: Option<&str>) -> Result<()> {
    users::add_user(ctx, email, "Tester", &[])?;
    if let Some(t) = last_active {
        set_value(ctx.store, "User", email, &[("last_active", Value::from(t))])?;
    }
    Ok(())
}

#[test]
fn scheduler_inactive_from_site_config_and_system_settings() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = ctx(&mut *store, &reg);
    let local = settings(LOCAL_SITE, json!({}));
    assert!(
        scheduler::is_scheduler_inactive(&mut ctx, &local)?,
        "System Settings belum disimpan: enable_scheduler default 0"
    );

    scheduler::set_scheduler_enabled(&mut ctx, true)?;
    assert_eq!(
        single::get_value(&mut ctx, "System Settings", "enable_scheduler")?,
        json!(1)
    );
    assert!(!scheduler::is_scheduler_inactive(&mut ctx, &local)?);
    for (conf, inactive) in [
        (json!({"maintenance_mode": 1}), true),
        (json!({"maintenance_mode": 0}), false),
        (json!({"pause_scheduler": true}), true),
        (json!({"pause_scheduler": "0"}), true),
        (json!({"pause_scheduler": ""}), false),
        (json!({"disable_scheduler": 1}), true),
    ] {
        let s = settings(LOCAL_SITE, conf.clone());
        assert_eq!(
            scheduler::is_scheduler_inactive(&mut ctx, &s)?,
            inactive,
            "{conf}"
        );
    }
    assert!(scheduler::is_scheduler_disabled(
        &mut ctx,
        &settings(LOCAL_SITE, json!({"disable_scheduler": 1}))
    )?);

    scheduler::set_scheduler_enabled(&mut ctx, false)?;
    assert!(scheduler::is_scheduler_disabled(&mut ctx, &local)?);
    Ok(())
}

#[test]
fn is_dormant_like_frappe() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = ctx(&mut *store, &reg);
    let cloud = settings(CLOUD_SITE, json!({"developer_mode": 0}));
    let last = at(LAST_ACTIVE);
    assert!(
        scheduler::is_dormant(&mut ctx, &cloud)?,
        "tidak ada user dengan last_active"
    );

    active_user(&mut ctx, "old@example.com", Some("2026-11-01 09:00:00"))?;
    active_user(&mut ctx, "new@example.com", Some(LAST_ACTIVE))?;
    active_user(&mut ctx, "never@example.com", None)?;
    freeze(at("2100-01-01 00:00:00"));
    assert!(scheduler::is_dormant(&mut ctx, &cloud)?);
    freeze(last + Duration::days(5));
    assert!(scheduler::is_dormant(&mut ctx, &cloud)?, "dormant_days default 4");
    freeze(last);
    assert!(!scheduler::is_dormant(&mut ctx, &cloud)?);

    freeze(last + Duration::days(5));
    for s in [
        settings(LOCAL_SITE, json!({})),
        settings(CLOUD_SITE, json!({"developer_mode": 1})),
    ] {
        assert!(!scheduler::is_dormant(&mut ctx, &s)?, "{}", s.site);
    }
    single::set_value(&mut ctx, "System Settings", &[("dormant_days", json!(6))])?;
    assert!(!scheduler::is_dormant(&mut ctx, &cloud)?);
    single::set_value(&mut ctx, "System Settings", &[("dormant_days", json!(0))])?;
    freeze(at("2100-01-01 00:00:00"));
    assert!(
        !scheduler::is_dormant(&mut ctx, &cloud)?,
        "0 mematikan cek dorman"
    );
    Ok(())
}

#[test]
fn once_a_day_for_dormant() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = ctx(&mut *store, &reg);
    let cloud = settings(CLOUD_SITE, json!({"developer_mode": 0}));
    let last = at(LAST_ACTIVE);
    active_user(&mut ctx, "new@example.com", Some(LAST_ACTIVE))?;

    freeze(at("2100-01-01 00:00:00"));
    assert!(scheduler::schedule_jobs_based_on_activity(&mut ctx, &cloud)?);
    freeze(last + Duration::days(5));
    assert!(scheduler::schedule_jobs_based_on_activity(&mut ctx, &cloud)?);

    let created = (last + Duration::days(5))
        .format("%Y-%m-%d %H:%M:%S%.6f")
        .to_string();
    let log = json!({"name": "log-1", "scheduled_job_type": "test.daily", "status": "Complete",
        "creation": created, "modified": created, "owner": "Administrator", "modified_by": "Administrator",
        "docstatus": 0});
    ctx.store.insert("Scheduled Job Log", row(log))?;
    assert!(
        !scheduler::schedule_jobs_based_on_activity(&mut ctx, &cloud)?,
        "site dorman dengan job baru: jangan jalan"
    );
    freeze(last + Duration::days(6));
    assert!(
        scheduler::schedule_jobs_based_on_activity(&mut ctx, &cloud)?,
        "satu hari lagi sudah lewat"
    );
    freeze(last + Duration::days(5));
    assert!(scheduler::schedule_jobs_based_on_activity(
        &mut ctx,
        &settings(LOCAL_SITE, json!({}))
    )?);
    Ok(())
}

#[test]
fn global_defaults_like_frappe() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = ctx(&mut *store, &reg);
    assert_eq!(defaults::get_global(&mut ctx, "disabled_apps")?, None);
    defaults::set_global(&mut ctx, "disabled_apps", Some(r#"["hrms"]"#))?;
    freeze(clock() + Duration::seconds(1));
    defaults::set_global(&mut ctx, "disabled_apps", Some(r#"["hrms", "crm"]"#))?;
    assert_eq!(
        defaults::get_global(&mut ctx, "disabled_apps")?.as_deref(),
        Some(r#"["hrms", "crm"]"#)
    );
    assert_eq!(
        defaults::get_global(&mut ctx, "Disabled Apps")?.as_deref(),
        Some(r#"["hrms", "crm"]"#),
        "kunci dicoba lagi dengan scrub"
    );
    assert_eq!(scheduler::disabled_apps(&mut ctx)?, ["hrms", "crm"]);
    let rows = ctx
        .store
        .find("DefaultValue", &[("defkey", Value::from("disabled_apps"))])?;
    assert_eq!(rows.len(), 1, "set_default mengganti baris lama");
    assert_eq!(rows[0]["parent"], json!("__global"));
    assert_eq!(rows[0]["parentfield"], json!("system_defaults"));

    defaults::set_global(&mut ctx, "disabled_apps", None)?;
    assert!(scheduler::disabled_apps(&mut ctx)?.is_empty());
    defaults::set_global(&mut ctx, "disabled_apps", Some("bukan json"))?;
    assert!(scheduler::disabled_apps(&mut ctx).is_err());
    Ok(())
}

fn ping(_: &mut Ctx<'_>) -> Result<()> {
    Ok(())
}

#[derive(Debug, Default)]
struct Recorder {
    ticks: Vec<Vec<String>>,
}

impl Forwarder for Recorder {
    fn forward(&mut self, job_types: &[String]) -> Result<bool> {
        self.ticks.push(job_types.to_vec());
        Ok(true)
    }
}

#[test]
fn tick_skips_inactive_scheduler_and_disabled_apps() -> Result<()> {
    let mut reg = registry()?;
    reg.scheduler_event(Frequency::All, "frappe_tests.jobs.ping", ping);
    let mut store = test_store(&reg)?;
    let mut ctx = ctx(&mut *store, &reg);
    let local = settings(LOCAL_SITE, json!({}));
    freeze(at("2026-12-21 08:00:00"));
    scheduler::sync_jobs(&mut ctx)?;
    let python = json!({"name": "py-sync", "method": "other_app.tasks.sync", "frequency": "All",
        "creation": "2026-12-21 08:00:00", "stopped": 0, "create_log": 0});
    ctx.store.insert("Scheduled Job Type", row(python))?;
    let mut recorder = Recorder::default();

    freeze(at("2026-12-21 08:10:00"));
    assert!(
        scheduler::tick(&mut ctx, &local, Some(&mut recorder))?.is_empty(),
        "enable_scheduler belum di-set"
    );
    assert!(recorder.ticks.is_empty());

    scheduler::set_scheduler_enabled(&mut ctx, true)?;
    let runs = scheduler::tick(&mut ctx, &local, Some(&mut recorder))?;
    let expected = [
        JobRun {
            method: "other_app.tasks.sync".into(),
            outcome: Outcome::Forwarded,
        },
        JobRun {
            method: "frappe_tests.jobs.ping".into(),
            outcome: Outcome::Complete,
        },
    ];
    assert_eq!(runs, expected);

    defaults::set_global(&mut ctx, "disabled_apps", Some(r#"["frappe_tests"]"#))?;
    freeze(at("2026-12-21 08:20:00"));
    let runs = scheduler::tick(&mut ctx, &local, Some(&mut recorder))?;
    assert_eq!(runs, expected[..1], "job app nonaktif dilewati");
    assert_eq!(recorder.ticks, [["py-sync"], ["py-sync"]]);

    freeze(at("2026-12-21 08:30:00"));
    let paused = settings(LOCAL_SITE, json!({"pause_scheduler": 1}));
    assert!(scheduler::tick(&mut ctx, &paused, Some(&mut recorder))?.is_empty());
    assert_eq!(recorder.ticks.len(), 2);
    Ok(())
}
