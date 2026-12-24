//! Konteks satu operasi ([`Ctx`]) dan registri app ([`Registry`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use frappe_meta::DocType;
use frappe_meta::chrono::{DateTime, Duration, NaiveDateTime};
use frappe_meta::serde_json::{Map, Value};

use crate::document::{Controller, DocEvent, DocEventHandler};
use crate::method::{DocMethod, Method};
use crate::num::NumberSettings;
use crate::permissions::{DocHook, PermissionSettings, QueryHook};
use crate::queue::QueueJob;
use crate::report::Report;
use crate::resource::Resource;
use crate::scheduler::{Frequency, Job, ScheduledJob};
use crate::search::SearchQuery;
use crate::store::{Row, Store};
use crate::{Error, Result};

/// Parser variabel naming series dari app (hook `naming_series_variables`), mis. `FY` atau `ABBR` di ERPNext.
pub type NamingVar = fn(&mut Ctx<'_>, &Row, &str) -> Result<String>;

/// Registri app: metadata DocType dan hook yang didaftarkan modul. Dibangun sekali saat startup.
#[derive(Debug, Default, Clone)]
pub struct Registry {
    doctypes: HashMap<String, Arc<DocType>>,
    naming_vars: HashMap<String, NamingVar>,
    doc_hooks: HashMap<String, Vec<DocHook>>,
    query_hooks: HashMap<String, Vec<QueryHook>>,
    jobs: Vec<ScheduledJob>,
    resources: HashMap<String, Resource>,
    methods: HashMap<String, Method>,
    queries: HashMap<String, SearchQuery>,
    queue_jobs: HashMap<String, QueueJob>,
    reports: HashMap<String, Report>,
    standard_queries: HashMap<String, String>,
    website_user_check: HashSet<String>,
    doc_events: HashMap<(String, DocEvent), Vec<DocEventHandler>>,
    ignore_links_on_delete: HashSet<String>,
    doc_methods: HashMap<(String, String), DocMethod>,
}

impl Registry {
    /// Mendaftarkan DocType dari teks JSON (mis. `erp_quality::DOCTYPE_JSON`).
    pub fn load_json(&mut self, json: &[&str]) -> Result<&mut Self> {
        for text in json {
            self.add(DocType::from_json(text)?);
        }
        Ok(self)
    }

    /// Method controller yang di-`@frappe.whitelist()`: dipanggil dari form lewat `run_doc_method`
    /// ([`crate::method::DocMethod`]).
    pub fn doc_method(&mut self, doctype: &str, name: &str, method: DocMethod) -> &mut Self {
        self.doc_methods
            .insert((doctype.to_string(), name.to_string()), method);
        self
    }

    /// Method dokumen `name` milik `doctype`, bila didaftarkan.
    pub fn doc_method_for(&self, doctype: &str, name: &str) -> Option<&DocMethod> {
        self.doc_methods.get(&(doctype.to_string(), name.to_string()))
    }

    /// Mendaftarkan atau mengganti satu DocType.
    pub fn add(&mut self, dt: DocType) -> &mut Self {
        self.doctypes.insert(dt.name.clone(), Arc::new(dt));
        self
    }

    /// Metadata DocType; [`Error::NotFound`] bila belum didaftarkan.
    pub fn get(&self, doctype: &str) -> Result<&DocType> {
        self.doctypes
            .get(doctype)
            .map(Arc::as_ref)
            .ok_or_else(|| Error::not_found("DocType", doctype))
    }

    /// DocType sudah didaftarkan.
    pub fn has(&self, doctype: &str) -> bool {
        self.doctypes.contains_key(doctype)
    }

    /// Mendaftarkan controller `T` untuk CRUD generik ([`crate::resource`], `/api/resource/<DocType>`).
    pub fn controller<T: Controller>(&mut self) -> &mut Self {
        self.resources.insert(T::DOCTYPE.to_string(), Resource::of::<T>());
        self
    }

    /// Fungsi CRUD generik untuk `doctype`, bila controller-nya didaftarkan.
    pub fn resource(&self, doctype: &str) -> Option<&Resource> {
        self.resources.get(doctype)
    }

    /// `@frappe.whitelist`: fungsi `path` (path Python lengkap, mis. `erpnext.x.y.add_node`) bisa dipanggil lewat
    /// `/api/method/<path>` ([`crate::method::execute`]).
    pub fn whitelist(&mut self, path: &str, method: Method) -> &mut Self {
        self.methods.insert(path.to_string(), method);
        self
    }

    /// Fungsi whitelist `path`.
    pub fn method(&self, path: &str) -> Option<&Method> {
        self.methods.get(path)
    }

    /// Hook `enforce_website_user_check` app: Website User hanya boleh memanggil fungsi `allow_guest` atau
    /// `allow_website_user` milik app itu. ERPNext memakainya.
    pub fn enforce_website_user_check(&mut self, app: &str) -> &mut Self {
        self.website_user_check.insert(app.to_string());
        self
    }

    /// App memakai `enforce_website_user_check`.
    pub fn enforces_website_user_check(&self, app: &str) -> bool {
        self.website_user_check.contains(app)
    }

    /// Semua DocType terdaftar (urutan tidak tetap).
    pub fn doctypes(&self) -> impl Iterator<Item = &DocType> {
        self.doctypes.values().map(Arc::as_ref)
    }

    /// Mendaftarkan parser variabel naming series, mis. `registry.naming_var("FY", fiscal_year)`.
    pub fn naming_var(&mut self, variable: &str, parser: NamingVar) -> &mut Self {
        self.naming_vars.insert(variable.to_string(), parser);
        self
    }

    pub(crate) fn naming_var_for(&self, variable: &str) -> Option<NamingVar> {
        self.naming_vars.get(variable).copied()
    }

    /// Hook `has_permission` untuk `doctype` (`"*"` = semua DocType). Hook hanya bisa menolak.
    pub fn has_permission_hook(&mut self, doctype: &str, hook: DocHook) -> &mut Self {
        self.doc_hooks.entry(doctype.to_string()).or_default().push(hook);
        self
    }

    /// Hook `permission_query_conditions` untuk `doctype` (`"*"` = semua DocType): baris mana yang tampil di list.
    pub fn permission_query_hook(&mut self, doctype: &str, hook: QueryHook) -> &mut Self {
        self.query_hooks
            .entry(doctype.to_string())
            .or_default()
            .push(hook);
        self
    }

    /// Hook `doc_events` app: `handler` dijalankan setelah method controller untuk `event` pada `doctype`
    /// (`"*"` = semua DocType). Urutan seperti Frappe: handler DocType itu dulu, lalu `"*"`, sesuai urutan daftar.
    pub fn doc_event(&mut self, doctype: &str, event: DocEvent, handler: DocEventHandler) -> &mut Self {
        self.doc_events
            .entry((doctype.to_string(), event))
            .or_default()
            .push(handler);
        self
    }

    pub(crate) fn doc_events_for(&self, doctype: &str, event: DocEvent) -> Vec<DocEventHandler> {
        [doctype, "*"]
            .iter()
            .filter_map(|k| self.doc_events.get(&((*k).to_string(), event)))
            .flatten()
            .copied()
            .collect()
    }

    /// Hook `ignore_links_on_delete` app: rujukan dari `doctype` tidak menghalangi hapus. Bawaan Frappe
    /// ([`crate::links::IGNORE_LINKS_ON_DELETE`]) selalu berlaku.
    pub fn ignore_links_on_delete(&mut self, doctype: &str) -> &mut Self {
        self.ignore_links_on_delete.insert(doctype.to_string());
        self
    }

    pub(crate) fn ignores_links_on_delete(&self, doctype: &str) -> bool {
        crate::links::IGNORE_LINKS_ON_DELETE.contains(&doctype)
            || self.ignore_links_on_delete.contains(doctype)
    }

    /// Query pencarian Link kustom (`search_link(query=path)`), path Python lengkap.
    pub fn search_query(&mut self, path: &str, query: SearchQuery) -> &mut Self {
        self.queries.insert(path.to_string(), query);
        self
    }

    /// Hook `standard_queries`: query bawaan untuk mencari `doctype`.
    pub fn standard_query(&mut self, doctype: &str, path: &str) -> &mut Self {
        self.standard_queries
            .insert(doctype.to_string(), path.to_string());
        self
    }

    pub(crate) fn query_function(&self, path: &str) -> Option<SearchQuery> {
        self.queries.get(path).copied()
    }

    pub(crate) fn standard_query_for(&self, doctype: &str) -> Option<SearchQuery> {
        self.query_function(self.standard_queries.get(doctype)?)
    }

    /// Job yang bisa diantrikan ([`crate::queue::enqueue`]), path Python lengkap.
    pub fn job(&mut self, method: &str, job: QueueJob) -> &mut Self {
        self.queue_jobs.insert(method.to_string(), job);
        self
    }

    pub(crate) fn queue_job(&self, method: &str) -> Option<QueueJob> {
        self.queue_jobs.get(method).copied()
    }

    /// Mendaftarkan Script Report ([`crate::report`]).
    pub fn report(&mut self, report: Report) -> &mut Self {
        self.reports.insert(report.name.to_string(), report);
        self
    }

    pub(crate) fn report_for(&self, name: &str) -> Option<Report> {
        self.reports.get(name).copied()
    }

    /// Job terjadwal (`scheduler_events`). `method` = nama method Python yang digantikan, agar baris
    /// `Scheduled Job Type`-nya sama dengan Frappe. Mendaftarkan method yang sama lagi mengganti yang lama.
    pub fn scheduler_event(&mut self, frequency: Frequency, method: &str, job: Job) -> &mut Self {
        self.jobs.retain(|j| j.method != method);
        self.jobs.push(ScheduledJob {
            method: method.to_string(),
            frequency,
            job,
        });
        self
    }

    /// Job terjadwal yang terdaftar.
    pub fn scheduled_jobs(&self) -> &[ScheduledJob] {
        &self.jobs
    }

    pub(crate) fn doc_hooks_for(&self, doctype: &str) -> Vec<DocHook> {
        hooks_for(&self.doc_hooks, doctype)
    }

    pub(crate) fn query_hooks_for(&self, doctype: &str) -> Vec<QueryHook> {
        hooks_for(&self.query_hooks, doctype)
    }
}

fn hooks_for<H: Copy>(hooks: &HashMap<String, Vec<H>>, doctype: &str) -> Vec<H> {
    [doctype, "*"]
        .iter()
        .filter_map(|k| hooks.get(*k))
        .flatten()
        .copied()
        .collect()
}

/// Waktu sistem dalam UTC.
pub fn system_now() -> NaiveDateTime {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = i64::try_from(d.as_secs()).unwrap_or(i64::MAX);
    DateTime::from_timestamp(secs, d.subsec_nanos())
        .map(|t| t.naive_utc())
        .unwrap_or_default()
}

/// Jumlah ulang maksimum [`Ctx::transaction_with_retry`] (`retry < 5` di `execute_job`).
pub const TRANSACTION_RETRIES: u32 = 5;

/// Aksi setelah commit atau rollback.
type Callback = Box<dyn FnOnce()>;

/// Konteks satu operasi: database, metadata, pengguna, dan setting. Setara `frappe.local` di Python,
/// tetapi diteruskan secara eksplisit.
pub struct Ctx<'a> {
    /// Penyimpanan (database).
    pub store: &'a mut dyn Store,
    /// Metadata dan hook app.
    pub registry: &'a Registry,
    /// Pengguna sesi (`frappe.session.user`).
    pub user: String,
    /// Setting angka sistem.
    pub numbers: NumberSettings,
    /// `System Settings.number_format` (kosong = `#,###.##`), untuk tampilan.
    pub number_format: String,
    /// Sumber waktu UTC; ganti di tes agar hasil deterministik.
    pub clock: fn() -> NaiveDateTime,
    /// Selisih zona waktu site dari UTC dalam detik (`System Settings.time_zone`); Asia/Jakarta = 25200.
    pub utc_offset_secs: i64,
    /// Flag `doc.flags.ignore_*` yang berlaku untuk operasi ini.
    pub flags: Flags,
    /// Setting permission dari `System Settings`.
    pub permission: PermissionSettings,
    /// Versi database dokumen yang sedang disimpan, per `(doctype, name)` (`_doc_before_save`).
    pub(crate) before_save: HashMap<(String, String), Row>,
    /// `frappe.flags.commit`: transaksi permintaan disimpan walau metodenya GET ([`Ctx::transaction_with`]).
    pub commit: bool,
    /// Jeda sebelum mengulang transaksi ([`Ctx::transaction_with_retry`]); ganti di tes agar tidak menunggu.
    pub sleep: fn(std::time::Duration),
    /// Folder site (`frappe-bench/sites/<site>`), untuk penyimpanan file.
    pub site_path: Option<std::path::PathBuf>,
    /// `frappe.local.message_log`: pesan [`Ctx::msgprint`] yang belum dikirim.
    pub messages: Vec<Message>,
    /// `frappe.response.docs`: dokumen yang dikembalikan `run_doc_method`.
    pub response_docs: Vec<Value>,
    /// `frappe.request.method` permintaan yang sedang dijalankan [`crate::method::execute`].
    pub request_method: Option<String>,
    after_commit: Vec<Callback>,
    after_rollback: Vec<Callback>,
    depth: u32,
    rollback_only: bool,
}

/// Satu `frappe.msgprint`: dikirim ke pengguna lewat `_server_messages` respons.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// Isi pesan (boleh HTML buatan server).
    pub message: String,
    /// Judul dialog; bawaan "Message".
    pub title: String,
    /// Warna penanda, mis. `orange`.
    pub indicator: Option<&'static str>,
}

impl Message {
    /// Bentuk satu elemen `_server_messages`.
    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("message".into(), Value::from(self.message.as_str()));
        out.insert("title".into(), Value::from(self.title.as_str()));
        if let Some(indicator) = self.indicator {
            out.insert("indicator".into(), Value::from(indicator));
        }
        Value::Object(out)
    }
}

/// Flag untuk melewati validasi tertentu, seperti `doc.flags` di Frappe (dipakai data import dan tes).
#[derive(Debug, Clone, Copy, Default)]
pub struct Flags {
    /// `ignore_links`: Link tidak dicek.
    pub ignore_links: bool,
    /// `ignore_mandatory`: field wajib tidak dicek.
    pub ignore_mandatory: bool,
    /// `ignore_validate`: hook `validate`/`before_*` controller tidak dijalankan.
    pub ignore_validate: bool,
    /// `ignore_user_permissions`: User Permission tidak membatasi (dipakai pencarian Link).
    pub ignore_user_permissions: bool,
    /// `ignore_permissions`: permission pengguna tidak dicek. Berlaku juga untuk simpan bertingkat di hook.
    pub ignore_permissions: bool,
}

impl std::fmt::Debug for Ctx<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ctx")
            .field("user", &self.user)
            .field("depth", &self.depth)
            .finish_non_exhaustive()
    }
}

impl<'a> Ctx<'a> {
    /// `frappe.msgprint(message)`: pesan untuk pengguna, dikirim bersama respons.
    pub fn msgprint(&mut self, message: impl Into<String>) {
        self.msgprint_with(message, "Message", None);
    }

    /// [`Ctx::msgprint`] dengan judul dan warna penanda.
    pub fn msgprint_with(
        &mut self,
        message: impl Into<String>,
        title: impl Into<String>,
        indicator: Option<&'static str>,
    ) {
        self.messages.push(Message {
            message: message.into(),
            title: title.into(),
            indicator,
        });
    }

    /// Konteks baru untuk `user`.
    pub fn new(store: &'a mut dyn Store, registry: &'a Registry, user: impl Into<String>) -> Self {
        Ctx {
            store,
            registry,
            user: user.into(),
            numbers: NumberSettings::default(),
            number_format: String::new(),
            clock: system_now,
            utc_offset_secs: 0,
            flags: Flags::default(),
            permission: PermissionSettings::default(),
            before_save: HashMap::new(),
            commit: false,
            sleep: std::thread::sleep,
            site_path: None,
            messages: Vec::new(),
            response_docs: Vec::new(),
            request_method: None,
            after_commit: Vec::new(),
            after_rollback: Vec::new(),
            depth: 0,
            rollback_only: false,
        }
    }

    /// Waktu sekarang di zona waktu site (`frappe.utils.now_datetime()`).
    pub fn now(&self) -> NaiveDateTime {
        (self.clock)() + Duration::seconds(self.utc_offset_secs)
    }

    /// Metadata DocType.
    pub fn doctype(&self, doctype: &str) -> Result<&'a DocType> {
        self.registry.get(doctype)
    }

    /// Menjalankan `f` dengan flag yang diubah `set`, lalu memulihkan flag semula, mis. setara
    /// `doc.insert(ignore_permissions=True)`: `ctx.with_flags(|f| f.ignore_permissions = true, |ctx| insert(ctx, &mut d))`.
    pub fn with_flags<R>(
        &mut self,
        set: impl FnOnce(&mut Flags),
        f: impl FnOnce(&mut Self) -> Result<R>,
    ) -> Result<R> {
        let saved = self.flags;
        set(&mut self.flags);
        let out = f(self);
        self.flags = saved;
        out
    }

    /// Menjalankan `f` dalam satu transaksi. Panggilan bertingkat memakai transaksi terluar, sehingga error
    /// di hook mana pun membatalkan seluruh operasi.
    pub fn transaction<R>(&mut self, f: impl FnOnce(&mut Self) -> Result<R>) -> Result<R> {
        self.transaction_with(true, f)
    }

    /// Transaksi terluar yang sedang berjalan dibatalkan walau berhasil (juga untuk metode POST), untuk uji coba
    /// tanpa jejak seperti pratinjau ledger. Panggil di dalam [`Ctx::transaction`]; semua tulisan permintaan itu
    /// ikut batal.
    pub fn rollback_only(&mut self) {
        self.rollback_only = true;
    }

    /// `frappe.db.after_commit.add`: dijalankan setelah transaksi terluar disimpan.
    pub fn after_commit(&mut self, callback: impl FnOnce() + 'static) {
        self.after_commit.push(Box::new(callback));
    }

    /// `frappe.db.after_rollback.add`: dijalankan bila transaksi terluar dibatalkan.
    pub fn after_rollback(&mut self, callback: impl FnOnce() + 'static) {
        self.after_rollback.push(Box::new(callback));
    }

    /// [`Ctx::transaction`] yang diulang bila database membatalkannya karena deadlock atau lock timeout
    /// ([`Error::is_retryable`]), seperti `execute_job` di `frappe/utils/background_jobs.py`: rollback, tunggu
    /// `retry + 1` detik, paling banyak [`TRANSACTION_RETRIES`] kali ulang. Di dalam transaksi lain tidak diulang
    /// (transaksi terluar sudah batal), error diteruskan ke pemanggil.
    pub fn transaction_with_retry<R>(&mut self, mut f: impl FnMut(&mut Self) -> Result<R>) -> Result<R> {
        let mut retry = 0;
        loop {
            match self.transaction(&mut f) {
                Err(e) if self.depth == 0 && retry < TRANSACTION_RETRIES && e.is_retryable() => {
                    tracing::warn!(retry, error = %e, "transaksi diulang");
                    (self.sleep)(std::time::Duration::from_secs(u64::from(retry) + 1));
                    retry += 1;
                }
                out => return out,
            }
        }
    }

    /// Transaksi satu permintaan (`sync_database`): hasil yang berhasil disimpan bila `commit` (metode HTTP POST,
    /// PUT, DELETE, PATCH) atau [`Ctx::commit`] benar, selain itu dibatalkan. Error selalu dibatalkan. Di dalam
    /// transaksi lain, transaksi terluar yang menentukan.
    pub fn transaction_with<R>(&mut self, commit: bool, f: impl FnOnce(&mut Self) -> Result<R>) -> Result<R> {
        if self.depth == 0 {
            self.store.begin()?;
        }
        self.depth += 1;
        let out = f(self);
        self.depth -= 1;
        if self.depth == 0 {
            let callbacks = match &out {
                Ok(_) if !self.rollback_only && (commit || self.commit) => {
                    self.store.commit()?;
                    self.after_rollback.clear();
                    std::mem::take(&mut self.after_commit)
                }
                _ => {
                    self.store.rollback()?;
                    self.after_commit.clear();
                    std::mem::take(&mut self.after_rollback)
                }
            };
            self.rollback_only = false;
            for callback in callbacks {
                callback();
            }
        }
        out
    }
}
