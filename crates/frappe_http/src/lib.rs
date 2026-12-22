//! Server HTTP yang kompatibel dengan REST API Frappe v1 (FRM-06-001): `/api/resource/<DocType>` dan
//! `/api/v1/resource/<DocType>`. Port dari `frappe/api/v1.py`, `frappe/app.py` (`handle_exception`) dan
//! `frappe/utils/response.py` (`report_error`, `_make_logs_v1`).
//!
//! Setiap permintaan berjalan di thread blocking (`spawn_blocking`, ADR-002): koneksi dari [`Database`], user dari
//! header `Authorization` ([`auth::validate_auth`]), lalu satu transaksi untuk operasinya. Hasil dibungkus
//! `{"data": ...}`; error memakai format Frappe (`exc_type`, `_server_messages`), lihat [`error_response`].
//!
//! Hanya DocType dengan controller Rust ([`Registry::controller`]) yang dilayani; yang lain mendapat 404 sehingga
//! reverse proxy bisa meneruskannya ke Python. Belum: login dengan sesi (`sid`), `/api/method`, `/api/v2`,
//! `run_method`, `expand_links`, child table langsung, log permintaan API, dan pool koneksi (FRM-03-001).

use std::collections::BTreeMap;
use std::fmt;
use std::hash::{BuildHasher, RandomState};
use std::net::SocketAddr;
use std::sync::{Arc, Condvar, Mutex};
use std::time::SystemTime;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use frappe_core::conf::SiteConfig;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::permissions::GUEST;
use frappe_core::resource::{self, ListArgs};
use frappe_core::store::Filters;
use frappe_core::{Ctx, Error, Registry, Result, Row, Store, auth};

/// Batas ukuran body permintaan.
const MAX_BODY: usize = 10 * 1024 * 1024;

/// Sumber koneksi database: satu store untuk setiap permintaan.
pub trait Database: Send + Sync + 'static {
    /// Store untuk satu permintaan. Server yang membuka dan menutup transaksinya.
    fn connect(&self) -> Result<Box<dyn Store>>;
}

struct Inner {
    registry: Registry,
    conf: SiteConfig,
    db: Box<dyn Database>,
}

/// State server: registri app, site config (untuk `encryption_key`), dan database.
#[derive(Clone)]
pub struct App(Arc<Inner>);

impl fmt::Debug for App {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("App").finish_non_exhaustive()
    }
}

impl App {
    /// State untuk [`router`].
    pub fn new(registry: Registry, conf: SiteConfig, db: impl Database) -> App {
        App(Arc::new(Inner {
            registry,
            conf,
            db: Box::new(db),
        }))
    }
}

/// Rute `/api/resource` dan `/api/v1/resource`. Rute lain mendapat 404 `DoesNotExistError`.
pub fn router(app: App) -> Router {
    let mut router = Router::new();
    for prefix in ["/api", "/api/v1"] {
        router = router
            .route(
                &format!("{prefix}/resource/{{doctype}}"),
                get(list_docs).post(create_doc),
            )
            .route(
                &format!("{prefix}/resource/{{doctype}}/{{*name}}"),
                get(read_doc).put(update_doc).delete(delete_doc),
            );
    }
    router.fallback(not_found).with_state(app)
}

/// Menjalankan server di `listener`. Alamat peer dipakai untuk IP klien ([`auth::client_ip`]).
pub async fn serve(listener: tokio::net::TcpListener, app: App) -> std::io::Result<()> {
    let service = router(app).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, service).await
}

/// Bagian permintaan yang dipakai operasi: header auth, IP klien, `frappe.form_dict` (query dan body form), dan body.
struct Req {
    authorization: Option<String>,
    client_ip: Option<String>,
    form: BTreeMap<String, String>,
    body: Bytes,
}

fn pairs(input: &[u8]) -> impl Iterator<Item = (String, String)> + '_ {
    form_urlencoded::parse(input).map(|(k, v)| (k.into_owned(), v.into_owned()))
}

async fn read_request(request: Request) -> Result<Req> {
    let (parts, body) = request.into_parts();
    let text = |name: header::HeaderName| {
        parts
            .headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let authorization = text(header::AUTHORIZATION);
    let form_body =
        text(header::CONTENT_TYPE).is_some_and(|c| c.starts_with("application/x-www-form-urlencoded"));
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip().to_string());
    let forwarded: Vec<&str> = parts
        .headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    let client_ip = auth::client_ip(peer.as_deref(), &forwarded);
    let mut form: BTreeMap<String, String> =
        pairs(parts.uri.query().unwrap_or_default().as_bytes()).collect();
    let body = axum::body::to_bytes(body, MAX_BODY)
        .await
        .map_err(|e| Error::validation(format!("Request body cannot be read: {e}")))?;
    if form_body {
        form.extend(pairs(&body));
    }
    Ok(Req {
        authorization,
        client_ip,
        form,
        body,
    })
}

/// `get_request_form_data`: JSON di parameter `data` atau di body; bila bukan JSON, semua parameter form.
fn form_data(req: &Req) -> Result<Row> {
    let text = match req.form.get("data") {
        Some(data) => data.as_str(),
        None => std::str::from_utf8(&req.body).unwrap_or_default(),
    };
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(row)) => Ok(row),
        Ok(other) => Err(Error::validation(format!("Data must be a JSON object: {other}"))),
        Err(_) => Ok(req
            .form
            .iter()
            .map(|(k, v)| (k.clone(), Value::from(v.as_str())))
            .collect()),
    }
}

/// Operasi satu permintaan di thread blocking: koneksi, autentikasi, lalu `op` di dalam satu transaksi.
async fn run<F>(app: App, request: Request, op: F) -> Result<Value>
where
    F: FnOnce(&mut Ctx<'_>, &Req) -> Result<Value> + Send + 'static,
{
    let req = read_request(request).await?;
    let task = tokio::task::spawn_blocking(move || {
        let Inner { registry, conf, db } = &*app.0;
        let mut store = db.connect()?;
        let user = auth::validate_auth(
            &mut Ctx::new(&mut *store, registry, GUEST),
            conf,
            req.authorization.as_deref(),
            req.client_ip.as_deref(),
        )?;
        Ctx::new(&mut *store, registry, user).transaction(|ctx| op(ctx, &req))
    });
    task.await
        .map_err(|e| Error::Database(format!("request task failed: {e}")))?
}

fn json_response(status: StatusCode, body: &Value) -> Response {
    let bytes = serde_json::to_vec(body).unwrap_or_default();
    let content_type = [(header::CONTENT_TYPE, HeaderValue::from_static("application/json"))];
    (status, content_type, bytes).into_response()
}

fn respond(status: StatusCode, result: Result<Value>) -> Response {
    match result {
        Ok(data) => json_response(status, &json!({ "data": data })),
        Err(e) => error_response(&e),
    }
}

/// `frappe.generate_hash()`: 10 karakter heksadesimal acak.
fn exc_id() -> String {
    let hash = RandomState::new().hash_one(SystemTime::now());
    format!("{hash:016x}").chars().take(10).collect()
}

/// Error dalam format `report_error` Frappe v1: status HTTP `http_status_code`, `exc_type` nama exception, dan
/// `_server_messages` berisi pesan `frappe.throw` (daftar JSON berisi teks JSON). Error tanpa pesan dan error
/// server (5xx) hanya mengirim `exc_type`; traceback (`exception`, `exc`) tidak pernah dikirim.
pub fn error_response(err: &Error) -> Response {
    let status = StatusCode::from_u16(err.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let message = match err {
        Error::PermissionDenied(message) => message.clone(),
        _ if status.is_server_error() => {
            tracing::error!(error = %err, "API request failed");
            String::new()
        }
        _ => err.to_string(),
    };
    let mut body = json!({ "exc_type": err.kind() });
    if !message.is_empty() {
        let log = json!({"message": message, "title": "Message", "indicator": "red", "raise_exception": 1,
            "__frappe_exc_id": exc_id()});
        body["_server_messages"] = Value::from(json!([log.to_string()]).to_string());
    }
    json_response(status, &body)
}

async fn not_found() -> Response {
    json_response(StatusCode::NOT_FOUND, &json!({ "exc_type": "DoesNotExistError" }))
}

/// `GET /api/resource/<doctype>` (`document_list`).
async fn list_docs(State(app): State<App>, Path(doctype): Path<String>, request: Request) -> Response {
    let result = run(app, request, move |ctx, req| {
        let args = ListArgs::from_form(&doctype, &req.form)?;
        Ok(Value::Array(resource::list_docs(ctx, &doctype, &args)?))
    });
    respond(StatusCode::OK, result.await)
}

/// `POST /api/resource/<doctype>` (`create_doc`).
async fn create_doc(State(app): State<App>, Path(doctype): Path<String>, request: Request) -> Response {
    let result = run(app, request, move |ctx, req| {
        Ok(Value::Object(resource::create_doc(
            ctx,
            &doctype,
            form_data(req)?,
        )?))
    });
    respond(StatusCode::OK, result.await)
}

/// `GET /api/resource/<doctype>/<name>` (`read_doc`).
async fn read_doc(
    State(app): State<App>,
    Path((doctype, name)): Path<(String, String)>,
    request: Request,
) -> Response {
    let result = run(app, request, move |ctx, _| {
        Ok(Value::Object(resource::read_doc(ctx, &doctype, &name)?))
    });
    respond(StatusCode::OK, result.await)
}

/// `PUT /api/resource/<doctype>/<name>` (`update_doc`).
async fn update_doc(
    State(app): State<App>,
    Path((doctype, name)): Path<(String, String)>,
    request: Request,
) -> Response {
    let result = run(app, request, move |ctx, req| {
        Ok(Value::Object(resource::update_doc(
            ctx,
            &doctype,
            &name,
            form_data(req)?,
        )?))
    });
    respond(StatusCode::OK, result.await)
}

/// `DELETE /api/resource/<doctype>/<name>` (`delete_doc`): status 202 dan `"ok"`.
async fn delete_doc(
    State(app): State<App>,
    Path((doctype, name)): Path<(String, String)>,
    request: Request,
) -> Response {
    let result = run(app, request, move |ctx, _| {
        resource::delete_doc(ctx, &doctype, &name)?;
        Ok(Value::from("ok"))
    });
    respond(StatusCode::ACCEPTED, result.await)
}

type Slot = (Mutex<Option<Box<dyn Store>>>, Condvar);

/// Satu store yang dipakai bergantian oleh semua permintaan, untuk tes dan pengembangan. Permintaan menunggu sampai
/// store dikembalikan, jadi transaksi tidak pernah bercampur. Untuk produksi dibutuhkan pool koneksi (FRM-03-001).
///
/// Untuk `PgStore`: buat, ubah, dan buang store (salinan terakhir `SharedStore` dan [`App`]) di luar
/// thread async. Driver `postgres` sinkron panik bila dipakai atau di-drop di dalam runtime tokio.
#[derive(Clone)]
pub struct SharedStore(Arc<Slot>);

impl fmt::Debug for SharedStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedStore").finish_non_exhaustive()
    }
}

impl SharedStore {
    /// Membungkus `store`.
    pub fn new(store: Box<dyn Store>) -> SharedStore {
        SharedStore(Arc::new((Mutex::new(Some(store)), Condvar::new())))
    }
}

fn poisoned() -> Error {
    Error::Database("shared store is unavailable after a panic".into())
}

impl Database for SharedStore {
    /// Meminjam store; menunggu bila sedang dipinjam. Store kembali saat hasilnya di-drop.
    fn connect(&self) -> Result<Box<dyn Store>> {
        let (slot, returned) = &*self.0;
        let mut guard = slot.lock().map_err(|_| poisoned())?;
        loop {
            if let Some(store) = guard.take() {
                return Ok(Box::new(Lease {
                    store: Some(store),
                    home: self.clone(),
                }));
            }
            guard = returned.wait(guard).map_err(|_| poisoned())?;
        }
    }
}

/// Store yang dipinjam dari [`SharedStore`].
struct Lease {
    store: Option<Box<dyn Store>>,
    home: SharedStore,
}

impl Lease {
    fn inner(&mut self) -> Result<&mut Box<dyn Store>> {
        self.store.as_mut().ok_or_else(poisoned)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let (slot, returned) = &*self.home.0;
        if let (Some(store), Ok(mut guard)) = (self.store.take(), slot.lock()) {
            *guard = Some(store);
            returned.notify_one();
        }
    }
}

impl Store for Lease {
    fn begin(&mut self) -> Result<()> {
        self.inner()?.begin()
    }
    fn commit(&mut self) -> Result<()> {
        self.inner()?.commit()
    }
    fn rollback(&mut self) -> Result<()> {
        self.inner()?.rollback()
    }
    fn find(&mut self, doctype: &str, filters: Filters<'_>) -> Result<Vec<Row>> {
        self.inner()?.find(doctype, filters)
    }
    fn insert(&mut self, doctype: &str, row: Row) -> Result<()> {
        self.inner()?.insert(doctype, row)
    }
    fn update(&mut self, doctype: &str, row: Row) -> Result<()> {
        self.inner()?.update(doctype, row)
    }
    fn delete(&mut self, doctype: &str, filters: Filters<'_>) -> Result<usize> {
        self.inner()?.delete(doctype, filters)
    }
    fn next_series(&mut self, key: &str) -> Result<u64> {
        self.inner()?.next_series(key)
    }
    fn singles(&mut self, doctype: &str) -> Result<Row> {
        self.inner()?.singles(doctype)
    }
    fn set_singles(&mut self, doctype: &str, values: &Row, replace: bool) -> Result<()> {
        self.inner()?.set_singles(doctype, values, replace)
    }
    fn encrypted_password(&mut self, doctype: &str, name: &str, fieldname: &str) -> Result<Option<String>> {
        self.inner()?.encrypted_password(doctype, name, fieldname)
    }
    fn set_encrypted_password(
        &mut self,
        doctype: &str,
        name: &str,
        fieldname: &str,
        value: &str,
    ) -> Result<()> {
        self.inner()?
            .set_encrypted_password(doctype, name, fieldname, value)
    }
}
