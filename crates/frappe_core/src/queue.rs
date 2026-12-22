//! Antrian job latar belakang persisten untuk job Rust (FRM-07-001), pengganti `frappe.enqueue` bagi kode yang
//! sudah diport. Job Python tetap di antrian RQ Frappe (ADR-003).
//!
//! Antrian disimpan di DocType `Rust Job` ([`DOCTYPE_JSON`]); tabelnya tambahan milik Rust dan hanya dibuat bila
//! antrian dipakai ([`ensure_table`]). Karena baris ditulis dalam transaksi pemanggil, job baru terlihat setelah
//! transaksi itu disimpan (`enqueue_after_commit`), dan hilang bila dibatalkan.
//!
//! Job yang selesai dihapus; job yang gagal diulang sampai `max_retries`, lalu disimpan berstatus `Failed`.
//! Thread Rust tidak bisa dihentikan paksa, jadi `timeout` berarti: job `Started` yang melewati batas dianggap
//! gagal ([`recover`]) karena proses pekerjanya mati atau macet.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use frappe_meta::DocType;
use frappe_meta::chrono::{self, NaiveDateTime};
use frappe_meta::serde_json::{self, Value, json};

use crate::context::{Ctx, Registry};
use crate::query::{self, Filter, ListQuery, RowLock};
use crate::store::{self, Row, Store};
use crate::{Error, Result, naming, permissions};

/// JSON DocType antrian; daftarkan dengan `registry.load_json(queue::DOCTYPE_JSON)`.
pub const DOCTYPE_JSON: &[&str] = &[include_str!("../core/rust_job.json")];

const TABLE: &str = "Rust Job";

/// Implementasi job: menerima argumen yang dikirim saat `enqueue`.
pub type QueueJob = fn(&mut Ctx<'_>, Row) -> Result<()>;

/// Pilihan [`enqueue`].
#[derive(Debug, Clone)]
pub struct EnqueueOptions {
    /// `short`, `default`, atau `long`.
    pub queue: &'static str,
    /// Bila diisi, tidak diantrikan lagi selama job dengan ID sama masih menunggu atau berjalan
    /// (`deduplicate`).
    pub job_id: Option<String>,
    /// Batas waktu detik; bawaan menurut antrian (300 untuk short/default, 1500 untuk long).
    pub timeout: Option<i64>,
    /// Ulangan bila gagal.
    pub max_retries: i64,
    /// Jalankan paling cepat pada waktu ini.
    pub at: Option<NaiveDateTime>,
}

impl Default for EnqueueOptions {
    fn default() -> Self {
        EnqueueOptions {
            queue: "default",
            job_id: None,
            timeout: None,
            max_retries: 0,
            at: None,
        }
    }
}

/// Membuat atau menyamakan tabel antrian (hanya perlu sekali per site).
pub fn ensure_table(store: &mut dyn Store, registry: &Registry) -> Result<()> {
    store.sync_doctype(registry.get(TABLE)?)
}

fn stamp(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%d %H:%M:%S%.6f").to_string()
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn int(row: &Row, key: &str) -> i64 {
    row.get(key).map_or(0, |v| crate::num::cint(v, 0))
}

/// `frappe.enqueue(method, **args)`: `None` bila job dengan `job_id` yang sama sudah antre.
pub fn enqueue(
    ctx: &mut Ctx<'_>,
    method: &str,
    args: &Row,
    options: &EnqueueOptions,
) -> Result<Option<String>> {
    if ctx.registry.queue_job(method).is_none() {
        return Err(Error::not_found("Method", method));
    }
    if !matches!(options.queue, "short" | "default" | "long") {
        return Err(Error::validation(format!(
            "Queue should be one of short, default, long: {}",
            options.queue
        )));
    }
    ctx.transaction(|ctx| {
        if let Some(id) = &options.job_id {
            let same = ctx.store.find(TABLE, &[("job_id", Value::from(id.as_str()))])?;
            if same.iter().any(|r| text(r, "status") != "Failed") {
                return Ok(None);
            }
        }
        let now = ctx.now();
        let name = naming::hash_name(now);
        let timeout = options
            .timeout
            .unwrap_or(if options.queue == "long" { 1500 } else { 300 });
        let Value::Object(row) = json!({
            "name": name,
            "owner": ctx.user,
            "creation": stamp(now),
            "modified": stamp(now),
            "modified_by": ctx.user,
            "docstatus": 0,
            "idx": 0,
            "queue": options.queue,
            "method": method,
            "arguments": Value::Object(args.clone()).to_string(),
            "status": "Queued",
            "job_id": options.job_id,
            "user": ctx.user,
            "enqueue_at": stamp(options.at.unwrap_or(now)),
            "timeout": timeout,
            "retries": 0,
            "max_retries": options.max_retries,
        }) else {
            return Ok(None);
        };
        ctx.store.insert(TABLE, row)?;
        Ok(Some(name))
    })
}

/// Hasil satu job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Selesai; baris dihapus.
    Done,
    /// Gagal, diantrikan lagi.
    Retried(String),
    /// Gagal; disimpan berstatus `Failed`.
    Failed(String),
}

fn fail(ctx: &mut Ctx<'_>, job: &Row, error: &str) -> Result<Outcome> {
    let name = text(job, "name").to_string();
    let retries = int(job, "retries");
    let now = ctx.now();
    let retry = retries < int(job, "max_retries");
    // Jeda bertambah: 1, 2, 4, ... menit (paling lama satu jam).
    let delay = chrono::Duration::seconds((60_i64 << retries.clamp(0, 6)).min(3600));
    let values = if retry {
        vec![
            ("status", Value::from("Queued")),
            ("retries", Value::from(retries + 1)),
            ("enqueue_at", Value::from(stamp(now + delay))),
            ("error", Value::from(error)),
        ]
    } else {
        vec![("status", Value::from("Failed")), ("error", Value::from(error))]
    };
    ctx.transaction(|ctx| store::set_value(ctx.store, TABLE, &name, &values))?;
    Ok(if retry {
        Outcome::Retried(error.to_string())
    } else {
        Outcome::Failed(error.to_string())
    })
}

/// Mengambil job tertua yang siap dari `queues` dan menandainya `Started`. Baris yang sedang diambil pekerja lain
/// dilewati (`for update skip locked`).
fn claim(ctx: &mut Ctx<'_>, queues: &[&str]) -> Result<Option<Row>> {
    ctx.transaction(|ctx| {
        let now = stamp(ctx.now());
        let mut query = ListQuery::filtered(vec![
            Filter::eq("status", "Queued"),
            Filter::new("queue", "in", json!(queues)),
            Filter::new("enqueue_at", "<=", now.as_str()),
        ])
        .fields(&["*"])
        .order_by("creation asc, name asc")
        .limit(1);
        query.lock = Some(RowLock::SkipLocked);
        let Some(job) = query::get_all(ctx, TABLE, &query)?.into_iter().next() else {
            return Ok(None);
        };
        let values = [
            ("status", Value::from("Started")),
            ("started_at", Value::from(now)),
        ];
        store::set_value(ctx.store, TABLE, text(&job, "name"), &values)?;
        Ok(Some(job))
    })
}

/// Menjalankan paling banyak satu job; `None` bila antrian kosong. Job berjalan sebagai pengguna yang
/// mengantrikannya, dalam satu transaksi (diulang bila deadlock).
pub fn run_next(ctx: &mut Ctx<'_>, queues: &[&str]) -> Result<Option<(String, Outcome)>> {
    let Some(job) = claim(ctx, queues)? else {
        return Ok(None);
    };
    let name = text(&job, "name").to_string();
    let method = text(&job, "method").to_string();
    let Some(run) = ctx.registry.queue_job(&method) else {
        let outcome = fail(ctx, &job, &format!("method {method} is not registered"))?;
        return Ok(Some((method, outcome)));
    };
    let args: Row = serde_json::from_str(text(&job, "arguments")).unwrap_or_default();
    let user = text(&job, "user");
    let user = if user.is_empty() {
        permissions::ADMINISTRATOR
    } else {
        user
    };
    let session = std::mem::replace(&mut ctx.user, user.to_string());
    let done = ctx.transaction_with_retry(|ctx| {
        run(ctx, args.clone())?;
        ctx.store.delete(TABLE, &[("name", Value::from(name.as_str()))])?;
        Ok(())
    });
    ctx.user = session;
    let outcome = match done {
        Ok(()) => Outcome::Done,
        Err(e) => {
            tracing::error!(%method, error = %e, "job gagal");
            fail(ctx, &job, &e.to_string())?
        }
    };
    Ok(Some((method, outcome)))
}

/// Job `Started` yang melewati `timeout` diantrikan lagi atau ditandai gagal. Mengembalikan jumlahnya.
pub fn recover(ctx: &mut Ctx<'_>) -> Result<usize> {
    let started = ctx.store.find(TABLE, &[("status", Value::from("Started"))])?;
    let now = ctx.now();
    let mut count = 0;
    for job in started {
        let since = NaiveDateTime::parse_from_str(text(&job, "started_at"), "%Y-%m-%d %H:%M:%S%.f").ok();
        if since.is_none_or(|t| (now - t).num_seconds() > int(&job, "timeout")) {
            fail(ctx, &job, "job exceeded its timeout")?;
            count += 1;
        }
    }
    Ok(count)
}

/// Loop pekerja untuk satu site: jalankan job sampai antrian kosong, tidur `idle`, ulangi sampai `stop`.
/// Setiap job memakai koneksi dan setting site baru.
pub fn work(
    registry: &Registry,
    connect: &dyn Fn() -> Result<Box<dyn Store>>,
    queues: &[&str],
    idle: Duration,
    stop: &Receiver<()>,
) {
    loop {
        let step = || -> Result<bool> {
            let mut store = connect()?;
            let custom = crate::custom::apply(&mut *store, registry)?;
            let registry = custom.as_ref().unwrap_or(registry);
            let mut ctx = Ctx::new(&mut *store, registry, permissions::ADMINISTRATOR);
            crate::site::apply_system_settings(&mut ctx)?;
            recover(&mut ctx)?;
            Ok(run_next(&mut ctx, queues)?.is_some())
        };
        let busy = step().unwrap_or_else(|e| {
            tracing::error!(error = %e, "pekerja antrian");
            false
        });
        let wait = if busy { Duration::ZERO } else { idle };
        match stop.recv_timeout(wait) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Metadata DocType antrian, mis. untuk memeriksa apakah sudah terdaftar.
pub fn doctype(registry: &Registry) -> Result<&DocType> {
    registry.get(TABLE)
}
