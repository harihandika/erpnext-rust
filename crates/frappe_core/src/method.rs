//! Fungsi whitelist untuk `/api/method/<path>` (FRM-06-002). Port dari `frappe.whitelist` dan `frappe.is_whitelisted`
//! (`frappe/__init__.py`), `execute_cmd`/`is_valid_http_method` (`frappe/handler.py`), `frappe.call`/`get_newargs`,
//! dan validasi tipe argumen `frappe/utils/typing_validations.py`.
//!
//! Modul mendaftarkan fungsi dengan [`Registry::whitelist`](crate::Registry::whitelist):
//!
//! ```ignore
//! reg.whitelist("erpnext.x.get_items", Method::new(get_items).methods(&["GET"]));
//! ```
//!
//! Argumen fungsi berupa struct `Deserialize`. Parameter form (teks) dikonversi longgar seperti pydantic mode lax:
//! `"5"` menjadi angka, `"1"`/`"true"` menjadi boolean, dan teks JSON menjadi daftar atau objek. Argumen yang tidak
//! dikenal diabaikan (`get_newargs`); `flags` dan `ignore_permissions` selalu dibuang. Tipe yang salah menghasilkan
//! `FrappeTypeError` (HTTP 417). Fungsi tanpa argumen memakai `()`, dan `Row` menerima semua argumen apa adanya.
//!
//! Belum: hook `override_whitelisted_methods`, Server Script `_api`, `run_doc_method`, rate limit, dan judul pesan
//! "Method Not Allowed". Sanitasi argumen Guest lebih ketat dari `sanitize_html_payload`: semua tag di-escape.

use std::fmt;
use std::sync::Arc;

use frappe_meta::DocType;
use frappe_meta::serde::de::{DeserializeOwned, DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor};
use frappe_meta::serde::{Deserializer, Serialize};
use frappe_meta::serde_json::{self, Error as JsonError, Map, Number, Value};

use crate::document::{self, Controller};
use crate::permissions::{self, ADMINISTRATOR, GUEST, Perm};
use crate::store::{self, Row};
use crate::{Ctx, Error, Registry, Result, scheduler, single};

type Call = dyn Fn(&mut Ctx<'_>, &str, Row) -> Result<Value> + Send + Sync;

/// Fungsi whitelist (`@frappe.whitelist(...)`) beserta aturannya.
#[derive(Clone)]
pub struct Method {
    call: Arc<Call>,
    methods: Vec<&'static str>,
    allow_guest: bool,
    xss_safe: bool,
    allow_website_user: bool,
}

impl fmt::Debug for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Method")
            .field("methods", &self.methods)
            .field("allow_guest", &self.allow_guest)
            .field("xss_safe", &self.xss_safe)
            .field("allow_website_user", &self.allow_website_user)
            .finish_non_exhaustive()
    }
}

impl Method {
    /// `@frappe.whitelist()`: bisa dipanggil user yang login dengan GET, POST, PUT, DELETE, atau QUERY.
    pub fn new<A, R>(f: impl Fn(&mut Ctx<'_>, A) -> Result<R> + Send + Sync + 'static) -> Method
    where
        A: DeserializeOwned + 'static,
        R: Serialize + 'static,
    {
        let call = erase(move |ctx, path, args| {
            let args = parse_args::<A>(path, args)?;
            Ok(serde_json::to_value(f(ctx, args)?)?)
        });
        Method {
            call,
            methods: vec!["GET", "POST", "PUT", "DELETE", "QUERY"],
            allow_guest: false,
            xss_safe: false,
            allow_website_user: false,
        }
    }

    /// `methods=[...]`: metode HTTP yang diizinkan. GET otomatis mengizinkan QUERY.
    pub fn methods(mut self, methods: &[&'static str]) -> Method {
        self.methods = methods.to_vec();
        if methods.contains(&"GET") && !methods.contains(&"QUERY") {
            self.methods.push("QUERY");
        }
        self
    }

    /// `allow_guest=True`: Guest dan Website User boleh memanggil. Argumen teks dari Guest disanitasi kecuali
    /// [`Method::xss_safe`].
    pub fn allow_guest(mut self) -> Method {
        self.allow_guest = true;
        self
    }

    /// `xss_safe=True`: argumen Guest tidak disanitasi.
    pub fn xss_safe(mut self) -> Method {
        self.xss_safe = true;
        self
    }

    /// `allow_website_user=True`: Website User boleh memanggil walau app memakai `enforce_website_user_check`.
    pub fn allow_website_user(mut self) -> Method {
        self.allow_website_user = true;
        self
    }
}

/// Menetapkan tanda tangan closure (lifetime argumen yang higher-ranked) sebelum menjadi `dyn Fn`.
fn erase<F>(f: F) -> Arc<Call>
where
    F: Fn(&mut Ctx<'_>, &str, Row) -> Result<Value> + Send + Sync + 'static,
{
    Arc::new(f)
}

type DocCall = dyn Fn(&mut Ctx<'_>, &mut Row, Value) -> Result<Value> + Send + Sync;

/// Method controller yang di-`@frappe.whitelist()` ([`crate::Registry::doc_method`]), dipanggil dari form lewat
/// `run_doc_method`. Perubahan pada dokumen dikembalikan ke form di `docs`; menyimpannya urusan method.
#[derive(Clone)]
pub struct DocMethod {
    call: Arc<DocCall>,
    methods: Vec<&'static str>,
}

impl fmt::Debug for DocMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DocMethod")
            .field("methods", &self.methods)
            .finish_non_exhaustive()
    }
}

impl DocMethod {
    /// Method atas dokumen sebagai [`Row`] (baris anak di dalamnya); argumen kedua `args` permintaan.
    pub fn new(
        f: impl Fn(&mut Ctx<'_>, &mut Row, Value) -> Result<Value> + Send + Sync + 'static,
    ) -> DocMethod {
        DocMethod {
            call: Arc::new(f),
            methods: vec!["GET", "POST", "PUT", "DELETE", "QUERY"],
        }
    }

    /// Method atas struct controller `T`.
    pub fn typed<T, R>(
        f: impl Fn(&mut Ctx<'_>, &mut T, Value) -> Result<R> + Send + Sync + 'static,
    ) -> DocMethod
    where
        T: Controller,
        R: Serialize,
    {
        DocMethod::new(move |ctx, row, args| {
            let mut doc: T = document::from_row(std::mem::take(row))?;
            let out = f(ctx, &mut doc, args)?;
            *row = document::to_row(&doc)?;
            Ok(serde_json::to_value(out)?)
        })
    }

    /// `methods=[...]`: metode HTTP yang diizinkan.
    pub fn methods(mut self, methods: &[&'static str]) -> DocMethod {
        self.methods = methods.to_vec();
        self
    }
}

/// Mendaftarkan `run_doc_method` (juga dengan path lengkapnya).
pub fn register(reg: &mut Registry) {
    for path in ["run_doc_method", "frappe.handler.run_doc_method"] {
        reg.whitelist(path, Method::new(run_doc_method));
    }
}

/// Argumen teks JSON diurai (`frappe.parse_json`); teks lain dipakai apa adanya.
fn parsed(value: &Value) -> Value {
    match value {
        Value::String(text) => serde_json::from_str(text).unwrap_or_else(|_| value.clone()),
        other => other.clone(),
    }
}

/// DocType dan nama method yang dituju permintaan `run_doc_method`, untuk memilih server yang melayaninya.
pub fn doc_method_target(args: &Row) -> Option<(String, String)> {
    let method = args.get("method")?.as_str()?.to_string();
    let dt = args.get("dt").and_then(Value::as_str).filter(|d| !d.is_empty());
    let doctype = match dt {
        Some(dt) => dt.to_string(),
        None => parsed(args.get("docs")?).get("doctype")?.as_str()?.to_string(),
    };
    Some((doctype, method))
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// Dokumen tujuan `run_doc_method`: dibaca dari database (`dt`/`dn`), atau dari form (`docs`) dengan izin baca
/// dan cek konflik `modified` (`check_if_latest`).
fn target_document<'a>(ctx: &mut Ctx<'a>, args: &Row) -> Result<(&'a DocType, Row)> {
    if let Some(dt) = args.get("dt").and_then(Value::as_str).filter(|d| !d.is_empty()) {
        let dn = match args.get("dn") {
            None | Some(Value::Null) => dt.to_string(),
            Some(Value::String(s)) if s.is_empty() => dt.to_string(),
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) if n.is_i64() => n.to_string(),
            Some(_) => return Err(Error::validation("'dn' must be a string or an integer")),
        };
        let meta = ctx.doctype(dt)?;
        let row = document::load(ctx, meta, &dn)?.ok_or_else(|| Error::not_found(dt, &dn))?;
        permissions::check_row(ctx, meta, &row, Perm::Read)?;
        return Ok((meta, row));
    }
    let Some(Value::Object(row)) = args.get("docs").map(parsed) else {
        return Err(Error::validation("docs must be a document"));
    };
    let meta = ctx.doctype(text(&row, "doctype"))?;
    let name = text(&row, "name").to_string();
    let local = name.is_empty() || row.get("__islocal").is_some_and(|v| crate::num::cint(v, 0) != 0);
    let stored = if meta.issingle {
        Some(single::load_row(ctx, meta)?)
    } else if name.is_empty() {
        None
    } else {
        store::get(ctx.store, &meta.name, &name)?
    };
    match &stored {
        Some(db) => permissions::check(ctx, &meta.name, Perm::Read, Some(db))?,
        None if !local => return Err(Error::not_found(&meta.name, &name)),
        None => permissions::check_row(ctx, meta, &row, Perm::Read)?,
    }
    let modified = |r: &Row| r.get("modified").cloned().unwrap_or(Value::Null);
    if !local && stored.as_ref().is_some_and(|db| modified(db) != modified(&row)) {
        return Err(Error::Conflict {
            doctype: meta.name.clone(),
            name,
        });
    }
    Ok((meta, row))
}

/// `frappe.handler.run_doc_method`: jalankan method controller yang di-whitelist atas satu dokumen. Dokumen
/// sesudahnya (disaring menurut `permlevel`) masuk `docs` respons.
fn run_doc_method(ctx: &mut Ctx<'_>, args: Row) -> Result<Value> {
    let name = text(&args, "method").to_string();
    let (meta, mut row) = target_document(ctx, &args)?;
    let registry = ctx.registry;
    let method = registry.doc_method_for(&meta.name, &name).ok_or_else(|| {
        Error::PermissionDenied(format!("Function <strong>{name}</strong> is not whitelisted."))
    })?;
    if let Some(http) = &ctx.request_method {
        if !method.methods.contains(&http.as_str()) {
            return Err(not_permitted());
        }
    }
    let blank = |v: &&Value| v.is_null() || v.as_str() == Some("");
    let params = args
        .get("args")
        .filter(|v| !blank(v))
        .or_else(|| args.get("arg"))
        .map_or(Value::Null, parsed);
    row.entry("doctype")
        .or_insert_with(|| Value::from(meta.name.as_str()));
    let response = (method.call)(ctx, &mut row, params)?;
    permissions::apply_fieldlevel_read_permissions(ctx, meta, &mut row)?;
    row.insert("doctype".into(), Value::from(meta.name.as_str()));
    ctx.response_docs.push(Value::Object(row));
    Ok(response)
}

fn not_permitted() -> Error {
    Error::PermissionDenied("Not permitted".into())
}

/// `is_website_user`: `user_type` Website User. Administrator selalu System User.
fn is_website_user(ctx: &mut Ctx<'_>) -> Result<bool> {
    let user = ctx.user.clone();
    if user == ADMINISTRATOR {
        return Ok(false);
    }
    Ok(store::get(ctx.store, "User", &user)?
        .is_some_and(|u| u.get("user_type").and_then(Value::as_str) == Some("Website User")))
}

/// `execute_cmd`: jalankan fungsi whitelist `path` dengan argumen `frappe.form_dict` untuk permintaan `http_method`.
/// Urutan cek sama dengan Frappe: fungsi ada ("Method not found"), app tidak dinonaktifkan, Guest hanya untuk
/// `allow_guest`, Website User ditolak bila app memakai `enforce_website_user_check`, lalu metode HTTP.
pub fn execute(ctx: &mut Ctx<'_>, path: &str, http_method: &str, mut args: Row) -> Result<Value> {
    let registry = ctx.registry;
    let method = registry
        .method(path)
        .ok_or_else(|| Error::validation("Method not found"))?;
    let app = path.split('.').next().unwrap_or_default();
    if scheduler::disabled_apps(ctx)?.iter().any(|a| a == app) {
        return Err(Error::validation_kind(
            "AppDisabledError",
            format!("App {app} is disabled on this site"),
        ));
    }
    let guest = ctx.user == GUEST;
    if guest && !method.allow_guest {
        return Err(Error::PermissionDenied(format!(
            "<p>You are not permitted to access this resource. Login to access</p>\
             <div>Function <strong>{path}</strong> is not whitelisted.</div>"
        )));
    }
    if !(method.allow_guest || method.allow_website_user)
        && registry.enforces_website_user_check(app)
        && is_website_user(ctx)?
    {
        return Err(Error::PermissionDenied(format!(
            "Function <strong>{path}</strong> is not available to Website Users."
        )));
    }
    if guest && !method.xss_safe {
        args.values_mut().for_each(sanitize);
    }
    if !method.methods.contains(&http_method) {
        return Err(not_permitted());
    }
    for key in ["cmd", "flags", "ignore_permissions"] {
        args.remove(key);
    }
    let outer = ctx.request_method.replace(http_method.to_string());
    let out = (method.call)(ctx, path, args);
    ctx.request_method = outer;
    out
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// `sanitize_html_payload`, versi ketat: teks yang memuat `<` di-escape; teks JSON disanitasi di dalamnya agar tetap
/// bisa diurai.
fn sanitize(value: &mut Value) {
    match value {
        Value::String(text) if text.contains('<') => match serde_json::from_str::<Value>(text) {
            Ok(mut inner @ (Value::Object(_) | Value::Array(_))) => {
                sanitize(&mut inner);
                *text = inner.to_string();
            }
            _ => *text = escape_html(text),
        },
        Value::Array(items) => items.iter_mut().for_each(sanitize),
        Value::Object(map) => map.values_mut().for_each(sanitize),
        _ => {}
    }
}

/// Argumen bertipe dari `frappe.form_dict` (`transform_parameter_types`). Error berupa `FrappeTypeError`, mis.
/// "Argument 'limit' in 'app.get' should be of type 'int' but got 'str' instead."
pub fn parse_args<A: DeserializeOwned>(path: &str, args: Row) -> Result<A> {
    let lax = Lax {
        value: Value::Object(args),
        path: Some(path.to_string()),
    };
    A::deserialize(lax).map_err(|e| {
        let message = e.to_string();
        let message = if message.starts_with("Argument '") {
            message
        } else {
            format!("Invalid arguments for '{path}': {message}")
        };
        Error::validation_kind("FrappeTypeError", message)
    })
}

/// Nilai argumen dengan konversi longgar. `path` hanya diisi di tingkat teratas, untuk pesan error per argumen.
struct Lax {
    value: Value,
    path: Option<String>,
}

fn lax(value: Value) -> Lax {
    Lax { value, path: None }
}

/// Nama tipe Python untuk pesan error.
fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_i64() || n.is_u64() => "int",
        Value::Number(_) => "float",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

fn mismatch(expected: &str, got: &Value) -> JsonError {
    JsonError::custom(format!(
        "should be of type '{expected}' but got '{}' instead.",
        type_name(got)
    ))
}

/// Bilangan bulat dari angka tanpa pecahan, boolean, atau teks angka.
fn integer(value: &Value) -> Option<Value> {
    match value {
        Value::Number(n) if n.is_i64() || n.is_u64() => Some(value.clone()),
        Value::Number(n) => n
            .as_f64()
            .filter(|x| x.fract() == 0.0 && x.abs() < 9.0e15)
            .map(|x| Value::from(x as i64)),
        Value::Bool(b) => Some(Value::from(i64::from(*b))),
        Value::String(s) => {
            let s = s.trim();
            s.parse::<i64>()
                .map(Value::from)
                .or_else(|_| s.parse::<u64>().map(Value::from))
                .ok()
        }
        _ => None,
    }
}

/// Bilangan dari angka, boolean, atau teks angka.
fn float(value: &Value) -> Option<Value> {
    match value {
        Value::Number(_) => Some(value.clone()),
        Value::Bool(b) => Some(Value::from(u8::from(*b))),
        Value::String(s) => s
            .trim()
            .parse::<f64>()
            .ok()
            .and_then(Number::from_f64)
            .map(Value::Number),
        _ => None,
    }
}

/// Boolean dari boolean, angka (bukan nol), atau teks seperti pydantic (`1`, `true`, `yes`, `on`, ...).
fn boolean(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_f64().map(|x| x != 0.0),
        Value::String(s) => match s.trim().to_lowercase().as_str() {
            "1" | "true" | "t" | "yes" | "y" | "on" => Some(true),
            "0" | "false" | "f" | "no" | "n" | "off" => Some(false),
            other => other.parse::<f64>().ok().map(|x| x != 0.0),
        },
        _ => None,
    }
}

impl Lax {
    /// Teks JSON berisi daftar atau objek diurai; nilai lain tetap.
    fn structured(self) -> Value {
        match self.value {
            Value::String(text) => match serde_json::from_str::<Value>(&text) {
                Ok(v @ (Value::Array(_) | Value::Object(_))) => v,
                _ => Value::String(text),
            },
            other => other,
        }
    }
}

macro_rules! lax_int {
    ($($method:ident)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> std::result::Result<V::Value, JsonError> {
            match integer(&self.value) {
                Some(n) => n.$method(visitor),
                None => Err(mismatch("int", &self.value)),
            }
        }
    )*};
}

macro_rules! lax_float {
    ($($method:ident)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> std::result::Result<V::Value, JsonError> {
            match float(&self.value) {
                Some(n) => n.$method(visitor),
                None => Err(mismatch("float", &self.value)),
            }
        }
    )*};
}

macro_rules! plain {
    ($($method:ident)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> std::result::Result<V::Value, JsonError> {
            self.value.$method(visitor)
        }
    )*};
}

impl<'de> Deserializer<'de> for Lax {
    type Error = JsonError;

    plain!(deserialize_any deserialize_char deserialize_bytes deserialize_byte_buf deserialize_identifier
        deserialize_ignored_any);
    lax_int!(deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64 deserialize_u8 deserialize_u16
        deserialize_u32 deserialize_u64);
    lax_float!(deserialize_f32 deserialize_f64);

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> std::result::Result<V::Value, JsonError> {
        match boolean(&self.value) {
            Some(b) => visitor.visit_bool(b),
            None => Err(mismatch("bool", &self.value)),
        }
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> std::result::Result<V::Value, JsonError> {
        self.deserialize_string(visitor)
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> std::result::Result<V::Value, JsonError> {
        match self.value {
            Value::String(s) => visitor.visit_string(s),
            other => Err(mismatch("str", &other)),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> std::result::Result<V::Value, JsonError> {
        match self.value {
            Value::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    /// `()`: fungsi tanpa argumen menerima form apa pun.
    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> std::result::Result<V::Value, JsonError> {
        visitor.visit_unit()
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> std::result::Result<V::Value, JsonError> {
        visitor.visit_unit()
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> std::result::Result<V::Value, JsonError> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> std::result::Result<V::Value, JsonError> {
        match self.structured() {
            Value::Array(items) => visitor.visit_seq(LaxSeq(items.into_iter())),
            other => Err(mismatch("list", &other)),
        }
    }

    fn deserialize_tuple<V: Visitor<'de>>(
        self,
        _len: usize,
        visitor: V,
    ) -> std::result::Result<V::Value, JsonError> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> std::result::Result<V::Value, JsonError> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> std::result::Result<V::Value, JsonError> {
        let path = self.path.clone();
        match self.structured() {
            Value::Object(map) => visitor.visit_map(LaxMap {
                entries: map.into_iter(),
                value: None,
                path,
            }),
            other => Err(mismatch("dict", &other)),
        }
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> std::result::Result<V::Value, JsonError> {
        self.deserialize_map(visitor)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> std::result::Result<V::Value, JsonError> {
        self.value.deserialize_enum(name, variants, visitor)
    }
}

struct LaxSeq(std::vec::IntoIter<Value>);

impl<'de> SeqAccess<'de> for LaxSeq {
    type Error = JsonError;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> std::result::Result<Option<T::Value>, JsonError> {
        self.0.next().map(|v| seed.deserialize(lax(v))).transpose()
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.0.len())
    }
}

struct LaxMap {
    entries: <Map<String, Value> as IntoIterator>::IntoIter,
    value: Option<(String, Value)>,
    path: Option<String>,
}

impl<'de> MapAccess<'de> for LaxMap {
    type Error = JsonError;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> std::result::Result<Option<K::Value>, JsonError> {
        let Some((key, value)) = self.entries.next() else {
            return Ok(None);
        };
        let out = seed.deserialize(lax(Value::String(key.clone())))?;
        self.value = Some((key, value));
        Ok(Some(out))
    }

    fn next_value_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> std::result::Result<T::Value, JsonError> {
        let Some((key, value)) = self.value.take() else {
            return Err(JsonError::custom("argument value is missing"));
        };
        seed.deserialize(lax(value)).map_err(|e| match &self.path {
            Some(path) => JsonError::custom(format!("Argument '{key}' in '{path}' {e}")),
            None => e,
        })
    }
}

#[cfg(test)]
mod tests {
    use frappe_meta::serde::Deserialize;
    use frappe_meta::serde_json::json;

    use super::*;

    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(crate = "frappe_meta::serde")]
    struct Args {
        name: String,
        #[serde(default)]
        limit: i64,
        #[serde(default)]
        rate: f64,
        #[serde(default)]
        is_root: bool,
        #[serde(default)]
        parent: Option<String>,
        #[serde(default)]
        fields: Vec<String>,
    }

    fn args(v: Value) -> Result<Args> {
        parse_args("app.mod.fn", v.as_object().cloned().unwrap_or_default())
    }

    fn message(r: Result<Args>) -> String {
        r.err().map(|e| e.to_string()).unwrap_or_default()
    }

    #[test]
    fn form_text_like_pydantic_lax() -> Result<()> {
        let parsed = args(
            json!({"name": "A", "limit": " 5 ", "rate": "2.5", "is_root": "false",
            "parent": null, "fields": "[\"a\", \"b\"]", "cmd": "x"}),
        )?;
        let expected = Args {
            name: "A".into(),
            limit: 5,
            rate: 2.5,
            is_root: false,
            parent: None,
            fields: vec!["a".into(), "b".into()],
        };
        assert_eq!(parsed, expected);
        let typed = args(json!({"name": "B", "limit": 3.0, "is_root": 1, "fields": ["x"]}))?;
        assert_eq!(
            (typed.limit, typed.is_root, typed.fields),
            (3, true, vec!["x".to_string()])
        );
        Ok(())
    }

    #[test]
    fn wrong_types_name_the_argument() {
        assert_eq!(
            message(args(json!({"name": "A", "limit": "lima"}))),
            "Argument 'limit' in 'app.mod.fn' should be of type 'int' but got 'str' instead."
        );
        assert_eq!(
            message(args(json!({"name": 5}))),
            "Argument 'name' in 'app.mod.fn' should be of type 'str' but got 'int' instead."
        );
        assert_eq!(
            message(args(json!({"name": "A", "fields": [1]}))),
            "Argument 'fields' in 'app.mod.fn' should be of type 'str' but got 'int' instead."
        );
        assert_eq!(
            message(args(json!({"name": "A", "is_root": "mungkin"}))),
            "Argument 'is_root' in 'app.mod.fn' should be of type 'bool' but got 'str' instead."
        );
        assert_eq!(
            message(args(json!({"limit": 1}))),
            "Invalid arguments for 'app.mod.fn': missing field `name`"
        );
        assert!(matches!(args(json!({})), Err(Error::Validation { kind, .. }) if kind == "FrappeTypeError"));
    }

    #[test]
    fn guest_text_is_escaped_but_json_still_parses() {
        let mut v = json!({"a": "<img src=x onerror=alert(1)>", "b": "[\"<b>x</b>\"]", "c": "aman & biasa"});
        v.as_object_mut()
            .into_iter()
            .flat_map(|m| m.values_mut())
            .for_each(sanitize);
        assert_eq!(v["a"], json!("&lt;img src=x onerror=alert(1)&gt;"));
        assert_eq!(v["b"], json!("[\"&lt;b&gt;x&lt;/b&gt;\"]"));
        assert_eq!(v["c"], json!("aman & biasa"), "teks tanpa tag tidak diubah");
    }
}
