//! Scheduler (FRM-07-002). Port dari `frappe/utils/scheduler.py` dan `scheduled_job_type.py`.
//!
//! Modul mendaftarkan job dengan nama method Python yang sama (`registry.scheduler_event(...)`). Status job disimpan
//! di tabel Frappe `Scheduled Job Type` (`stopped`, `last_execution`) dan `Scheduled Job Log`, jadi tidak ada
//! migrasi saat Python dimatikan. Jadwal dihitung sama dengan Frappe: cron per frekuensi, mulai dari
//! `last_execution` (atau `creation`), dan job Maintenance digeser 0-59 menit menurut hash nama site.
//!
//! Rust adalah satu-satunya scheduler (ADR-003). [`run_pending`] menjalankan job Rust yang jatuh tempo di proses ini,
//! satu transaksi per job. Job yang belum diport diteruskan ke Python lewat [`Forwarder`] ([`BenchForwarder`]), yang
//! memakai `ScheduledJobType.enqueue()` milik Frappe. [`tick`] membungkusnya dengan cek yang sama dengan
//! `enqueue_events_for_site`: scheduler tidak aktif ([`is_scheduler_inactive`]), site dorman ([`is_dormant`]), dan
//! app yang dinonaktifkan (`disabled_apps`).
//!
//! Beda dengan Frappe: `is_dormant` dan `schedule_jobs_based_on_activity` tidak di-cache satu jam (`redis_cache`),
//! jadi perubahan aktivitas langsung terlihat. Proses loop-nya (bersama server FRM-06) belum ada.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};

use frappe_meta::chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Timelike};
use frappe_meta::serde_json::{Value, json};

use crate::conf::{SiteConfig, truthy};
use crate::permissions::ADMINISTRATOR;
use crate::store::{Row, Store, set_value};
use crate::users::insert_raw;
use crate::{Ctx, Error, Registry, Result, defaults, single};

const JOB_TYPE: &str = "Scheduled Job Type";
const JOB_LOG: &str = "Scheduled Job Log";
const SYSTEM_SETTINGS: &str = "System Settings";
/// `FRAPPE_CLOUD_DOMAINS` (`frappe/utils/frappecloud.py`).
const FRAPPE_CLOUD_DOMAINS: [&str; 4] = ["frappe.cloud", "erpnext.com", "frappehr.com", "frappe.dev"];
const DATETIME: &str = "%Y-%m-%d %H:%M:%S%.6f";

/// Fungsi job; dijalankan sebagai Administrator dalam satu transaksi.
pub type Job = fn(&mut Ctx<'_>) -> Result<()>;

/// Frekuensi job (kunci `scheduler_events` di hooks.py).
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Frequency {
    All,
    Hourly,
    HourlyLong,
    HourlyMaintenance,
    Daily,
    DailyLong,
    DailyMaintenance,
    Weekly,
    WeeklyLong,
    Monthly,
    MonthlyLong,
    Yearly,
    Annual,
    /// Ekspresi cron sendiri, mis. `"0/15 * * * *"`.
    Cron(String),
}

impl Frequency {
    /// Nilai kolom `frequency`, mis. `Daily Maintenance`.
    pub fn label(&self) -> &str {
        match self {
            Frequency::All => "All",
            Frequency::Hourly => "Hourly",
            Frequency::HourlyLong => "Hourly Long",
            Frequency::HourlyMaintenance => "Hourly Maintenance",
            Frequency::Daily => "Daily",
            Frequency::DailyLong => "Daily Long",
            Frequency::DailyMaintenance => "Daily Maintenance",
            Frequency::Weekly => "Weekly",
            Frequency::WeeklyLong => "Weekly Long",
            Frequency::Monthly => "Monthly",
            Frequency::MonthlyLong => "Monthly Long",
            Frequency::Yearly => "Yearly",
            Frequency::Annual => "Annual",
            Frequency::Cron(_) => "Cron",
        }
    }

    /// Nilai kolom `cron_format`: kosong kecuali untuk [`Frequency::Cron`].
    pub fn cron_format(&self) -> &str {
        match self {
            Frequency::Cron(expr) => expr,
            _ => "",
        }
    }
}

/// Job yang didaftarkan modul.
#[derive(Debug, Clone)]
pub struct ScheduledJob {
    /// Nama method Python (kunci baris `Scheduled Job Type`), mis.
    /// `erpnext.quality_management.doctype.quality_review.quality_review.review`.
    pub method: String,
    /// Frekuensi.
    pub frequency: Frequency,
    /// Implementasi Rust.
    pub job: Job,
}

/// Setting scheduler dari site config.
#[derive(Debug, Clone)]
pub struct SchedulerSettings {
    /// Nama site (`frappe.local.site`); menentukan offset menit job Maintenance.
    pub site: String,
    /// `scheduler_interval` (detik) untuk frekuensi `All`; Frappe memakai 240 bila kosong.
    pub interval_secs: u32,
    /// Site config (`maintenance_mode`, `pause_scheduler`, `disable_scheduler`, `developer_mode`).
    pub conf: SiteConfig,
}

impl SchedulerSettings {
    /// Setting untuk `site` dengan interval bawaan Frappe dan site config kosong.
    pub fn new(site: impl Into<String>) -> Self {
        Self::from_conf(site, SiteConfig::default())
    }

    /// Setting dari site config yang sudah dibaca; `interval_secs` dari `scheduler_interval`.
    pub fn from_conf(site: impl Into<String>, conf: SiteConfig) -> Self {
        let interval_secs = u32::try_from(conf.int("scheduler_interval"))
            .ok()
            .filter(|s| *s > 0)
            .unwrap_or(240);
        SchedulerSettings {
            site: site.into(),
            interval_secs,
            conf,
        }
    }

    /// Setting dari `<sites_dir>/common_site_config.json` dan `<sites_dir>/<site>/site_config.json`.
    pub fn load(sites_dir: &Path, site: &str) -> Result<Self> {
        Ok(Self::from_conf(site, SiteConfig::load(sites_dir, site)?))
    }
}

/// Hasil satu job pada satu tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRun {
    /// Method job.
    pub method: String,
    /// Apa yang terjadi.
    pub outcome: Outcome,
}

/// Hasil job pada satu tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Job Rust selesai.
    Complete,
    /// Job Rust gagal dan di-rollback; pesan juga ditulis ke `Scheduled Job Log.details`.
    Failed(String),
    /// Method tidak ada di Rust; diteruskan ke Python.
    Forwarded,
}

/// Penerus job yang belum diport ke Python (ADR-003).
pub trait Forwarder: std::fmt::Debug {
    /// Dipanggil sekali per tick dengan nama baris `Scheduled Job Type` yang jatuh tempo tanpa implementasi Rust.
    /// `Ok(false)` berarti tick ini dilewati; job tetap jatuh tempo di tick berikutnya.
    fn forward(&mut self, job_types: &[String]) -> Result<bool>;
}

/// Meneruskan lewat `bench --site <site> execute`. Python memanggil `ScheduledJobType.enqueue()` untuk setiap baris,
/// jadi pengecekan jatuh tempo, antrian RQ, timeout, pencegahan job ganda, dan log tetap milik Frappe. Proses tidak
/// ditunggu. Bila proses tick sebelumnya masih berjalan, tick ini dilewati.
#[derive(Debug)]
pub struct BenchForwarder {
    /// Folder `frappe-bench`.
    pub bench_dir: PathBuf,
    /// Nama site.
    pub site: String,
    /// Program bench, biasanya `bench`.
    pub program: String,
    child: Option<Child>,
}

impl BenchForwarder {
    /// Penerus untuk `site` di folder bench `bench_dir`.
    pub fn new(bench_dir: impl Into<PathBuf>, site: impl Into<String>) -> Self {
        BenchForwarder {
            bench_dir: bench_dir.into(),
            site: site.into(),
            program: "bench".into(),
            child: None,
        }
    }

    /// Perintah untuk satu tick. Nama baris ditulis sebagai list JSON, yang juga literal Python yang sah.
    pub fn command(&self, job_types: &[String]) -> Command {
        let names = Value::from(job_types.to_vec()).to_string();
        let expr = format!("[frappe.get_doc('Scheduled Job Type', n).enqueue() for n in {names}]");
        let mut cmd = Command::new(&self.program);
        cmd.current_dir(&self.bench_dir)
            .args(["--site", &self.site, "execute", &expr])
            .stdout(Stdio::null());
        cmd
    }
}

impl Forwarder for BenchForwarder {
    fn forward(&mut self, job_types: &[String]) -> Result<bool> {
        if let Some(child) = &mut self.child {
            match child.try_wait() {
                Ok(None) => {
                    tracing::warn!("bench execute tick sebelumnya belum selesai; job Python dilewati");
                    return Ok(false);
                }
                Ok(Some(status)) if !status.success() => tracing::error!(%status, "bench execute gagal"),
                Ok(Some(_)) => {}
                Err(e) => tracing::error!(error = %e, "status bench execute tidak terbaca"),
            }
        }
        let child = self
            .command(job_types)
            .spawn()
            .map_err(|e| Error::validation(format!("Tidak bisa menjalankan {}: {e}", self.program)))?;
        self.child = Some(child);
        Ok(true)
    }
}

fn text(row: &Row, key: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn flag(row: &Row, key: &str) -> bool {
    crate::num::cint(row.get(key).unwrap_or(&Value::Null), 0) != 0
}

/// `sync_jobs` tanpa `clear_events`: baris untuk setiap job terdaftar dibuat, atau frekuensi dan cron-nya
/// diperbarui. Baris lain tidak dihapus karena database dipakai bersama dengan Python.
pub fn sync_jobs(ctx: &mut Ctx<'_>) -> Result<()> {
    let registry = ctx.registry;
    for job in registry.scheduled_jobs() {
        let (frequency, cron) = (job.frequency.label(), job.frequency.cron_format());
        let logged = !matches!(frequency, "All" | "Cron");
        let existing = ctx
            .store
            .find(JOB_TYPE, &[("method", Value::from(job.method.as_str()))])?;
        let Some(row) = existing.into_iter().next() else {
            let row = json!({"method": job.method, "frequency": frequency, "cron_format": cron,
                "create_log": i64::from(logged), "stopped": 0});
            insert_raw(ctx, JOB_TYPE, row.as_object().cloned().unwrap_or_default())?;
            continue;
        };
        if text(&row, "frequency") != frequency || text(&row, "cron_format") != cron {
            let mut values = vec![
                ("frequency", Value::from(frequency)),
                ("cron_format", Value::from(cron)),
            ];
            if logged {
                values.push(("create_log", Value::from(1)));
            }
            if frequency != "Cron" {
                values.push(("queue", Value::from("")));
            }
            set_value(ctx.store, JOB_TYPE, &text(&row, "name"), &values)?;
        }
    }
    Ok(())
}

/// `CRON_MAP` di `get_next_execution`.
fn default_cron(frequency: &str, interval_secs: u32) -> Option<String> {
    Some(
        match frequency {
            "Yearly" | "Annual" => "0 0 1 1 *",
            "Monthly" | "Monthly Long" => "0 0 1 * *",
            "Weekly" | "Weekly Long" => "0 0 * * 0",
            "Daily" | "Daily Long" | "Daily Maintenance" => "0 0 * * *",
            "Hourly" | "Hourly Long" | "Hourly Maintenance" => "0 * * * *",
            "All" => return Some(format!("*/{} * * * *", interval_secs / 60)),
            _ => return None,
        }
        .to_string(),
    )
}

/// Offset menit job Maintenance: `int(sha1(site).hexdigest(), 16) % 60`.
pub fn maintenance_offset(site: &str) -> i64 {
    sha1_smol::Sha1::from(site)
        .digest()
        .to_string()
        .chars()
        .fold(0, |acc, c| {
            (acc * 16 + i64::from(c.to_digit(16).unwrap_or(0))) % 60
        })
}

fn parse_datetime(s: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f").ok()
}

/// `get_next_execution`: kapan job pada baris `Scheduled Job Type` ini jatuh tempo berikutnya.
pub fn next_execution(row: &Row, settings: &SchedulerSettings) -> Result<NaiveDateTime> {
    let frequency = text(row, "frequency");
    let cron = Some(text(row, "cron_format"))
        .filter(|c| !c.is_empty())
        .or_else(|| default_cron(&frequency, settings.interval_secs))
        .ok_or_else(|| Error::validation("Cron format is required for job types with Cron frequency."))?;
    let last = [text(row, "last_execution"), text(row, "creation")]
        .iter()
        .find_map(|s| parse_datetime(s))
        .unwrap_or_default();
    let offset = Duration::minutes(maintenance_offset(&settings.site));
    let start = if frequency == "Hourly Maintenance" {
        last - offset
    } else {
        last
    };
    let next = Cron::parse(&cron)?.next_after(start)?;
    Ok(match frequency.as_str() {
        "Hourly Maintenance" | "Daily Maintenance" => next + offset,
        _ => next,
    })
}

/// `is_scheduler_inactive`: maintenance mode, `pause_scheduler`, atau scheduler dimatikan ([`is_scheduler_disabled`]).
pub fn is_scheduler_inactive(ctx: &mut Ctx<'_>, settings: &SchedulerSettings) -> Result<bool> {
    let site = settings.site.as_str();
    if settings.conf.is_set("maintenance_mode") {
        tracing::info!(%site, "Maintenance mode is ON");
        return Ok(true);
    }
    if settings.conf.is_set("pause_scheduler") {
        tracing::info!(%site, "frappe.conf.pause_scheduler is SET");
        return Ok(true);
    }
    is_scheduler_disabled(ctx, settings)
}

/// `is_scheduler_disabled`: `disable_scheduler` di site config, atau `System Settings.enable_scheduler` kosong.
pub fn is_scheduler_disabled(ctx: &mut Ctx<'_>, settings: &SchedulerSettings) -> Result<bool> {
    let site = settings.site.as_str();
    if settings.conf.is_set("disable_scheduler") {
        tracing::info!(%site, "frappe.conf.disable_scheduler is SET");
        return Ok(true);
    }
    let disabled = !truthy(&single::system_setting(ctx, "enable_scheduler")?);
    if disabled {
        tracing::info!(%site, "SystemSettings.enable_scheduler is UNSET");
    }
    Ok(disabled)
}

/// `toggle_scheduler` (`bench enable-scheduler` / `disable-scheduler`).
pub fn set_scheduler_enabled(ctx: &mut Ctx<'_>, enable: bool) -> Result<()> {
    single::set_value(
        ctx,
        SYSTEM_SETTINGS,
        &[("enable_scheduler", Value::from(i64::from(enable)))],
    )
}

/// `on_frappecloud`: nama site berakhiran domain Frappe Cloud.
pub fn on_frappecloud(site: &str) -> bool {
    FRAPPE_CLOUD_DOMAINS.iter().any(|d| site.ends_with(d))
}

/// Nilai datetime terbesar pada `field` di semua baris `doctype` (`get_value(..., order_by="<field> desc")` di
/// MariaDB, yang menaruh null di akhir).
fn latest(ctx: &mut Ctx<'_>, doctype: &str, field: &str) -> Result<Option<NaiveDateTime>> {
    Ok(ctx
        .store
        .find(doctype, &[])?
        .iter()
        .filter_map(|r| parse_datetime(&text(r, field)))
        .max())
}

/// `is_dormant`: hanya untuk site Frappe Cloud tanpa `developer_mode`. Site dorman bila tidak ada user yang aktif
/// (`User.last_active`) selama `System Settings.dormant_days` hari. `dormant_days` = 0 mematikan cek ini.
pub fn is_dormant(ctx: &mut Ctx<'_>, settings: &SchedulerSettings) -> Result<bool> {
    if settings.conf.is_set("developer_mode") || !on_frappecloud(&settings.site) {
        return Ok(false);
    }
    let days = crate::num::cint(&single::system_setting(ctx, "dormant_days")?, 0);
    if days == 0 {
        return Ok(false);
    }
    // Nilai `dormant_days` yang terlalu besar untuk `Duration` tidak pernah tercapai.
    let Some(threshold) = Duration::try_days(days) else {
        return Ok(false);
    };
    let now = ctx.now();
    Ok(latest(ctx, "User", "last_active")?.is_none_or(|last| now - last >= threshold))
}

/// `schedule_jobs_based_on_activity`: site aktif selalu menjalankan job. Site dorman menjalankannya sekali sehari,
/// dihitung dari `Scheduled Job Log` terakhir.
pub fn schedule_jobs_based_on_activity(ctx: &mut Ctx<'_>, settings: &SchedulerSettings) -> Result<bool> {
    if !is_dormant(ctx, settings)? {
        return Ok(true);
    }
    let now = ctx.now();
    Ok(latest(ctx, JOB_LOG, "creation")?.is_none_or(|last| now - last >= Duration::days(1)))
}

/// Satu tick untuk satu site (`enqueue_events_for_site` + `enqueue_events`): tidak menjalankan apa pun bila
/// scheduler tidak aktif atau site dorman sudah menjalankan job dalam 24 jam terakhir, selain itu [`run_pending`].
pub fn tick(
    ctx: &mut Ctx<'_>,
    settings: &SchedulerSettings,
    forwarder: Option<&mut dyn Forwarder>,
) -> Result<Vec<JobRun>> {
    if is_scheduler_inactive(ctx, settings)? || !schedule_jobs_based_on_activity(ctx, settings)? {
        return Ok(Vec::new());
    }
    run_pending(ctx, settings, forwarder)
}

/// `frappe.get_disabled_apps()`: daftar JSON pada default global `disabled_apps`.
pub fn disabled_apps(ctx: &mut Ctx<'_>) -> Result<Vec<String>> {
    match defaults::get_global(ctx, "disabled_apps")? {
        Some(json) if !json.is_empty() => Ok(frappe_meta::serde_json::from_str(&json)?),
        _ => Ok(Vec::new()),
    }
}

/// `ScheduledJobType.is_app_disabled` untuk job dengan method: app = bagian pertama method. Job Server Script
/// diputuskan Python saat diteruskan (`get_disabled_modules`).
fn is_app_disabled(row: &Row, disabled: &[String]) -> bool {
    let method = text(row, "method");
    let app = method.split('.').next().unwrap_or_default();
    text(row, "server_script").is_empty() && !method.is_empty() && disabled.iter().any(|d| d == app)
}

/// `enqueue_events` + `execute` untuk satu tick, tanpa cek scheduler aktif di [`tick`]: semua baris yang tidak
/// `stopped`, bukan milik app di `disabled_apps`, dan sudah jatuh tempo, urut nama.
/// - Method tanpa implementasi Rust diteruskan sekaligus ke `forwarder` sebelum job Rust dijalankan. Tanpa
///   `forwarder` (tes, atau site yang belum memakai ADR-003) baris itu dilewati.
/// - Job Rust berjalan sebagai Administrator, masing-masing dalam transaksinya sendiri. Job yang gagal dicatat
///   `Failed` tanpa menghentikan job lain.
pub fn run_pending(
    ctx: &mut Ctx<'_>,
    settings: &SchedulerSettings,
    forwarder: Option<&mut dyn Forwarder>,
) -> Result<Vec<JobRun>> {
    let registry = ctx.registry;
    let now = ctx.now();
    let disabled = disabled_apps(ctx)?;
    let mut rows = ctx.store.find(JOB_TYPE, &[("stopped", Value::from(0))])?;
    rows.retain(|row| !is_app_disabled(row, &disabled));
    rows.sort_by_key(|r| text(r, "name"));
    rows.retain(|row| match next_execution(row, settings) {
        Ok(next) => next <= now,
        Err(e) => {
            tracing::error!(method = text(row, "method"), error = %e, "jadwal job tidak valid");
            false
        }
    });
    let (mut rust, mut python) = (Vec::new(), Vec::new());
    for row in rows {
        match registry
            .scheduled_jobs()
            .iter()
            .find(|j| j.method == text(&row, "method"))
        {
            Some(job) => rust.push((row, job.job)),
            None => python.push(row),
        }
    }
    let mut runs = Vec::new();
    if let Some(forwarder) = forwarder.filter(|_| !python.is_empty()) {
        let names: Vec<String> = python.iter().map(|r| text(r, "name")).collect();
        if forwarder.forward(&names)? {
            runs.extend(python.iter().map(|r| JobRun {
                method: text(r, "method"),
                outcome: Outcome::Forwarded,
            }));
        }
    }
    let user = std::mem::replace(&mut ctx.user, ADMINISTRATOR.to_string());
    let out = rust.iter().try_for_each(|(row, job)| {
        runs.push(execute(ctx, row, *job)?);
        Ok(())
    });
    ctx.user = user;
    out.map(|()| runs)
}

/// `ScheduledJobType.execute`: log `Start`, jalankan, lalu `Complete` atau `Failed`.
fn execute(ctx: &mut Ctx<'_>, row: &Row, job: Job) -> Result<JobRun> {
    let (name, method) = (text(row, "name"), text(row, "method"));
    let create_log = flag(row, "create_log");
    tracing::info!(%method, "Scheduled Job Start");
    let log = log_status(ctx, &name, create_log, None, "Start", None)?;
    let error = ctx.transaction_with_retry(job).err().map(|e| e.to_string());
    let status = if error.is_some() { "Failed" } else { "Complete" };
    tracing::info!(%method, status, error = error.as_deref().unwrap_or(""), "Scheduled Job {status}");
    log_status(ctx, &name, create_log, log, status, error.as_deref())?;
    let outcome = error.map_or(Outcome::Complete, Outcome::Failed);
    Ok(JobRun { method, outcome })
}

/// `update_scheduler_log`. Tanpa `create_log` hanya `last_execution` yang diperbarui (setiap status).
fn log_status(
    ctx: &mut Ctx<'_>,
    job_type: &str,
    create_log: bool,
    log: Option<String>,
    status: &str,
    details: Option<&str>,
) -> Result<Option<String>> {
    ctx.transaction(|ctx| {
        let now = Value::from(ctx.now().format(DATETIME).to_string());
        if !create_log {
            set_value(ctx.store, JOB_TYPE, job_type, &[("last_execution", now)])?;
            return Ok(None);
        }
        let log = match log {
            Some(log) => log,
            None => insert_raw(
                ctx,
                JOB_LOG,
                json!({"scheduled_job_type": job_type, "status": status})
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
            )?,
        };
        let mut values = vec![("status", Value::from(status))];
        if let Some(details) = details {
            values.push(("details", Value::from(details)));
        }
        set_value(ctx.store, JOB_LOG, &log, &values)?;
        if status == "Start" {
            set_value(ctx.store, JOB_TYPE, job_type, &[("last_execution", now)])?;
        }
        Ok(Some(log))
    })
}

/// `sleep_duration`: dengan tick bawaan (240 detik) scheduler tidur sampai kelipatan 4 menit berikutnya, agar job
/// jam 12:00 berjalan pukul 12:00. Tick lain dipakai apa adanya.
pub fn sleep_duration(tick_secs: u64, now: NaiveDateTime) -> std::time::Duration {
    if tick_secs != 240 {
        return std::time::Duration::from_secs(tick_secs);
    }
    let left = 4 - i64::from(now.minute() % 4);
    let next = now.with_second(0).unwrap_or(now) + Duration::minutes(left);
    (next - now).to_std().unwrap_or_default()
}

/// `get_scheduler_tick`: `scheduler_tick_interval` (detik) dari site config, bawaan 240.
pub fn tick_secs(conf: &SiteConfig) -> u64 {
    u64::try_from(conf.int("scheduler_tick_interval"))
        .ok()
        .filter(|s| *s > 0)
        .unwrap_or(240)
}

/// Satu tick dengan koneksi baru dari `connect`: setting site dibaca dari System Settings
/// ([`crate::site::apply_system_settings`]), lalu [`tick`].
pub fn tick_site(
    registry: &Registry,
    settings: &SchedulerSettings,
    connect: &dyn Fn() -> Result<Box<dyn Store>>,
    forwarder: Option<&mut dyn Forwarder>,
) -> Result<Vec<JobRun>> {
    let mut store = connect()?;
    let custom = crate::custom::apply(&mut *store, registry)?;
    let mut ctx = Ctx::new(&mut *store, custom.as_ref().unwrap_or(registry), ADMINISTRATOR);
    crate::site::apply_system_settings(&mut ctx)?;
    tick(&mut ctx, settings, forwarder)
}

/// `start_scheduler` untuk satu site: [`sync_jobs`] sekali, lalu berulang tidur [`sleep_duration`] dan
/// [`tick_site`] sampai `stop` menerima pesan atau pengirimnya di-drop. Error satu tick dicatat, loop tetap jalan.
pub fn run_loop<F: Forwarder>(
    registry: &Registry,
    settings: &SchedulerSettings,
    connect: &dyn Fn() -> Result<Box<dyn Store>>,
    mut forwarder: Option<F>,
    stop: &Receiver<()>,
) {
    let tick_secs = tick_secs(&settings.conf);
    let synced = connect().and_then(|mut store| {
        let mut ctx = Ctx::new(&mut *store, registry, ADMINISTRATOR);
        ctx.transaction(sync_jobs)
    });
    if let Err(e) = synced {
        tracing::error!(site = %settings.site, error = %e, "sync_jobs gagal");
    }
    tracing::info!(site = %settings.site, tick_secs, "scheduler berjalan");
    loop {
        let wait = sleep_duration(tick_secs, crate::context::system_now());
        if !matches!(stop.recv_timeout(wait), Err(RecvTimeoutError::Timeout)) {
            tracing::info!(site = %settings.site, "scheduler berhenti");
            return;
        }
        let forwarder = forwarder.as_mut().map(|f| f as &mut dyn Forwarder);
        match tick_site(registry, settings, connect, forwarder) {
            Ok(runs) => {
                let forwarded = runs.iter().filter(|r| r.outcome == Outcome::Forwarded).count();
                tracing::debug!(site = %settings.site, jobs = runs.len(), forwarded, "tick scheduler");
            }
            Err(e) => tracing::error!(site = %settings.site, error = %e, "tick scheduler gagal"),
        }
    }
}

/// Ekspresi cron 5 field (menit jam tanggal bulan hari) dengan semantik `croniter`: `*`, `a`, `a-b`, `*/n`, `a/n`,
/// `a-b/n`, daftar `a,b`, nama bulan/hari (`jan`, `mon`), makro `@daily` dst. Hari 0 dan 7 = Minggu. Bila tanggal
/// dan hari sama-sama dibatasi, cukup salah satu yang cocok.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    minute: u64,
    hour: u64,
    dom: u64,
    month: u64,
    dow: u64,
    any_dom: bool,
    any_dow: bool,
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

impl Cron {
    /// Membaca ekspresi cron.
    pub fn parse(expr: &str) -> Result<Cron> {
        let bad = || Error::validation(format!("<code>{expr}</code> is not a valid Cron expression."));
        let full = match expr.trim() {
            "@yearly" | "@annually" => "0 0 1 1 *",
            "@monthly" => "0 0 1 * *",
            "@weekly" => "0 0 * * 0",
            "@daily" | "@midnight" => "0 0 * * *",
            "@hourly" => "0 * * * *",
            other => other,
        };
        let parts: Vec<&str> = full.split_whitespace().collect();
        let [minute, hour, dom, month, dow] = parts[..] else {
            return Err(bad());
        };
        let parse =
            |spec: &str, min: u32, max: u32, names: &[&str]| field(spec, min, max, names).ok_or_else(bad);
        let mut dow_mask = parse(dow, 0, 7, &DAYS)?;
        if dow_mask & (1 << 7) != 0 {
            dow_mask = (dow_mask | 1) & !(1 << 7);
        }
        Ok(Cron {
            minute: parse(minute, 0, 59, &[])?,
            hour: parse(hour, 0, 23, &[])?,
            dom: parse(dom, 1, 31, &[])?,
            month: parse(month, 1, 12, &MONTHS)?,
            dow: dow_mask,
            any_dom: matches!(dom, "*" | "?"),
            any_dow: matches!(dow, "*" | "?"),
        })
    }

    fn day_matches(&self, d: NaiveDate) -> bool {
        let dom = self.dom & (1 << d.day()) != 0;
        let dow = self.dow & (1 << d.weekday().num_days_from_sunday()) != 0;
        match (self.any_dom, self.any_dow) {
            (true, true) => true,
            (true, false) => dow,
            (false, true) => dom,
            (false, false) => dom || dow,
        }
    }

    /// `croniter(expr, after).get_next()`: menit pertama yang cocok, sesudah `after`.
    pub fn next_after(&self, after: NaiveDateTime) -> Result<NaiveDateTime> {
        let minute_start =
            |t: NaiveDateTime| t.with_second(0).and_then(|t| t.with_nanosecond(0)).unwrap_or(t);
        let mut t = minute_start(after) + Duration::minutes(1);
        let limit = after.year() + 5;
        while t.year() <= limit {
            let date = t.date();
            if self.month & (1 << date.month()) == 0 {
                let (y, m) = if date.month() == 12 {
                    (date.year() + 1, 1)
                } else {
                    (date.year(), date.month() + 1)
                };
                t = NaiveDate::from_ymd_opt(y, m, 1)
                    .and_then(|d| d.and_hms_opt(0, 0, 0))
                    .unwrap_or(t);
            } else if !self.day_matches(date) {
                t = (date + Duration::days(1)).and_hms_opt(0, 0, 0).unwrap_or(t);
            } else if self.hour & (1 << t.hour()) == 0 {
                t = minute_start(t) - Duration::minutes(i64::from(t.minute())) + Duration::hours(1);
            } else if self.minute & (1 << t.minute()) == 0 {
                t += Duration::minutes(1);
            } else {
                return Ok(t);
            }
        }
        Err(Error::validation("Cron expression never matches"))
    }
}

/// Satu field cron sebagai bitmask nilai yang diizinkan. `names[i]` bernilai `min + i`.
fn field(spec: &str, min: u32, max: u32, names: &[&str]) -> Option<u64> {
    let num = |s: &str| -> Option<u32> {
        let lower = s.to_ascii_lowercase();
        names
            .iter()
            .position(|n| *n == lower)
            .and_then(|i| u32::try_from(i).ok())
            .map(|i| i + min)
            .or_else(|| s.parse().ok())
            .filter(|v| (min..=max).contains(v))
    };
    let mut mask = 0u64;
    for part in spec.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => (range, step.parse::<u32>().ok().filter(|s| *s > 0)?),
            None => (part, 1),
        };
        let (lo, hi) = match range {
            "*" | "?" => (min, max),
            _ => match range.split_once('-') {
                Some((a, b)) => (num(a)?, num(b)?),
                None if part.contains('/') => (num(range)?, max),
                None => (num(range)?, num(range)?),
            },
        };
        if lo > hi {
            return None;
        }
        for v in (lo..=hi).step_by(step as usize) {
            mask |= 1 << v;
        }
    }
    Some(mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_stops_when_sender_is_dropped() {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        drop(tx);
        let connect = || -> Result<Box<dyn Store>> { Err(Error::Database("tidak ada database".into())) };
        let settings = SchedulerSettings::new("erp.local");
        run_loop::<BenchForwarder>(&Registry::default(), &settings, &connect, None, &rx);
        let conf = |v: i64| SiteConfig {
            values: json!({"scheduler_tick_interval": v})
                .as_object()
                .cloned()
                .unwrap_or_default(),
        };
        assert_eq!((tick_secs(&conf(60)), tick_secs(&conf(0))), (60, 240));
    }

    fn at(s: &str) -> NaiveDateTime {
        parse_datetime(s).unwrap_or_default()
    }

    fn next(expr: &str, after: &str) -> Result<String> {
        Ok(Cron::parse(expr)?
            .next_after(at(after))?
            .format("%Y-%m-%d %H:%M")
            .to_string())
    }

    #[test]
    fn cron_follows_croniter() -> Result<()> {
        assert_eq!(
            next("0 0 * * *", "2026-12-21 00:00:00")?,
            "2026-12-22 00:00",
            "selalu sesudah, bukan sama"
        );
        assert_eq!(next("0/15 * * * *", "2026-12-21 10:07:30.5")?, "2026-12-21 10:15");
        assert_eq!(next("*/4 * * * *", "2026-12-21 10:59:59")?, "2026-12-21 11:00");
        assert_eq!(next("45 0 * * *", "2026-12-21 01:00:00")?, "2026-12-22 00:45");
        assert_eq!(
            next("0 0 * * 0", "2026-12-21 08:00:00")?,
            "2026-12-27 00:00",
            "Minggu berikutnya"
        );
        assert_eq!(
            next("0 0 * * 7", "2026-12-21 08:00:00")?,
            "2026-12-27 00:00",
            "7 = Minggu"
        );
        assert_eq!(next("0 0 1 * *", "2026-12-21 08:00:00")?, "2027-01-01 00:00");
        assert_eq!(next("@yearly", "2026-12-21 08:00:00")?, "2027-01-01 00:00");
        assert_eq!(
            next("30 9 1-5 feb mon-wed", "2027-01-31 10:00:00")?,
            "2027-02-01 09:30",
            "tanggal ATAU hari"
        );
        assert_eq!(
            next("0 12 29 2 *", "2026-03-01 00:00:00")?,
            "2028-02-29 12:00",
            "tahun kabisat"
        );
        assert!(Cron::parse("61 * * * *").is_err());
        assert!(Cron::parse("* * *").is_err());
        assert!(
            Cron::parse("0 0 30 2 *")?
                .next_after(at("2026-01-01 00:00:00"))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn next_execution_like_frappe() -> Result<()> {
        let site = SchedulerSettings::new("erp.example.com");
        assert_eq!(
            maintenance_offset("erp.example.com"),
            55,
            "nilai dari Python hashlib"
        );
        let row = |frequency: &str, last: &str| {
            json!({"frequency": frequency, "cron_format": "", "last_execution": last, "creation": "2026-01-01 00:00:00"})
                .as_object()
                .cloned()
                .unwrap_or_default()
        };
        let next = |r: Row| -> Result<String> {
            Ok(next_execution(&r, &site)?.format("%Y-%m-%d %H:%M").to_string())
        };
        assert_eq!(next(row("Daily", "2026-12-21 00:00:03"))?, "2026-12-22 00:00");
        assert_eq!(
            next(row("Daily Maintenance", "2026-12-21 00:55:03"))?,
            "2026-12-22 00:55"
        );
        assert_eq!(
            next(row("Hourly Maintenance", "2026-12-21 10:55:03"))?,
            "2026-12-21 11:55"
        );
        assert_eq!(next(row("All", "2026-12-21 10:01:00"))?, "2026-12-21 10:04");
        assert_eq!(
            next(row("Weekly", ""))?,
            "2026-01-04 00:00",
            "belum pernah jalan: dari creation"
        );
        let cron = json!({"frequency": "Cron", "cron_format": "", "creation": "2026-01-01 00:00:00"});
        assert!(next_execution(cron.as_object().unwrap_or(&Row::new()), &site).is_err());
        Ok(())
    }

    #[test]
    fn bench_forwarder_command() {
        let f = BenchForwarder::new("/home/frappe/frappe-bench", "erp.example.com");
        let cmd = f.command(&["a1b2".into(), "it's \\ odd".into()]);
        assert_eq!(cmd.get_program(), "bench");
        assert_eq!(
            cmd.get_current_dir(),
            Some(std::path::Path::new("/home/frappe/frappe-bench"))
        );
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        let expr = r#"[frappe.get_doc('Scheduled Job Type', n).enqueue() for n in ["a1b2","it's \\ odd"]]"#;
        assert_eq!(args, ["--site", "erp.example.com", "execute", expr]);
    }

    #[test]
    fn bench_forwarder_reports_missing_program() {
        let mut f = BenchForwarder::new(".", "erp.example.com");
        f.program = "bench-yang-tidak-ada".into();
        assert!(f.forward(&["x".into()]).is_err());
    }

    #[test]
    fn sleeps_until_next_four_minute_mark() {
        let s = |t: &str| sleep_duration(240, at(t)).as_secs();
        assert_eq!(s("2026-12-21 10:01:30"), 150);
        assert_eq!(s("2026-12-21 10:04:00"), 240);
        assert_eq!(sleep_duration(60, at("2026-12-21 10:01:30")).as_secs(), 60);
    }
}
