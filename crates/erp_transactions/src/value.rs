//! Akses field dokumen transaksi dalam bentuk JSON (`doc.get(...)` / `doc.set(...)` Frappe).
//!
//! Controller bersama di crate ini bekerja atas `serde_json::Value`, karena struct DocType transaksi
//! (Sales Invoice, Purchase Order, ...) dibangkitkan di crate modul masing-masing. Crate modul mengubah struct-nya
//! ke `Value`, memanggil fungsi di sini, lalu membacanya kembali ([`through_json`]).

use frappe_core::dates::getdate;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde::Serialize;
use frappe_core::meta::serde::de::DeserializeOwned;
use frappe_core::meta::serde_json::{self, Map, Value};
use frappe_core::num::{cint, flt};
use frappe_core::{Ctx, Error, Result, store};

/// Jalankan `f` atas struct DocType crate modul dalam bentuk JSON, lalu baca hasilnya kembali ke struct. Nilai
/// `null` yang ditinggalkan `f` dibuang (juga di baris anak), sama seperti saat dokumen dibaca dari database.
pub fn through_json<T, R>(doc: &mut T, f: impl FnOnce(&mut Value) -> Result<R>) -> Result<R>
where
    T: Serialize + DeserializeOwned,
{
    let mut value = serde_json::to_value(&*doc)?;
    let out = f(&mut value)?;
    if let Some(map) = value.as_object_mut() {
        map.retain(|_, v| !v.is_null());
        for children in map.values_mut().filter_map(Value::as_array_mut) {
            for child in children.iter_mut().filter_map(Value::as_object_mut) {
                child.retain(|_, v| !v.is_null());
            }
        }
    }
    *doc = serde_json::from_value(value)?;
    Ok(out)
}

/// Teks field, `""` bila tidak ada atau bukan teks.
pub fn text<'v>(v: &'v Value, key: &str) -> &'v str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Teks field yang tidak kosong.
pub fn set<'v>(v: &'v Value, key: &str) -> Option<&'v str> {
    Some(text(v, key)).filter(|t| !t.is_empty())
}

/// `flt(doc.get(key))` sebagai `f64` (aritmetika Python, ADR-004).
pub fn float(v: &Value, key: &str) -> f64 {
    v.get(key).map_or(0.0, to_float)
}

/// `flt(value)` sebagai `f64`.
pub fn to_float(v: &Value) -> f64 {
    flt(v).to_string().parse().unwrap_or(0.0)
}

/// `cint(doc.get(key))`.
pub fn int(v: &Value, key: &str) -> i64 {
    v.get(key).map_or(0, |n| cint(n, 0))
}

/// Field Check bernilai benar.
pub fn flag(v: &Value, key: &str) -> bool {
    int(v, key) != 0
}

/// `getdate(doc.get(key))`.
pub fn date(v: &Value, key: &str) -> Option<NaiveDate> {
    v.get(key).and_then(getdate)
}

/// Baris tabel anak.
pub fn rows<'v>(v: &'v Value, key: &str) -> &'v [Value] {
    v.get(key).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// Baris tabel anak untuk diubah; tabel dibuat bila belum ada. `None` hanya bila `v` bukan objek.
pub fn rows_mut<'v>(v: &'v mut Value, key: &str) -> Option<&'v mut Vec<Value>> {
    let entry = v
        .as_object_mut()?
        .entry(key.to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    if !entry.is_array() {
        *entry = Value::Array(Vec::new());
    }
    entry.as_array_mut()
}

/// `doc.set(key, value)`. Tidak berbuat apa-apa bila `v` bukan objek.
pub fn put(v: &mut Value, key: &str, value: impl Into<Value>) {
    if let Some(map) = v.as_object_mut() {
        map.insert(key.to_string(), value.into());
    }
}

/// Tanggal ke nilai field (`YYYY-MM-DD`), atau `null`.
pub fn date_value(date: Option<NaiveDate>) -> Value {
    date.map_or(Value::Null, |d| Value::from(frappe_core::dates::iso(d)))
}

/// `doc.append(table, row)`: baris diberi `idx` berikutnya.
pub fn append(v: &mut Value, table: &str, mut row: Map<String, Value>) {
    if let Some(rows) = rows_mut(v, table) {
        row.insert("idx".into(), Value::from(rows.len() + 1));
        rows.push(Value::Object(row));
    }
}

/// Presisi field `field` DocType `doctype` (`doc.precision(field)`): dari metadata bila DocType terdaftar,
/// selain itu presisi mata uang sistem.
pub fn precision(ctx: &Ctx<'_>, doctype: &str, field: &str) -> u32 {
    if ctx.registry.has(doctype) {
        if let Some(df) = ctx.doctype(doctype).ok().and_then(|m| m.field(field)) {
            return ctx.numbers.precision(df);
        }
    }
    currency_precision(ctx)
}

/// Presisi bawaan field Currency.
pub fn currency_precision(ctx: &Ctx<'_>) -> u32 {
    ctx.numbers
        .currency_precision
        .unwrap_or(ctx.numbers.number_format_precision)
}

/// `flt(value, precision)` dengan metode pembulatan sistem.
pub fn round(ctx: &Ctx<'_>, value: f64, precision: u32) -> f64 {
    frappe_core::float::rounded(value, precision, ctx.numbers.rounding)
}

/// `frappe.db.get_value(doctype, name, field)` sebagai baris, atau `None` bila DocType tidak terdaftar atau
/// dokumen tidak ada.
pub fn record(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Option<Value>> {
    if name.is_empty() || !ctx.registry.has(doctype) {
        return Ok(None);
    }
    Ok(store::get(ctx.store, doctype, name)?.map(Value::Object))
}

/// `frappe.get_cached_doc(doctype).get(field)` untuk Single: nilai tersimpan, atau `default` field bila belum
/// pernah disimpan (setting dibuat saat instalasi dengan nilai default). `Null` bila Single itu tidak terdaftar.
pub fn setting(ctx: &mut Ctx<'_>, doctype: &str, field: &str) -> Result<Value> {
    if !ctx.registry.has(doctype) {
        return Ok(Value::Null);
    }
    let stored = ctx.store.singles(doctype)?;
    if stored.get(field).is_some_and(|v| !v.is_null()) {
        return frappe_core::single::get_value(ctx, doctype, field);
    }
    let default = ctx
        .doctype(doctype)?
        .field(field)
        .and_then(|f| f.default.clone())
        .filter(|d| !d.is_empty());
    Ok(default.map_or(Value::Null, Value::from))
}

/// `cint(frappe.db.get_single_value(doctype, field))`.
pub fn setting_int(ctx: &mut Ctx<'_>, doctype: &str, field: &str) -> Result<i64> {
    Ok(cint(&setting(ctx, doctype, field)?, 0))
}

/// Setting Check bernilai benar.
pub fn setting_flag(ctx: &mut Ctx<'_>, doctype: &str, field: &str) -> Result<bool> {
    Ok(setting_int(ctx, doctype, field)? != 0)
}

/// `frappe.throw(message)`.
pub fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

/// Kebenaran nilai ala Python (`if value:`): `None`, `0`, `""`, daftar/objek kosong bernilai salah. Teks angka dari
/// PostgreSQL (`"0"`, `"0.000"`) tetap dianggap teks, seperti nilai `str` di Python.
pub fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// `frappe.get_cached_doc(doctype, name)` beserta baris anaknya; `None` bila DocType tidak terdaftar atau dokumen
/// tidak ada.
pub fn document(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Option<Value>> {
    if name.is_empty() || !ctx.registry.has(doctype) {
        return Ok(None);
    }
    let meta = ctx.doctype(doctype)?;
    Ok(frappe_core::document::load(ctx, meta, name)?.map(Value::Object))
}

/// `doc.round_floats_in(doc, do_not_round_fields=skip)`: semua field Float/Currency/Percent DocType `doctype` di
/// `row` dibulatkan ke presisinya (field kosong menjadi 0). Tanpa metadata, tidak ada yang berubah.
pub fn round_floats_in(ctx: &Ctx<'_>, doctype: &str, row: &mut Value, skip: &[&str]) {
    if !ctx.registry.has(doctype) {
        return;
    }
    let Ok(meta) = ctx.doctype(doctype) else {
        return;
    };
    for df in &meta.fields {
        if !df.fieldtype.is_float_like() || skip.contains(&df.fieldname.as_str()) {
            continue;
        }
        let value = round(ctx, float(row, &df.fieldname), ctx.numbers.precision(df));
        put(row, &df.fieldname, value);
    }
}
