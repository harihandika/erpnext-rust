//! `/api/resource` lewat HTTP tanpa socket (`tower::ServiceExt::oneshot`), dengan Quality Goal dari `erp_quality`.
//! Port sebagian `TestResourceAPI` dan `TestAuth` di `frappe/tests/test_api.py`.

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use frappe_core::conf::SiteConfig;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{Ctx, Registry, auth, store, test_store, users};
use frappe_http::{App, Database, SharedStore, router};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const USER: &str = "quality@example.com";
const KEY: &str = "4f1c2a9e8b7d6c5";
const SECRET: &str = "9a8b7c6d5e4f3a2";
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

/// App dengan user API ber-role Quality Manager; [`SharedStore`] ikut dikembalikan untuk mengubah data di tes.
fn app() -> TestResult<(App, SharedStore)> {
    let mut reg = Registry::default();
    reg.load_json(frappe_core::CORE_DOCTYPE_JSON)?;
    erp_quality::register(&mut reg)?;
    let db = SharedStore::new(test_store(&reg)?);
    {
        let mut store = db.connect()?;
        let mut admin = Ctx::new(&mut *store, &reg, "Administrator");
        users::add_role(&mut admin, "Quality Manager", true)?;
        users::add_user(&mut admin, USER, "Quality", &["Quality Manager"])?;
        store::set_value(&mut *admin.store, "User", USER, &[("api_key", Value::from(KEY))])?;
        auth::set_encrypted_password(&mut admin, &conf(), "User", USER, "api_secret", SECRET)?;
    }
    Ok((App::new(reg, conf(), db.clone()), db))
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
            (StatusCode::EXPECTATION_FAILED, &json!("MandatoryError"))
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
