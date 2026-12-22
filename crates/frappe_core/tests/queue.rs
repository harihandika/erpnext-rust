//! Antrian job persisten (FRM-07-001).

use std::sync::mpsc;
use std::time::Duration;

use frappe_core::meta::chrono::NaiveDateTime;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::queue::{self, EnqueueOptions, Outcome};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Error, Registry, Result, Row, defaults, test_store};

const QUEUES: &[&str] = &["short", "default", "long"];

fn remember(ctx: &mut Ctx<'_>, args: Row) -> Result<()> {
    let value = args
        .get("value")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let user = ctx.user.clone();
    defaults::set_default(
        ctx,
        "job_value",
        Some(&format!("{value} oleh {user}")),
        "__global",
    )
}

fn broken(ctx: &mut Ctx<'_>, _: Row) -> Result<()> {
    defaults::set_default(ctx, "partial", Some("x"), "__global")?;
    Err(Error::validation("rusak"))
}

fn at(text: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").unwrap_or_default()
}

fn args(value: &str) -> Row {
    let mut row = Row::new();
    row.insert("value".into(), json!(value));
    row
}

#[test]
fn enqueue_run_retry_and_timeout() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?.load_json(queue::DOCTYPE_JSON)?;
    reg.job("app.remember", remember).job("app.broken", broken);
    let mut store = test_store(&reg)?;
    queue::ensure_table(&mut *store, &reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "budi@example.com");
    ctx.clock = || at("2026-12-22 10:00:00");

    assert!(queue::run_next(&mut ctx, QUEUES)?.is_none());
    assert!(queue::enqueue(&mut ctx, "app.unknown", &args(""), &EnqueueOptions::default()).is_err());

    // Job dalam transaksi yang dibatalkan ikut hilang.
    let undone: Result<()> = ctx.transaction(|ctx| {
        queue::enqueue(ctx, "app.remember", &args("batal"), &EnqueueOptions::default())?;
        Err(Error::validation("batal"))
    });
    assert!(undone.is_err());
    assert!(ctx.store.find("Rust Job", &[])?.is_empty());

    let dedup = EnqueueOptions {
        job_id: Some("satu".into()),
        ..EnqueueOptions::default()
    };
    assert!(queue::enqueue(&mut ctx, "app.remember", &args("halo"), &dedup)?.is_some());
    assert!(queue::enqueue(&mut ctx, "app.remember", &args("lagi"), &dedup)?.is_none());
    assert!(queue::run_next(&mut ctx, &["long"])?.is_none(), "antrian lain");
    ctx.user = "Administrator".into();
    let ran = queue::run_next(&mut ctx, QUEUES)?;
    assert_eq!(ran, Some(("app.remember".into(), Outcome::Done)));
    assert_eq!(
        defaults::get_global(&mut ctx, "job_value")?.as_deref(),
        Some("halo oleh budi@example.com")
    );
    assert_eq!(ctx.user, "Administrator");
    assert!(ctx.store.find("Rust Job", &[])?.is_empty());

    // Gagal: perubahan dibatalkan, diulang sekali setelah jeda, lalu Failed.
    let once = EnqueueOptions {
        max_retries: 1,
        ..EnqueueOptions::default()
    };
    queue::enqueue(&mut ctx, "app.broken", &args(""), &once)?;
    assert!(matches!(
        queue::run_next(&mut ctx, QUEUES)?,
        Some((_, Outcome::Retried(_)))
    ));
    assert_eq!(defaults::get_global(&mut ctx, "partial")?, None);
    assert!(queue::run_next(&mut ctx, QUEUES)?.is_none(), "masih dalam jeda");
    ctx.clock = || at("2026-12-22 10:02:00");
    assert!(matches!(
        queue::run_next(&mut ctx, QUEUES)?,
        Some((_, Outcome::Failed(_)))
    ));
    let rows = ctx.store.find("Rust Job", &[])?;
    assert_eq!(rows[0]["status"], "Failed");
    assert_eq!(rows[0]["error"], "rusak");

    // Job yang macet (Started melewati timeout) dipulihkan.
    let short = EnqueueOptions {
        queue: "short",
        timeout: Some(60),
        ..EnqueueOptions::default()
    };
    let name = queue::enqueue(&mut ctx, "app.remember", &args("macet"), &short)?.unwrap_or_default();
    frappe_core::store::set_value(
        ctx.store,
        "Rust Job",
        &name,
        &[
            ("status", json!("Started")),
            ("started_at", json!("2026-12-22 10:00:00.000000")),
        ],
    )?;
    assert_eq!(queue::recover(&mut ctx)?, 1);

    // Loop pekerja berhenti saat diminta.
    let (stop, stopped) = mpsc::channel();
    drop(stop);
    queue::work(
        &reg,
        &|| Err(Error::validation("tanpa koneksi")),
        QUEUES,
        Duration::from_secs(5),
        &stopped,
    );
    Ok(())
}
