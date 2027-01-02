//! `/api/resource` dan `/api/method` lewat HTTP tanpa socket (`tower::ServiceExt::oneshot`), dengan Quality Goal
//! dan Quality Procedure dari `erp_quality`. Port sebagian `TestResourceAPI`, `TestMethodAPI`, dan `TestAuth` di
//! `frappe/tests/test_api.py`.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use erp_quality::api;
use frappe_core::conf::SiteConfig;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::{self, DocMethod, Method};
use frappe_core::{Ctx, Registry, Row, auth, resource, store, test_store, users};
use frappe_http::{App, Database, SharedStore, router};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const USER: &str = "quality@example.com";
const KEY: &str = "4f1c2a9e8b7d6c5";
const SECRET: &str = "9a8b7c6d5e4f3a2";
// HMAC-SHA256 dari Python untuk SECRET, sama dengan frappe_core/tests/api_auth.rs.
const SECRET_HASH: &str = "fa65d31c79de1a6b8a0d5b2c03f9933197f4feb069885845d273641e4f5d4718";
const GOALS: &str = "/api/resource/Quality%20Goal";

fn token() -> String {
    format!("token {KEY}:{SECRET}")
}

fn conf() -> SiteConfig {
    let values = json!({"encryption_key": "cw_0x689RpI-jtRR7oE8h_eQsKImvJapLeSbXpwF4e4="});
    SiteConfig {
        values: values.as_object().cloned().unwrap_or_default(),
    }
}

/// Argumen `frappe_http_test.echo`.
#[derive(Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct Echo {
    text: String,
    #[serde(default)]
    times: i64,
    #[serde(default)]
    loud: bool,
}

fn echo(ctx: &mut Ctx<'_>, args: Echo) -> frappe_core::Result<Value> {
    Ok(json!({"text": args.text, "times": args.times, "loud": args.loud, "user": ctx.user}))
}

fn nothing(_: &mut Ctx<'_>, (): ()) -> frappe_core::Result<()> {
    Ok(())
}

/// Bisa dipanggil dengan GET, sehingga terlihat bahwa transaksi GET dibatalkan.
fn add_goal(ctx: &mut Ctx<'_>, args: Row) -> frappe_core::Result<Row> {
    resource::create_doc(ctx, "Quality Goal", args)
}

/// Jumlah percobaan [`conflict`]; hanya dipakai `write_conflicts_are_retried`.
static CONFLICT_TRIES: AtomicU64 = AtomicU64::new(0);

/// Menyimpan Quality Goal `goal`, lalu kalah konflik tulis pada `failures` percobaan pertama.
fn conflict(ctx: &mut Ctx<'_>, args: Row) -> frappe_core::Result<Value> {
    let goal = json!({"goal": args.get("goal"), "frequency": "None"});
    resource::create_doc(ctx, "Quality Goal", goal.as_object().cloned().unwrap_or_default())?;
    ctx.msgprint("Tersimpan");
    let failures = args.get("failures").and_then(Value::as_u64).unwrap_or(0);
    if CONFLICT_TRIES.fetch_add(1, Ordering::SeqCst) < failures {
        return Err(frappe_core::Error::Deadlock("could not serialize access".into()));
    }
    Ok(json!("ok"))
}

fn tandai(ctx: &mut Ctx<'_>, row: &mut Row, _: Value) -> frappe_core::Result<Value> {
    ctx.msgprint("Ditandai");
    row.insert("frequency".into(), "Daily".into());
    Ok(Value::Null)
}

/// App dengan user API ber-role Quality Manager; [`SharedStore`] ikut dikembalikan untuk mengubah data di tes.
fn app() -> TestResult<(App, SharedStore)> {
    app_with(None)
}

/// Seperti [`app`], dengan rute yang belum diport diteruskan ke `upstream`.
fn app_with(upstream: Option<&str>) -> TestResult<(App, SharedStore)> {
    app_with_secret(upstream, None, conf())
}

fn app_with_secret(
    upstream: Option<&str>,
    hash: Option<&str>,
    site: SiteConfig,
) -> TestResult<(App, SharedStore)> {
    let mut reg = Registry::default();
    reg.load_json(frappe_core::CORE_DOCTYPE_JSON)?;
    erp_quality::register(&mut reg)?
        .whitelist("frappe_http_test.echo", Method::new(echo))
        .whitelist("frappe_http_test.nothing", Method::new(nothing))
        .whitelist("frappe_http_test.add_goal", Method::new(add_goal))
        .whitelist("frappe_http_test.conflict", Method::new(conflict))
        .doc_method("Quality Goal", "tandai", DocMethod::new(tandai));
    method::register(&mut reg);
    let db = SharedStore::new(test_store(&reg)?);
    {
        let mut store = db.connect()?;
        let mut admin = Ctx::new(&mut *store, &reg, "Administrator");
        users::add_role(&mut admin, "Quality Manager", true)?;
        users::add_user(&mut admin, USER, "Quality", &["Quality Manager"])?;
        store::set_value(&mut *admin.store, "User", USER, &[("api_key", Value::from(KEY))])?;
        if let Some(hash) = hash {
            admin.store.set_password_hash("User", USER, "api_secret", hash)?;
        } else {
            auth::set_encrypted_password(&mut admin, &conf(), "User", USER, "api_secret", SECRET)?;
        }
    }
    let app = match upstream {
        Some(upstream) => App::with_upstream(reg, site, db.clone(), &upstream.parse()?)?,
        None => App::new(reg, site, db.clone()),
    };
    Ok((app, db))
}

/// Satu permintaan: header Authorization, body (content type dan isi), header lain, dan alamat koneksi.
struct Call<'a> {
    method: &'a str,
    uri: &'a str,
    auth: Option<String>,
    body: Option<(&'static str, String)>,
    headers: Vec<(&'a str, &'a str)>,
    peer: Option<SocketAddr>,
}

fn call<'a>(method: &'a str, uri: &'a str) -> Call<'a> {
    Call {
        method,
        uri,
        auth: Some(token()),
        body: None,
        headers: Vec::new(),
        peer: None,
    }
}

impl Call<'_> {
    fn json(mut self, body: Value) -> Self {
        self.body = Some(("application/json", body.to_string()));
        self
    }

    fn form(mut self, body: &str) -> Self {
        self.body = Some(("application/x-www-form-urlencoded", body.to_string()));
        self
    }

    fn auth(mut self, auth: Option<&str>) -> Self {
        self.auth = auth.map(str::to_string);
        self
    }

    async fn send(self, app: &App) -> TestResult<(StatusCode, Value)> {
        let mut builder = Request::builder().method(self.method).uri(self.uri);
        if let Some(auth) = &self.auth {
            builder = builder.header(header::AUTHORIZATION, auth);
        }
        for (name, value) in &self.headers {
            builder = builder.header(*name, *value);
        }
        let body = match self.body {
            Some((content_type, body)) => {
                builder = builder.header(header::CONTENT_TYPE, content_type);
                Body::from(body)
            }
            None => Body::empty(),
        };
        let mut request = builder.body(body)?;
        if let Some(peer) = self.peer {
            request.extensions_mut().insert(ConnectInfo(peer));
        }
        let response = router(app.clone()).oneshot(request).await?;
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await?;
        Ok((status, serde_json::from_slice(&bytes)?))
    }
}

/// Menjalankan `f` di runtime tokio baru. Store dibuat, diubah, dan dibuang di luar runtime, seperti di server
/// (`spawn_blocking`): driver `postgres` sinkron panik bila dipakai dari thread async.
fn block_on(f: impl Future<Output = TestResult>) -> TestResult {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(f)
}

/// Pesan pertama di `_server_messages` (teks JSON berisi daftar teks JSON).
fn server_message(body: &Value) -> TestResult<Value> {
    let list: Vec<String> = serde_json::from_str(body["_server_messages"].as_str().unwrap_or_default())?;
    Ok(serde_json::from_str(list.first().map_or("null", String::as_str))?)
}

#[test]
fn crud_like_frappe_v1() -> TestResult {
    let (app, _) = app()?;
    block_on(async {
        let goal = json!({"doctype": "Quality Goal", "goal": "G1", "frequency": "None"});
        let (status, body) = call("POST", GOALS).json(goal).send(&app).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["name"], json!("G1"));
        assert_eq!(body["data"]["doctype"], json!("Quality Goal"));
        assert_eq!(body["data"]["owner"], json!(USER));

        let (status, body) = call("GET", &format!("{GOALS}/G1")).send(&app).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["goal"], json!("G1"));

        let update = json!({"frequency": "Daily", "flags": {"ignore_permissions": 1}});
        let (status, body) = call("PUT", &format!("{GOALS}/G1"))
            .json(update)
            .send(&app)
            .await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["frequency"], json!("Daily"));

        let list = "/api/v1/resource/Quality%20Goal?fields=%5B%22name%22%2C%22frequency%22%5D&limit=5";
        let (status, body) = call("GET", list).send(&app).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, json!({"data": [{"name": "G1", "frequency": "Daily"}]}));

        let (status, body) = call("DELETE", &format!("{GOALS}/G1")).send(&app).await?;
        assert_eq!((status, body), (StatusCode::ACCEPTED, json!({"data": "ok"})));
        let (status, body) = call("GET", &format!("{GOALS}/G1")).send(&app).await?;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["exc_type"], json!("DoesNotExistError"));
        TestResult::Ok(())
    })
}

/// Konflik tulis diulang dari awal: tulisan dan pesan percobaan yang gagal tidak tersisa, dan setelah 20
/// percobaan error diteruskan ke klien.
#[test]
fn write_conflicts_are_retried() -> TestResult {
    let (app, _) = app()?;
    block_on(async {
        let url = "/api/method/frappe_http_test.conflict";
        let (status, body) = call("POST", url)
            .json(json!({"goal": "K1", "failures": 2}))
            .send(&app)
            .await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["message"], json!("ok"));
        assert_eq!(CONFLICT_TRIES.load(Ordering::SeqCst), 3);
        let messages: Vec<String> =
            serde_json::from_str(body["_server_messages"].as_str().unwrap_or_default())?;
        assert_eq!(messages.len(), 1, "pesan percobaan gagal ikut terkirim: {body}");
        let (status, body) = call("GET", &format!("{GOALS}/K1")).send(&app).await?;
        assert_eq!(status, StatusCode::OK, "{body}");

        CONFLICT_TRIES.store(0, Ordering::SeqCst);
        let (status, body) = call("POST", url)
            .json(json!({"goal": "K2", "failures": 1000}))
            .send(&app)
            .await?;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
        assert_eq!(body["exc_type"], json!("QueryDeadlockError"));
        assert_eq!(CONFLICT_TRIES.load(Ordering::SeqCst), 20);
        let (status, _) = call("GET", &format!("{GOALS}/K2")).send(&app).await?;
        assert_eq!(status, StatusCode::NOT_FOUND);
        TestResult::Ok(())
    })
}

#[test]
fn form_encoded_data_parameter() -> TestResult {
    let (app, _) = app()?;
    block_on(async {
        let (status, body) = call("POST", GOALS)
            .form("data=%7B%22goal%22%3A%22G2%22%7D")
            .send(&app)
            .await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = call("GET", &format!("{GOALS}/G2")).send(&app).await?;
        assert_eq!((status, &body["data"]["goal"]), (StatusCode::OK, &json!("G2")));
        TestResult::Ok(())
    })
}

#[test]
fn api_token_with_python_hash() -> TestResult {
    let (app, _) = app_with_secret(None, Some(SECRET_HASH), conf())?;
    block_on(async {
        let (status, body) = call("GET", GOALS).send(&app).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body["data"].is_array());

        let wrong = format!("token {KEY}:salah");
        let (status, body) = call("GET", GOALS).auth(Some(&wrong)).send(&app).await?;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body, json!({"exc_type": "AuthenticationError"}));
        TestResult::Ok(())
    })
}

#[test]
fn api_token_hash_without_encryption_key() -> TestResult {
    let (app, _) = app_with_secret(None, Some(SECRET_HASH), SiteConfig::default())?;
    block_on(async {
        let (status, body) = call("GET", GOALS).send(&app).await?;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
        assert_eq!(body, json!({"exc_type": "AuthenticationError"}));
        TestResult::Ok(())
    })
}

#[test]
fn errors_like_frappe_v1() -> TestResult {
    let (app, _) = app()?;
    block_on(async {
        let goal = json!({"goal": "G1"});
        assert_eq!(
            call("POST", GOALS).json(goal.clone()).send(&app).await?.0,
            StatusCode::OK
        );

        let (status, body) = call("GET", &format!("{GOALS}/G1")).auth(None).send(&app).await?;
        assert_eq!(status, StatusCode::FORBIDDEN, "Guest");
        assert_eq!(body["exc_type"], json!("PermissionError"));
        let message = server_message(&body)?;
        assert_eq!(message["indicator"], json!("red"));
        assert_eq!(message["raise_exception"], json!(1));
        assert_eq!(message["title"], json!("Message"));
        assert!(
            message["message"]
                .as_str()
                .is_some_and(|m| m.contains("Quality Goal")),
            "{message}"
        );
        assert_eq!(message["__frappe_exc_id"].as_str().map(str::len), Some(10));

        let wrong = format!("token {KEY}:salah");
        let (status, body) = call("GET", GOALS).auth(Some(&wrong)).send(&app).await?;
        assert_eq!(
            (status, body),
            (
                StatusCode::UNAUTHORIZED,
                json!({"exc_type": "AuthenticationError"})
            )
        );
        let (status, body) = call("GET", GOALS).auth(Some("Basic !!!")).send(&app).await?;
        assert_eq!(
            (status, &body["exc_type"]),
            (StatusCode::BAD_REQUEST, &json!("InvalidAuthorizationToken"))
        );

        let (status, body) = call("POST", GOALS).json(goal).send(&app).await?;
        assert_eq!(
            (status, &body["exc_type"]),
            (StatusCode::CONFLICT, &json!("DuplicateEntryError"))
        );
        let (status, body) = call("POST", GOALS)
            .json(json!({"frequency": "Daily"}))
            .send(&app)
            .await?;
        assert_eq!(
            (status, &body["exc_type"]),
            (StatusCode::EXPECTATION_FAILED, &json!("ValidationError")),
            "nama field:goal kosong, seperti bench ERPNext"
        );
        let (status, body) = call("POST", GOALS)
            .json(json!({"goal": "G3", "idx": "x"}))
            .send(&app)
            .await?;
        assert_eq!(
            (status, &body["exc_type"]),
            (StatusCode::EXPECTATION_FAILED, &json!("ValidationError")),
            "{body}"
        );

        let (status, body) = call("GET", "/api/resource/Nope").send(&app).await?;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(server_message(&body)?["message"], json!("DocType Nope not found"));
        let (status, body) = call("GET", "/api/nothing").send(&app).await?;
        assert_eq!(
            (status, body),
            (StatusCode::NOT_FOUND, json!({"exc_type": "DoesNotExistError"}))
        );
        TestResult::Ok(())
    })
}

#[test]
fn restrict_ip_trusts_forwarded_for_only_from_proxy() -> TestResult {
    let (app, db) = app()?;
    {
        let mut store = db.connect()?;
        let value = Value::from("203.0.113.0/24");
        store::set_value(&mut *store, "User", USER, &[("restrict_ip", value)])?;
    }
    block_on(async {
        let from = |peer: [u8; 4], forwarded: &'static str| {
            let mut c = call("GET", GOALS);
            c.peer = Some(SocketAddr::from((peer, 4000)));
            c.headers = vec![("x-forwarded-for", forwarded)];
            c
        };
        let (status, body) = from([127, 0, 0, 1], "203.0.113.9").send(&app).await?;
        assert_eq!(status, StatusCode::OK, "lewat proxy lokal: {body}");
        let (status, body) = from([8, 8, 8, 8], "203.0.113.9").send(&app).await?;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "peer publik tidak boleh memalsukan header"
        );
        assert_eq!(
            server_message(&body)?["message"],
            json!("Access not allowed from this IP Address: 8.8.8.8")
        );
        let (status, _) = from([10, 0, 0, 5], "203.0.113.9, 198.51.100.1")
            .send(&app)
            .await?;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "hop paling kanan yang bukan proxy"
        );
        TestResult::Ok(())
    })
}

#[test]
fn method_like_frappe_v1() -> TestResult {
    let (app, _) = app()?;
    block_on(async {
        let uri = "/api/method/frappe_http_test.echo?text=hai&times=3&loud=true&_=1";
        let (status, body) = call("GET", uri).send(&app).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        let expected = json!({"text": "hai", "times": 3, "loud": true, "user": USER});
        assert_eq!(body, json!({ "message": expected }));

        let (status, body) = call("POST", "/api/v1/method/frappe_http_test.echo/diabaikan")
            .json(json!({"text": "x", "times": 2, "flags": {"ignore_permissions": 1}}))
            .send(&app)
            .await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body["message"],
            json!({"text": "x", "times": 2, "loud": false, "user": USER})
        );

        let (status, body) = call("POST", "/api/method/frappe_http_test.echo")
            .form("text=dari+form&times=4")
            .send(&app)
            .await?;
        assert_eq!(
            (status, &body["message"]["times"]),
            (StatusCode::OK, &json!(4)),
            "{body}"
        );

        let (status, body) = call("GET", "/api/method/frappe_http_test.nothing?x=1")
            .send(&app)
            .await?;
        assert_eq!((status, body), (StatusCode::OK, json!({})));

        let (status, body) = call("GET", "/api/method/frappe_http_test.echo?text=a&times=tiga")
            .send(&app)
            .await?;
        assert_eq!(
            (status, &body["exc_type"]),
            (StatusCode::EXPECTATION_FAILED, &json!("FrappeTypeError"))
        );
        assert_eq!(
            server_message(&body)?["message"],
            json!(
                "Argument 'times' in 'frappe_http_test.echo' should be of type 'int' but got 'str' instead."
            )
        );

        let (status, body) = call("GET", "/api/method/frappe_http_test.nope")
            .send(&app)
            .await?;
        assert_eq!(status, StatusCode::EXPECTATION_FAILED);
        assert_eq!(server_message(&body)?["message"], json!("Method not found"));

        let (status, body) = call("GET", "/api/method/frappe_http_test.echo?text=a")
            .auth(None)
            .send(&app)
            .await?;
        assert_eq!(
            (status, &body["exc_type"]),
            (StatusCode::FORBIDDEN, &json!("PermissionError"))
        );

        let mut broken = call("POST", "/api/method/frappe_http_test.echo");
        broken.body = Some(("application/json", "{".to_string()));
        let (status, body) = broken.send(&app).await?;
        assert_eq!(
            (status, &body["exc_type"]),
            (StatusCode::EXPECTATION_FAILED, &json!("DataError"))
        );
        TestResult::Ok(())
    })
}

/// `sync_database`: perubahan dari GET dibatalkan, dari POST disimpan.
#[test]
fn method_commits_only_unsafe_requests() -> TestResult {
    let (app, _) = app()?;
    block_on(async {
        let uri = "/api/method/frappe_http_test.add_goal";
        let (status, body) = call("GET", &format!("{uri}?goal=G-get")).send(&app).await?;
        assert_eq!(
            (status, &body["message"]["name"]),
            (StatusCode::OK, &json!("G-get")),
            "{body}"
        );
        let (status, _) = call("GET", &format!("{GOALS}/G-get")).send(&app).await?;
        assert_eq!(status, StatusCode::NOT_FOUND, "GET dibatalkan");

        let (status, body) = call("POST", uri)
            .json(json!({"goal": "G-post"}))
            .send(&app)
            .await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, _) = call("GET", &format!("{GOALS}/G-post")).send(&app).await?;
        assert_eq!(status, StatusCode::OK, "POST disimpan");
        TestResult::Ok(())
    })
}

/// Tampilan pohon Quality Procedure: `add_node` dengan form seperti desk, lalu `get_children`.
#[test]
fn quality_procedure_tree_over_http() -> TestResult {
    let (app, _) = app()?;
    block_on(async {
        let form = "doctype=Quality+Procedure&quality_procedure_name=Root&is_group=1\
                    &parent_quality_procedure=All+Quality+Procedures&is_root=true&cmd=x";
        let add = format!("/api/method/{}", api::ADD_NODE);
        let (status, body) = call("GET", &add).send(&app).await?;
        assert_eq!(
            (status, &body["exc_type"]),
            (StatusCode::FORBIDDEN, &json!("PermissionError"))
        );
        let (status, body) = call("POST", &add).form(form).send(&app).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["message"]["name"], json!("Root"));

        let children = format!(
            "/api/method/{}?doctype=Quality+Procedure&parent=All+Quality+Procedures&is_root=true",
            api::GET_CHILDREN
        );
        let (status, body) = call("GET", &children).send(&app).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, json!({"message": [{"value": "Root", "expandable": 1}]}));
        TestResult::Ok(())
    })
}

/// Server Python palsu: menjawab 418 dengan metode, URI, header `Host`/`X-Forwarded-For`, dan body yang diterima.
async fn python_echo(request: axum::extract::Request) -> (StatusCode, String) {
    let (parts, body) = request.into_parts();
    let body = axum::body::to_bytes(body, usize::MAX).await.unwrap_or_default();
    let header = |name: &str| {
        parts
            .headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string()
    };
    let out = json!({"method": parts.method.as_str(), "uri": parts.uri.to_string(), "host": header("host"),
        "xff": header("x-forwarded-for"), "body": String::from_utf8_lossy(&body)});
    (StatusCode::IM_A_TEAPOT, out.to_string())
}

/// Rute yang belum diport diteruskan ke Python apa adanya; rute yang sudah diport tetap dilayani Rust.
#[test]
fn unported_routes_are_forwarded_to_python() -> TestResult {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let upstream = format!("http://{}", listener.local_addr()?);
    let (app, _) = app_with(Some(&upstream))?;
    block_on(async {
        listener.set_nonblocking(true)?;
        let listener = tokio::net::TcpListener::from_std(listener)?;
        tokio::spawn(async move {
            let _ = axum::serve(listener, axum::Router::new().fallback(python_echo)).await;
        });
        let from_proxy = |method: &'static str, uri: &'static str| {
            let mut c = call(method, uri);
            c.peer = Some(SocketAddr::from(([127, 0, 0, 1], 4000)));
            c.headers = vec![("host", "erp.local"), ("x-forwarded-for", "203.0.113.9")];
            c
        };

        let (status, body) = from_proxy("GET", "/api/resource/ToDo?limit=5").send(&app).await?;
        assert_eq!(status, StatusCode::IM_A_TEAPOT, "{body}");
        assert_eq!(body["method"], json!("GET"));
        assert_eq!(body["uri"], json!("/api/resource/ToDo?limit=5"));
        assert_eq!(body["host"], json!("erp.local"), "Host menentukan site di Frappe");
        assert_eq!(body["xff"], json!("203.0.113.9, 127.0.0.1"));

        let (status, body) = from_proxy("POST", "/api/method/frappe.client.get_count")
            .form("doctype=ToDo")
            .send(&app)
            .await?;
        assert_eq!(
            (status, &body["body"]),
            (StatusCode::IM_A_TEAPOT, &json!("doctype=ToDo"))
        );

        // Sesi dibuat dan dibaca Python (cache Redis): login, logout, dan get_logged_user diteruskan.
        for uri in [
            "/api/method/login",
            "/api/method/logout",
            "/api/method/frappe.auth.get_logged_user",
        ] {
            let (status, body) = from_proxy("POST", uri).send(&app).await?;
            assert_eq!(status, StatusCode::IM_A_TEAPOT, "{uri}: {body}");
        }

        let (status, body) = from_proxy("POST", "/api/resource/Quality%20Goal/G1?run_method=x")
            .send(&app)
            .await?;
        assert_eq!(status, StatusCode::IM_A_TEAPOT, "run_method belum diport: {body}");
        let (status, body) = from_proxy("GET", "/app/quality-goal").send(&app).await?;
        assert_eq!(
            (status, &body["uri"]),
            (StatusCode::IM_A_TEAPOT, &json!("/app/quality-goal"))
        );

        let (status, body) = call("GET", GOALS).send(&app).await?;
        assert_eq!(
            (status, body),
            (StatusCode::OK, json!({"data": []})),
            "DocType yang sudah diport"
        );
        let (status, body) = call("GET", "/api/method/frappe_http_test.echo?text=x")
            .send(&app)
            .await?;
        assert_eq!((status, &body["message"]["text"]), (StatusCode::OK, &json!("x")));

        // `run_doc_method` hanya dilayani Rust untuk method dokumen yang terdaftar.
        let (status, body) = from_proxy("POST", "/api/method/run_doc_method")
            .form("dt=ToDo&dn=x&method=apa")
            .send(&app)
            .await?;
        assert_eq!(
            (status, &body["body"]),
            (StatusCode::IM_A_TEAPOT, &json!("dt=ToDo&dn=x&method=apa"))
        );
        let docs = json!({"doctype": "Quality Goal", "__islocal": 1, "goal": "G9"});
        let (status, body) = call("POST", "/api/method/run_doc_method")
            .json(json!({"docs": docs, "method": "tandai"}))
            .send(&app)
            .await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["docs"][0]["frequency"], json!("Daily"));
        assert_eq!(body.get("message"), None);
        assert_eq!(server_message(&body)?["message"], json!("Ditandai"));
        TestResult::Ok(())
    })
}

#[test]
fn unreachable_python_gives_bad_gateway() -> TestResult {
    let closed = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    let (app, _) = app_with(Some(&format!("http://{closed}")))?;
    block_on(async {
        let (status, body) = call("GET", "/api/resource/ToDo").send(&app).await?;
        assert_eq!(
            (status, body),
            (StatusCode::BAD_GATEWAY, json!({"exc_type": "BadGatewayError"}))
        );
        TestResult::Ok(())
    })
}

#[test]
fn login_session_cookie_and_csrf() -> TestResult {
    let (app, db) = app()?;
    {
        let mut store = db.connect()?;
        let mut ctx = Ctx::new(&mut *store, app.registry(), "Administrator");
        frappe_core::password::update_password(&mut ctx, USER, "rahasia-123")?;
    }
    block_on(async {
        let login = |pwd: &str| format!("usr={}&pwd={pwd}", USER.replace('@', "%40"));
        let (status, body) = call("POST", "/api/method/login")
            .auth(None)
            .form(&login("salah"))
            .send(&app)
            .await?;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");

        let request = Request::builder()
            .method("POST")
            .uri("/api/method/login")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(login("rahasia-123")))?;
        let response = router(app.clone()).oneshot(request).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let cookies: Vec<String> = response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok().map(str::to_string))
            .collect();
        let sid = cookies
            .iter()
            .find(|c| c.starts_with("sid="))
            .and_then(|c| c.split(';').next())
            .unwrap_or_default()
            .to_string();
        assert!(sid.len() > 40, "{cookies:?}");
        assert!(
            cookies
                .iter()
                .any(|c| c.starts_with("sid=") && c.contains("HttpOnly"))
        );

        let logged = "/api/method/frappe.auth.get_logged_user";
        let with_cookie = |method: &'static str, uri: &'static str| {
            let mut c = call(method, uri).auth(None);
            c.headers.push(("cookie", sid.as_str()));
            c
        };
        let (status, body) = with_cookie("GET", logged).send(&app).await?;
        assert_eq!(
            (status, &body["message"]),
            (StatusCode::OK, &json!(USER)),
            "{body}"
        );

        // Permintaan dari asal lain tanpa token CSRF ditolak; dari asal sendiri diterima.
        let goal = json!({"goal": "Dari sesi", "frequency": "None"});
        let mut other = with_cookie("POST", GOALS).json(goal.clone());
        other.headers.push(("sec-fetch-site", "cross-site"));
        let (status, body) = other.send(&app).await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["exc_type"], json!("CSRFTokenError"));
        let mut own = with_cookie("POST", GOALS).json(goal);
        own.headers.push(("host", "erp.local"));
        own.headers.push(("origin", "http://erp.local"));
        let (status, body) = own.send(&app).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["owner"], json!(USER));

        let (status, _) = with_cookie("POST", "/api/method/logout").send(&app).await?;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = with_cookie("GET", logged).send(&app).await?;
        assert_eq!(status, StatusCode::FORBIDDEN);
        Ok(())
    })
}
