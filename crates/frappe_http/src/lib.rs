//! Server HTTP yang kompatibel dengan REST API Frappe v1: `/api/resource/<DocType>` (FRM-06-001) dan
//! `/api/method/<path>` (FRM-06-002), juga di bawah `/api/v1`. Port dari `frappe/api/v1.py`, `frappe/app.py`
//! (`make_form_dict`, `sync_database`, `handle_exception`) dan `frappe/utils/response.py` (`report_error`).
//!
//! Setiap permintaan berjalan di thread blocking (`spawn_blocking`, ADR-002): koneksi dari [`Database`], user dari
//! header `Authorization` ([`auth::validate_auth`]), lalu satu transaksi untuk operasinya. Transaksi disimpan hanya
//! untuk POST, PUT, DELETE, dan PATCH (atau bila `ctx.commit`); permintaan GET dibatalkan seperti di Frappe. Resource
//! menjawab `{"data": ...}`, method `{"message": ...}`; error memakai format Frappe (`exc_type`,
//! `_server_messages`), lihat [`error_response`].
//!
//! Hanya DocType dengan controller Rust ([`Registry::controller`]) dan fungsi yang didaftarkan
//! ([`Registry::whitelist`]) yang dilayani. Sisanya mendapat 404, atau diteruskan ke server Python bila app dibuat
//! dengan [`App::with_upstream`]. Setting site (zona waktu, angka) dibaca dari System Settings setiap permintaan
//! ([`site::apply_system_settings`]). Belum: login dengan sesi (`sid`), `/api/v2`, `run_method`, `expand_links`,
//! child table langsung, body `multipart/form-data`, log permintaan API, dan pool koneksi (FRM-03-001).

mod proxy;

use std::fmt;
use std::hash::{BuildHasher, RandomState};
use std::net::SocketAddr;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use frappe_core::conf::SiteConfig;
use frappe_core::meta::serde_json::{self, Map, Value, json};
use frappe_core::permissions::GUEST;
use frappe_core::query::StoreQuery;
use frappe_core::resource::{self, ListArgs};
use frappe_core::session::{self, Client, LoginTracker};
use frappe_core::store::{Filters, SessionRow};
use frappe_core::{Ctx, Error, Message, Registry, Result, Row, Store, auth, custom, method, site};
use proxy::Proxy;

/// Batas ukuran body permintaan.
const MAX_BODY: usize = 10 * 1024 * 1024;

const LOGGED_USER: &str = "frappe.auth.get_logged_user";

/// Sumber koneksi database: satu store untuk setiap permintaan.
pub trait Database: Send + Sync + 'static {
    /// Store untuk satu permintaan. Server yang membuka dan menutup transaksinya.
    fn connect(&self) -> Result<Box<dyn Store>>;
}

struct Inner {
    registry: Registry,
    conf: SiteConfig,
    db: Box<dyn Database>,
    proxy: Option<Proxy>,
    logins: LoginTracker,
    /// Registri dengan Custom Field dan Property Setter, dipakai ulang antarpermintaan.
    custom: custom::Cache,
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
            proxy: None,
            logins: LoginTracker::default(),
            custom: custom::Cache::default(),
        }))
    }

    /// Seperti [`App::new`], tetapi DocType tanpa controller Rust, fungsi yang tidak didaftarkan, dan rute lain
    /// diteruskan ke server Python di `upstream` (`http://host:port`).
    pub fn with_upstream(
        registry: Registry,
        conf: SiteConfig,
        db: impl Database,
        upstream: &Uri,
    ) -> Result<App> {
        Ok(App(Arc::new(Inner {
            registry,
            conf,
            db: Box::new(db),
            proxy: Some(Proxy::new(upstream)?),
            logins: LoginTracker::default(),
            custom: custom::Cache::default(),
        })))
    }

    /// Registri app.
    pub fn registry(&self) -> &Registry {
        &self.0.registry
    }

    /// Site config.
    pub fn conf(&self) -> &SiteConfig {
        &self.0.conf
    }

    /// Sumber koneksi database.
    pub fn database(&self) -> &dyn Database {
        &*self.0.db
    }

    /// Proxy ke Python bila DocType tidak dilayani Rust.
    fn unported_doctype(&self, doctype: &str) -> Option<&Proxy> {
        self.0
            .proxy
            .as_ref()
            .filter(|_| self.0.registry.resource(doctype).is_none())
    }
}

/// Rute `/api/resource` dan `/api/method`, juga di bawah `/api/v1`. Rute lain (termasuk `run_method` lewat
/// `POST /api/resource/<doctype>/<name>`) mendapat 404 `DoesNotExistError` atau diteruskan ke Python.
pub fn router(app: App) -> Router {
    let mut router = Router::new();
    for prefix in ["/api", "/api/v1"] {
        router = router
            .route(&format!("{prefix}/method/{{*method}}"), any(call_method))
            .route(
                &format!("{prefix}/resource/{{doctype}}"),
                get(list_docs).post(create_doc),
            )
            .route(
                &format!("{prefix}/resource/{{doctype}}/{{*name}}"),
                get(read_doc).put(update_doc).delete(delete_doc).post(fallback),
            );
    }
    router.fallback(fallback).with_state(app)
}

/// Menjalankan server di `listener`. Alamat peer dipakai untuk IP klien ([`auth::client_ip`]).
pub async fn serve(listener: tokio::net::TcpListener, app: App) -> std::io::Result<()> {
    let service = router(app).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, service).await
}

/// Seperti [`serve`], tetapi berhenti menerima koneksi saat `signal` selesai, lalu menunggu permintaan yang sedang
/// berjalan.
pub async fn serve_with_shutdown(
    listener: tokio::net::TcpListener,
    app: App,
    signal: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let service = router(app).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, service)
        .with_graceful_shutdown(signal)
        .await
}

/// Bagian permintaan yang dipakai operasi: metode HTTP, header auth, IP klien, `frappe.form_dict`, dan body.
struct Req {
    method: String,
    authorization: Option<String>,
    client_ip: Option<String>,
    form: Row,
    body: Bytes,
    headers: axum::http::HeaderMap,
}

impl Req {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    fn cookie(&self, name: &str) -> Option<&str> {
        self.headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v)
    }

    fn client(&self) -> Client<'_> {
        Client {
            ip: self.client_ip.as_deref(),
            user_agent: self.header("user-agent"),
        }
    }

    fn unsafe_method(&self) -> bool {
        matches!(self.method.as_str(), "POST" | "PUT" | "DELETE" | "PATCH")
    }
}

/// Parameter `a=1&b=2` sebagai teks. Untuk nama yang berulang dipakai nilai pertama (`dict.update(MultiDict)`).
fn first_values(input: &[u8]) -> Row {
    let mut out = Row::new();
    for (key, value) in form_urlencoded::parse(input) {
        if !out.contains_key(&*key) {
            out.insert(key.into_owned(), Value::from(value.into_owned()));
        }
    }
    out
}

/// `make_form_dict`: body JSON bila ada (objek; daftar menjadi `data`), selain itu parameter query lalu body form.
/// Parameter `_` (anti-cache jQuery) dibuang.
fn make_form_dict(query: &str, body: &[u8], json: bool, form_body: bool) -> Result<Row> {
    let mut form = Row::new();
    if json && !body.is_empty() {
        match serde_json::from_slice::<Value>(body) {
            Ok(Value::Object(map)) => form = map,
            Ok(list @ Value::Array(_)) => {
                form.insert("data".into(), list);
            }
            Ok(_) => return Err(Error::validation("Invalid request arguments")),
            Err(_) => return Err(Error::validation_kind("DataError", "Invalid request body")),
        }
    } else {
        form.extend(first_values(query.as_bytes()));
        if form_body {
            form.extend(first_values(body));
        }
    }
    form.remove("_");
    Ok(form)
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
    let body = axum::body::to_bytes(body, MAX_BODY)
        .await
        .map_err(|e| Error::validation(format!("Request body cannot be read: {e}")))?;
    let form = form_of(&parts, &body)?;
    Ok(Req {
        method: parts.method.as_str().to_string(),
        authorization,
        client_ip,
        form,
        body,
        headers: parts.headers,
    })
}

/// [`make_form_dict`] sesuai `Content-Type` permintaan.
fn form_of(parts: &axum::http::request::Parts, body: &[u8]) -> Result<Row> {
    let content_type = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    // `request.is_json` werkzeug
    let json = mime == "application/json" || (mime.starts_with("application/") && mime.ends_with("+json"));
    let query = parts.uri.query().unwrap_or_default();
    make_form_dict(query, body, json, mime == "application/x-www-form-urlencoded")
}

/// `get_request_form_data`: `form_dict.data` atau body, diurai sebagai JSON; bila bukan JSON, seluruh `form_dict`.
fn form_data(req: &Req) -> Result<Row> {
    let data = match req.form.get("data") {
        None | Some(Value::Null) => Value::from(String::from_utf8_lossy(&req.body).into_owned()),
        Some(data) => data.clone(),
    };
    let data = match data {
        Value::String(text) => match serde_json::from_str::<Value>(&text) {
            Ok(parsed) => parsed,
            Err(_) => return Ok(req.form.clone()),
        },
        other => other,
    };
    match data {
        Value::Object(row) => Ok(row),
        other => Err(Error::validation(format!("Data must be a JSON object: {other}"))),
    }
}

/// Host dan port dari `Origin`/`Host`, dengan port bawaan skema.
fn authority(url: &str, default_port: Option<u16>) -> Option<(String, Option<u16>)> {
    let uri: Uri = url.parse().ok()?;
    let host = uri.host()?.to_ascii_lowercase();
    let port = uri.port_u16().or(match uri.scheme_str() {
        Some("http") => Some(80),
        Some("https") => Some(443),
        _ => default_port,
    });
    Some((host, port))
}

/// `is_from_other_origin`: browser menandai permintaan dari halaman asal lain.
fn from_other_origin(req: &Req) -> bool {
    if let Some(site) = req.header("sec-fetch-site").filter(|s| !s.is_empty()) {
        return !matches!(site, "same-origin" | "none");
    }
    let Some(origin) = req.header("origin").filter(|o| !o.is_empty()) else {
        return false;
    };
    let host = req.header("host").unwrap_or_default();
    match (
        authority(origin, None),
        authority(&format!("//{host}"), None).or_else(|| authority(&format!("http://{host}"), None)),
    ) {
        (Some(origin), Some((name, port))) => {
            let explicit = host
                .rsplit_once(':')
                .is_some_and(|(_, p)| p.parse::<u16>().is_ok());
            origin.0 != name || (explicit && origin.1 != port)
        }
        _ => true,
    }
}

/// `validate_csrf_token`: permintaan yang mengubah data dari asal lain dengan cookie sesi harus membawa token.
fn check_csrf(conf: &SiteConfig, req: &Req, token: Option<&str>) -> Result<()> {
    if !req.unsafe_method() || conf.is_set("ignore_csrf") || !from_other_origin(req) {
        return Ok(());
    }
    let sent = req
        .header("x-frappe-csrf-token")
        .or_else(|| req.form.get("csrf_token").and_then(Value::as_str));
    if token.is_some() && sent == token {
        return Ok(());
    }
    Err(Error::validation_kind("CSRFTokenError", "Invalid Request"))
}

/// Pengguna permintaan (`validate_auth`, atau sesi dari cookie `sid`) dan registri dengan Custom Field.
fn identify(
    store: &mut dyn Store,
    registry: &Registry,
    cache: &custom::Cache,
    conf: &SiteConfig,
    req: &Req,
) -> Result<(String, Option<Arc<Registry>>)> {
    // Custom Field dan Property Setter: cache `custom::CACHE_TTL`, dibuang saat berubah lewat Rust.
    let t = timing::start();
    let custom = cache.get(store, registry)?;
    timing::add("custom_apply", t);
    let mut ctx = Ctx::new(store, custom.as_deref().unwrap_or(registry), GUEST);
    if req.authorization.is_some() {
        let t = timing::start();
        let user = auth::validate_auth(
            &mut ctx,
            conf,
            req.authorization.as_deref(),
            req.client_ip.as_deref(),
        )?;
        timing::add("auth", t);
        if user != GUEST {
            return Ok((user, custom));
        }
    }
    let Some(sid) = req.cookie("sid").filter(|s| *s != GUEST) else {
        return Ok((GUEST.to_string(), custom));
    };
    site::apply_system_settings(&mut ctx)?;
    let session = ctx.transaction(|ctx| session::resume(ctx, sid, &req.client()))?;
    match session {
        Some(s) => {
            check_csrf(conf, req, s.csrf_token())?;
            Ok((s.user, custom))
        }
        None => Ok((GUEST.to_string(), custom)),
    }
}

fn cookie(name: &str, value: &str, max_age: i64, http_only: bool, secure: bool) -> Option<HeaderValue> {
    let value: String = form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20");
    let mut out = format!("{name}={value}; Path=/; Max-Age={max_age}; SameSite=Lax");
    if http_only {
        out.push_str("; HttpOnly");
    }
    if secure {
        out.push_str("; Secure");
    }
    HeaderValue::from_str(&out).ok()
}

const SESSION_COOKIES: &[&str] = &["sid", "system_user", "full_name", "user_id", "user_image"];

/// `/api/method/login` dan `logout` (hanya tanpa upstream; dengan upstream, Python yang membuat sesi karena
/// cache sesinya di Redis).
async fn login_or_logout(app: App, login: bool, request: Request) -> Response {
    let secure = request
        .headers()
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|p| p.eq_ignore_ascii_case("https"));
    let task = async move {
        let req = read_request(request).await?;
        tokio::task::spawn_blocking(move || -> Result<(Value, Vec<HeaderValue>)> {
            let Inner {
                registry, db, logins, ..
            } = &*app.0;
            let mut store = db.connect()?;
            let mut ctx = Ctx::new(&mut *store, registry, GUEST);
            site::apply_system_settings(&mut ctx)?;
            if !login {
                if let Some(sid) = req.cookie("sid") {
                    ctx.transaction(|ctx| session::logout(ctx, sid))?;
                }
                let cookies = SESSION_COOKIES
                    .iter()
                    .filter_map(|name| cookie(name, "", 0, *name == "sid", secure))
                    .collect();
                return Ok((json!({}), cookies));
            }
            if !matches!(req.method.as_str(), "POST" | "GET") {
                return Err(Error::PermissionDenied("Not permitted".into()));
            }
            let text = |k: &str| req.form.get(k).and_then(Value::as_str).unwrap_or_default();
            let (usr, pwd) = (text("usr"), text("pwd"));
            let session = ctx.transaction(|ctx| session::login(ctx, logins, usr, pwd, &req.client()))?;
            let data = |k: &str| {
                session
                    .data
                    .get(k)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            let website = data("user_type") == "Website User";
            let age = session.expiry_seconds();
            let cookies = [
                ("sid", session.sid.clone(), true),
                (
                    "system_user",
                    if website { "no" } else { "yes" }.to_string(),
                    false,
                ),
                ("full_name", data("full_name"), false),
                ("user_id", session.user.clone(), false),
                ("user_image", String::new(), false),
            ]
            .iter()
            .filter_map(|(name, value, http_only)| cookie(name, value, age, *http_only, secure))
            .collect();
            let body = if website {
                json!({"message": "No App", "home_page": "/", "full_name": data("full_name")})
            } else {
                json!({"message": "Logged In", "home_page": "/desk", "full_name": data("full_name")})
            };
            Ok((body, cookies))
        })
        .await
        .map_err(|e| Error::Database(format!("request task failed: {e}")))?
    };
    match task.await {
        Ok((body, cookies)) => {
            let mut response = json_response(StatusCode::OK, &body);
            for c in cookies {
                response.headers_mut().append(header::SET_COOKIE, c);
            }
            response
        }
        Err(e) => error_response(&e),
    }
}

/// Waktu per fase permintaan, hanya bila variabel lingkungan `FRAPPE_HTTP_TIMING` ada; dicetak ke stderr tiap 400
/// permintaan (rata-rata mikrodetik). Untuk mencari biaya per permintaan di uji beban.
mod timing {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;

    static ON: OnceLock<bool> = OnceLock::new();
    static TOTALS: Mutex<BTreeMap<&'static str, (u64, u128)>> = Mutex::new(BTreeMap::new());

    pub fn start() -> Option<Instant> {
        ON.get_or_init(|| std::env::var_os("FRAPPE_HTTP_TIMING").is_some())
            .then(Instant::now)
    }

    pub fn add(phase: &'static str, since: Option<Instant>) {
        let Some(since) = since else { return };
        let mut totals = TOTALS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = totals.entry(phase).or_insert((0, 0));
        entry.0 += 1;
        entry.1 += since.elapsed().as_nanos();
        let count = entry.0;
        if phase == "total" && count % 400 == 0 {
            let line: Vec<String> = totals
                .iter()
                .map(|(name, (n, nanos))| format!("{name}={:.0}us", *nanos as f64 / *n as f64 / 1000.0))
                .collect();
            eprintln!("timing n={count} {}", line.join(" "));
        }
    }
}
/// Percobaan paling banyak untuk permintaan yang dibatalkan database karena konflik tulis.
const MAX_ATTEMPTS: u32 = 20;
/// Jeda sebelum ulangan pertama; batasnya berlipat dua tiap ulangan sampai [`RETRY_CAP_MS`].
const RETRY_BASE_MS: u64 = 5;
const RETRY_CAP_MS: u64 = 200;

/// Jeda acak (1 sampai batas percobaan ke-`attempt`) agar permintaan yang bertabrakan tidak mengulang serentak.
fn retry_delay(attempt: u32) -> Duration {
    let ceiling = (RETRY_BASE_MS << attempt.min(10)).min(RETRY_CAP_MS);
    Duration::from_millis(1 + RandomState::new().hash_one(attempt) % ceiling)
}

/// Satu percobaan permintaan: koneksi, autentikasi, lalu `op` di dalam satu transaksi.
fn attempt<F>(app: &App, req: &Req, op: &F) -> Result<Value>
where
    F: Fn(&mut Ctx<'_>, &Req) -> Result<Value>,
{
    let Inner {
        registry,
        conf,
        db,
        custom: cache,
        ..
    } = &*app.0;
    let total = timing::start();
    let t = timing::start();
    let mut store = db.connect()?;
    timing::add("connect", t);
    let t = timing::start();
    let (user, custom) = identify(&mut *store, registry, cache, conf, req)?;
    timing::add("identify", t);
    let mut ctx = Ctx::new(&mut *store, custom.as_deref().unwrap_or(registry), user);
    let t = timing::start();
    site::apply_system_settings(&mut ctx)?;
    timing::add("settings", t);
    let t = timing::start();
    let out = ctx.transaction_with(req.unsafe_method(), |ctx| op(ctx, req));
    timing::add("op", t);
    timing::add("total", total);
    out
}

/// Operasi satu permintaan di thread blocking: [`attempt`] dengan transaksi yang disimpan hanya untuk metode yang
/// mengubah data (`sync_database`).
///
/// Bila database membatalkan transaksi karena konflik tulis serentak atau deadlock ([`Error::Deadlock`], mis. dua
/// dokumen baru berebut nomor di `tabSeries`), seluruh percobaan diulang dari awal, paling banyak [`MAX_ATTEMPTS`]
/// kali. Aman karena tidak ada yang tersimpan: `op` mendapat `Ctx` baru, dan efek di luar database memakai
/// `after_commit`/`after_rollback`. Frappe tidak mengulang permintaan HTTP.
async fn run<F>(app: App, request: Request, op: F) -> Result<Value>
where
    F: Fn(&mut Ctx<'_>, &Req) -> Result<Value> + Send + 'static,
{
    let req = read_request(request).await?;
    let task = tokio::task::spawn_blocking(move || {
        let mut tried = 0;
        loop {
            match attempt(&app, &req, &op) {
                Err(e @ Error::Deadlock(_)) if tried + 1 < MAX_ATTEMPTS => {
                    tracing::debug!(tried, error = %e, "permintaan diulang karena konflik tulis");
                    std::thread::sleep(retry_delay(tried));
                    tried += 1;
                }
                out => return out,
            }
        }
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
    error_response_with(err, &[])
}

/// `_server_messages`: daftar JSON berisi teks JSON.
fn server_messages(messages: impl IntoIterator<Item = Value>) -> Value {
    let list: Vec<Value> = messages.into_iter().map(|m| Value::from(m.to_string())).collect();
    Value::from(Value::Array(list).to_string())
}

/// [`error_response`] yang juga memuat pesan `msgprint` sebelum error.
fn error_response_with(err: &Error, messages: &[Message]) -> Response {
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
    let mut log: Vec<Value> = messages.iter().map(Message::to_json).collect();
    if !message.is_empty() {
        log.push(
            json!({"message": message, "title": "Message", "indicator": "red", "raise_exception": 1,
            "__frappe_exc_id": exc_id()}),
        );
    }
    if !log.is_empty() {
        body["_server_messages"] = server_messages(log);
    }
    json_response(status, &body)
}

/// Rute yang tidak dilayani Rust: diteruskan ke Python bila ada upstream, selain itu 404.
async fn fallback(State(app): State<App>, request: Request) -> Response {
    match &app.0.proxy {
        Some(proxy) => proxy.forward(request).await,
        None => json_response(StatusCode::NOT_FOUND, &json!({ "exc_type": "DoesNotExistError" })),
    }
}

/// Keluaran operasi selain nilai kembalinya: pesan `msgprint` dan `docs`.
#[derive(Default)]
struct Extras {
    messages: Vec<Message>,
    docs: Vec<Value>,
}

/// `/api/method/<path>` (`handle_rpc_call`, `execute_cmd`): bagian setelah `/` pertama diabaikan. Hasil
/// `{"message": ...}` (tanpa kunci itu bila fungsi tidak mengembalikan nilai), ditambah `docs` dan
/// `_server_messages`.
async fn call_method(State(app): State<App>, Path(path): Path<String>, request: Request) -> Response {
    let path = path.split('/').next().unwrap_or_default().to_string();
    if app.0.proxy.is_none() && matches!(path.as_str(), "login" | "logout") {
        return login_or_logout(app, path == "login", request).await;
    }
    // Dengan upstream, `login`, `logout`, dan `get_logged_user` tetap dijawab Python.
    if let Some(proxy) = app
        .0
        .proxy
        .as_ref()
        .filter(|_| app.0.registry.method(&path).is_none())
    {
        return proxy.forward(request).await;
    }
    let mut request = request;
    // `run_doc_method` hanya dilayani Rust untuk method dokumen yang terdaftar; selain itu diteruskan.
    if matches!(path.as_str(), "run_doc_method" | "frappe.handler.run_doc_method") {
        if let Some(proxy) = app.0.proxy.as_ref() {
            let (parts, body) = request.into_parts();
            let bytes = match axum::body::to_bytes(body, MAX_BODY).await {
                Ok(bytes) => bytes,
                Err(e) => {
                    return error_response(&Error::validation(format!("Request body cannot be read: {e}")));
                }
            };
            let ported = form_of(&parts, &bytes)
                .ok()
                .and_then(|form| method::doc_method_target(&form))
                .is_some_and(|(doctype, name)| app.0.registry.doc_method_for(&doctype, &name).is_some());
            request = Request::from_parts(parts, Body::from(bytes));
            if !ported {
                return proxy.forward(request).await;
            }
        }
    }
    let extras: Arc<Mutex<Extras>> = Arc::default();
    let sink = Arc::clone(&extras);
    let result = run(app, request, move |ctx, req| {
        let result = if path == LOGGED_USER {
            // Hanya tercapai tanpa upstream.
            // `get_logged_user` tidak `allow_guest`.
            if ctx.user == GUEST {
                Err(Error::PermissionDenied("Not permitted".into()))
            } else {
                Ok(Value::from(ctx.user.clone()))
            }
        } else {
            method::execute(ctx, &path, &req.method, req.form.clone())
        };
        if let Ok(mut extras) = sink.lock() {
            extras.messages = std::mem::take(&mut ctx.messages);
            extras.docs = std::mem::take(&mut ctx.response_docs);
        }
        result
    });
    let result = result.await;
    let extras = extras
        .lock()
        .map(|mut e| std::mem::take(&mut *e))
        .unwrap_or_default();
    match result {
        Ok(message) => {
            let mut body = Map::new();
            if !message.is_null() {
                body.insert("message".into(), message);
            }
            if !extras.docs.is_empty() {
                body.insert("docs".into(), Value::Array(extras.docs));
            }
            if !extras.messages.is_empty() {
                let log = extras.messages.iter().map(Message::to_json);
                body.insert("_server_messages".into(), server_messages(log));
            }
            json_response(StatusCode::OK, &Value::Object(body))
        }
        Err(e) => error_response_with(&e, &extras.messages),
    }
}

/// `GET /api/resource/<doctype>` (`document_list`).
async fn list_docs(State(app): State<App>, Path(doctype): Path<String>, request: Request) -> Response {
    if let Some(proxy) = app.unported_doctype(&doctype) {
        return proxy.forward(request).await;
    }
    let result = run(app, request, move |ctx, req| {
        let args = ListArgs::from_form(&doctype, &req.form)?;
        Ok(Value::Array(resource::list_docs(ctx, &doctype, &args)?))
    });
    respond(StatusCode::OK, result.await)
}

/// `POST /api/resource/<doctype>` (`create_doc`).
async fn create_doc(State(app): State<App>, Path(doctype): Path<String>, request: Request) -> Response {
    if let Some(proxy) = app.unported_doctype(&doctype) {
        return proxy.forward(request).await;
    }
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
    if let Some(proxy) = app.unported_doctype(&doctype) {
        return proxy.forward(request).await;
    }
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
    if let Some(proxy) = app.unported_doctype(&doctype) {
        return proxy.forward(request).await;
    }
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
    if let Some(proxy) = app.unported_doctype(&doctype) {
        return proxy.forward(request).await;
    }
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
    fn rename(&mut self, doctype: &str, old: &str, new: &str) -> Result<()> {
        self.inner()?.rename(doctype, old, new)
    }
    fn sync_doctype(&mut self, dt: &frappe_core::meta::DocType) -> Result<()> {
        self.inner()?.sync_doctype(dt)
    }
    fn password_hash(&mut self, doctype: &str, name: &str, fieldname: &str) -> Result<Option<String>> {
        self.inner()?.password_hash(doctype, name, fieldname)
    }
    fn set_password_hash(&mut self, doctype: &str, name: &str, fieldname: &str, value: &str) -> Result<()> {
        self.inner()?.set_password_hash(doctype, name, fieldname, value)
    }
    fn session_insert(&mut self, row: SessionRow) -> Result<()> {
        self.inner()?.session_insert(row)
    }
    fn session_get(&mut self, sid: &str) -> Result<Option<SessionRow>> {
        self.inner()?.session_get(sid)
    }
    fn session_update(&mut self, sid: &str, data: &str, lastupdate: &str) -> Result<()> {
        self.inner()?.session_update(sid, data, lastupdate)
    }
    fn session_delete(&mut self, sid: &str) -> Result<()> {
        self.inner()?.session_delete(sid)
    }
    fn session_list(&mut self, user: &str) -> Result<Vec<(String, String)>> {
        self.inner()?.session_list(user)
    }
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
    fn query(&mut self, doctype: &str, query: &StoreQuery) -> Result<Vec<Row>> {
        self.inner()?.query(doctype, query)
    }
    fn find_for_update(&mut self, doctype: &str, filters: Filters<'_>) -> Result<Vec<Row>> {
        self.inner()?.find_for_update(doctype, filters)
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
