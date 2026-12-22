//! Login dengan password dan sesi (`sid`) (FRM-05-001). Port dari `frappe/auth.py` (`LoginManager`,
//! `LoginAttemptTracker`) dan `frappe/sessions.py`. Sesi disimpan di `tabSessions` dengan kunci SHA-256 dari
//! `sid`, sama dengan Python, sehingga sesi buatan Python dikenali di sini dan sebaliknya.
//!
//! Beda dengan Python: tanpa cache Redis (baris database yang menentukan), dan penghitung login gagal disimpan di
//! memori proses ([`LoginTracker`]). 2FA belum ada, jadi login password ditolak bila 2FA aktif.

use std::collections::HashMap;
use std::sync::Mutex;

use frappe_meta::chrono::NaiveDateTime;
use frappe_meta::serde_json::{self, Value, json};
use sha2::{Digest, Sha256};

use crate::context::Ctx;
use crate::num::cint;
use crate::store::{self, Row, SessionRow};
use crate::{Error, Result, auth, password, single};

const DEFAULT_EXPIRY: &str = "240:00:00";

/// Sesi yang sah.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    /// Nilai cookie `sid` (mentah).
    pub sid: String,
    /// Pengguna.
    pub user: String,
    /// Isi `sessiondata`.
    pub data: Row,
}

impl Session {
    /// Token CSRF sesi.
    pub fn csrf_token(&self) -> Option<&str> {
        self.data.get("csrf_token").and_then(Value::as_str)
    }

    /// Umur sesi maksimum dalam detik (cookie `Max-Age`).
    pub fn expiry_seconds(&self) -> i64 {
        expiry_seconds(self.data.get("session_expiry").and_then(Value::as_str))
    }
}

/// Penghitung login gagal per kunci (nama pengguna atau IP).
#[derive(Debug, Default)]
pub struct LoginTracker {
    failures: Mutex<HashMap<String, (u32, NaiveDateTime)>>,
}

impl LoginTracker {
    fn count(&self, key: &str, now: NaiveDateTime, window: i64) -> u32 {
        let Ok(mut map) = self.failures.lock() else {
            return 0;
        };
        match map.get(key) {
            Some((n, since)) if (now - *since).num_seconds() < window => *n,
            Some(_) => {
                map.remove(key);
                0
            }
            None => 0,
        }
    }

    fn fail(&self, key: &str, now: NaiveDateTime, window: i64) {
        let n = self.count(key, now, window);
        if let Ok(mut map) = self.failures.lock() {
            let since = map.get(key).map_or(now, |e| e.1);
            map.insert(key.to_string(), (n + 1, since));
        }
    }

    fn succeed(&self, key: &str) {
        if let Ok(mut map) = self.failures.lock() {
            map.remove(key);
        }
    }
}

/// Informasi permintaan login.
#[derive(Debug, Clone, Default)]
pub struct Client<'a> {
    /// IP klien.
    pub ip: Option<&'a str>,
    /// Header `User-Agent`.
    pub user_agent: Option<&'a str>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `hash_sid`.
pub fn hash_sid(sid: &str) -> String {
    hex(&Sha256::digest(sid.as_bytes()))
}

fn token() -> Result<String> {
    Ok(hex(&password::random::<28>()?))
}

/// `get_expiry_in_seconds`: `HH:MM[:SS]`.
fn expiry_seconds(text: Option<&str>) -> i64 {
    let text = text.filter(|t| !t.is_empty()).unwrap_or(DEFAULT_EXPIRY);
    let mut parts = text.split(':').map(|p| cint(&Value::from(p), 0));
    let mut next = || parts.next().unwrap_or(0);
    next() * 3600 + next() * 60 + next()
}

fn stamp(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%d %H:%M:%S%.6f").to_string()
}

fn parse_stamp(text: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S%.f").ok()
}

fn setting(ctx: &mut Ctx<'_>, field: &str) -> Result<Value> {
    let known = ctx
        .registry
        .get("System Settings")
        .is_ok_and(|m| m.fields.iter().any(|f| f.fieldname == field));
    if !known {
        return Ok(Value::Null);
    }
    single::get_value(ctx, "System Settings", field)
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn flag(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(|v| cint(v, 0) != 0)
}

/// `User.find_by_credentials` (tanpa password): email, `Administrator`, lalu nomor telepon/username bila diizinkan.
fn find_user(ctx: &mut Ctx<'_>, login: &str) -> Result<Option<Row>> {
    let login = login.trim();
    let lower = login.to_lowercase();
    let mut candidates = ctx
        .store
        .find("User", &[("email", Value::from(lower.as_str()))])?;
    candidates.retain(|u| !matches!(text(u, "name"), "Administrator" | "Guest"));
    if lower == "administrator" {
        candidates.extend(store::get(ctx.store, "User", "Administrator")?);
    }
    let meta = ctx.doctype("User")?;
    for (option, field) in [
        ("allow_login_using_mobile_number", "mobile_no"),
        ("allow_login_using_user_name", "username"),
    ] {
        let known = meta.fields.iter().any(|f| f.fieldname == field);
        if candidates.is_empty() && known && cint(&setting(ctx, option)?, 0) != 0 {
            candidates = ctx.store.find("User", &[(field, Value::from(login))])?;
        }
    }
    Ok(candidates.into_iter().next())
}

/// `validate_hour`: `login_after`/`login_before` di User.
fn validate_hour(ctx: &Ctx<'_>, user: &Row) -> Result<()> {
    let hour = i64::from(frappe_meta::chrono::Timelike::hour(&ctx.now()));
    let limit = |k: &str| user.get(k).map_or(0, |v| cint(v, 0));
    let (before, after) = (limit("login_before"), limit("login_after"));
    if (before != 0 && hour >= before) || (after != 0 && hour < after) {
        return Err(Error::Authentication("Login not allowed at this time".into()));
    }
    Ok(())
}

/// `LoginManager.login`: memeriksa password lalu membuat sesi baru.
pub fn login(
    ctx: &mut Ctx<'_>,
    tracker: &LoginTracker,
    usr: &str,
    pwd: &str,
    client: &Client<'_>,
) -> Result<Session> {
    let reject = |message: &str| Error::Authentication(message.into());
    if usr.is_empty() || pwd.is_empty() {
        return Err(reject("Incomplete login details"));
    }
    password::validate_size(pwd)?;
    if cint(&setting(ctx, "disable_user_pass_login")?, 0) != 0 {
        return Err(reject("Login with username and password is not allowed."));
    }
    let now = ctx.now();
    let max = u32::try_from(cint(&setting(ctx, "allow_consecutive_login_attempts")?, 0)).unwrap_or(0);
    let window = match cint(&setting(ctx, "allow_login_after_fail")?, 0) {
        0 => 300,
        w => w,
    };
    let user = find_user(ctx, usr)?;
    let user_key = user.as_ref().map_or_else(
        || format!("unknown:{usr}"),
        |u| format!("user:{}", text(u, "name")),
    );
    let keys: Vec<String> = std::iter::once(user_key)
        .chain(client.ip.map(|ip| format!("ip:{ip}")))
        .collect();
    if max > 0 && keys.iter().any(|k| tracker.count(k, now, window) > max) {
        return Err(Error::Validation {
            kind: "SecurityException".into(),
            message: format!("Too many failed login attempts. Please try again after {window} seconds"),
        });
    }
    let fail = |message: &str| {
        for k in &keys {
            tracker.fail(k, now, window);
        }
        Err(reject(message))
    };
    let Some(user) = user else {
        return fail("Invalid login credentials");
    };
    let name = text(&user, "name").to_string();
    if password::check_password(ctx, &name, pwd).is_err() {
        return fail("Invalid login credentials");
    }
    if name != "Administrator" && !flag(&user, "enabled") {
        return fail("User disabled or missing");
    }
    for k in &keys {
        tracker.succeed(k);
    }
    if cint(&setting(ctx, "enable_two_factor_auth")?, 0) != 0 {
        return Err(reject(
            "Two Factor Authentication is not supported by this server yet.",
        ));
    }
    let reset_days = cint(&setting(ctx, "force_user_to_reset_password")?, 0);
    if reset_days > 0 && name != "Administrator" {
        let last = ["last_password_reset_date", "creation"]
            .iter()
            .map(|k| text(&user, k))
            .find(|v| !v.is_empty())
            .and_then(|v| frappe_meta::chrono::NaiveDate::parse_from_str(v.get(..10)?, "%Y-%m-%d").ok());
        if last.is_some_and(|d| (now.date() - d).num_days() > reset_days) {
            return Err(reject("Password expired. Please reset your password."));
        }
    }
    auth::validate_ip_address(ctx, &name, client.ip)?;
    validate_hour(ctx, &user)?;
    let session = start(ctx, &user, client)?;
    if cint(&setting(ctx, "deny_multiple_sessions")?, 0) != 0 {
        let keep = hash_sid(&session.sid);
        for (sid, _) in ctx.store.session_list(&name)? {
            if sid != keep {
                ctx.store.session_delete(&sid)?;
            }
        }
    }
    Ok(session)
}

/// `Session.start`: sesi baru untuk baris User yang sudah diverifikasi.
pub fn start(ctx: &mut Ctx<'_>, user: &Row, client: &Client<'_>) -> Result<Session> {
    let name = text(user, "name").to_string();
    let now = stamp(ctx.now());
    let expiry = setting(ctx, "session_expiry")?;
    let mut expiry = expiry.as_str().unwrap_or(DEFAULT_EXPIRY).to_string();
    if expiry.is_empty() {
        expiry = DEFAULT_EXPIRY.into();
    } else if expiry.matches(':').count() == 1 {
        expiry.push_str(":00");
    }
    let full_name = [text(user, "first_name"), text(user, "last_name")]
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    let Value::Object(data) = json!({
        "user": name,
        "session_ip": client.ip,
        "user_agent": client.user_agent,
        "last_updated": now,
        "creation": now,
        "session_expiry": expiry,
        "full_name": full_name,
        "user_type": text(user, "user_type"),
        "csrf_token": token()?,
    }) else {
        return Err(Error::validation("invalid session data"));
    };
    let sid = token()?;
    ctx.store.session_insert(SessionRow {
        sid: hash_sid(&sid),
        user: name.clone(),
        data: Value::Object(data.clone()).to_string(),
        lastupdate: now.clone(),
    })?;
    let has_login_fields = ctx
        .doctype("User")?
        .fields
        .iter()
        .any(|f| f.fieldname == "last_login");
    if has_login_fields {
        let mut values = vec![
            ("last_login", Value::from(now.clone())),
            ("last_active", Value::from(now)),
        ];
        if let Some(ip) = client.ip {
            values.push(("last_ip", Value::from(ip)));
        }
        store::set_value(ctx.store, "User", &name, &values)?;
    }
    Ok(Session {
        sid,
        user: name,
        data,
    })
}

/// `Session.resume`: sesi untuk cookie `sid`, atau `None` bila tidak ada atau kedaluwarsa (baris kedaluwarsa
/// dihapus). Waktu terakhir diperbarui paling sering tiap 10 menit.
pub fn resume(ctx: &mut Ctx<'_>, sid: &str, client: &Client<'_>) -> Result<Option<Session>> {
    if sid.is_empty() || sid == "Guest" {
        return Ok(None);
    }
    let key = hash_sid(sid);
    let Some(row) = ctx.store.session_get(&key)? else {
        return Ok(None);
    };
    let mut data: Row = serde_json::from_str(&row.data).unwrap_or_default();
    let expiry = expiry_seconds(data.get("session_expiry").and_then(Value::as_str));
    let now = ctx.now();
    let age = parse_stamp(&row.lastupdate).map(|t| (now - t).num_seconds());
    if age.is_none_or(|a| a > expiry) {
        ctx.store.session_delete(&key)?;
        return Ok(None);
    }
    let enabled = row.user == "Administrator"
        || store::get(ctx.store, "User", &row.user)?.is_some_and(|u| flag(&u, "enabled"));
    if !enabled {
        return Err(Error::validation(format!(
            "User {} is disabled. Please contact your System Manager.",
            row.user
        )));
    }
    auth::validate_ip_address(ctx, &row.user, client.ip)?;
    if age.is_some_and(|a| a > (expiry / 2).min(600)) {
        data.insert("last_updated".into(), Value::from(stamp(now)));
        ctx.store
            .session_update(&key, &Value::Object(data.clone()).to_string(), &stamp(now))?;
    }
    Ok(Some(Session {
        sid: sid.to_string(),
        user: row.user,
        data,
    }))
}

/// Logout: hapus sesi `sid`.
pub fn logout(ctx: &mut Ctx<'_>, sid: &str) -> Result<()> {
    ctx.store.session_delete(&hash_sid(sid))
}

/// `clear_sessions(user, force=True)`: keluarkan pengguna dari semua sesi.
pub fn clear_sessions(ctx: &mut Ctx<'_>, user: &str) -> Result<()> {
    for (sid, _) in ctx.store.session_list(user)? {
        ctx.store.session_delete(&sid)?;
    }
    Ok(())
}
