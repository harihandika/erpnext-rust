//! Penamaan dokumen (FRM-04-004). Port dari `frappe/model/naming.py`.
//!
//! Urutan sama dengan `set_new_name`: nama di-reset (kecuali `Prompt`), amend `NAMA-1`, Single = nama DocType,
//! hook `autoname` controller, aturan `autoname` DocType, lalu hash. Document Naming Rule belum didukung.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

use frappe_meta::DocType;
use frappe_meta::chrono::{Datelike, NaiveDateTime, Timelike};
use frappe_meta::serde_json::Value;

use crate::context::Ctx;
use crate::store::{self, Row};
use crate::{Error, Result};

const BASE32HEX: &[u8; 32] = b"0123456789abcdefghijklmnopqrstuv";

/// Nama acak 10 karakter seperti `make_autoname("hash")`: 1 karakter acak, 3 karakter waktu (desidetik),
/// 6 karakter acak, alfabet base32hex huruf kecil.
pub fn hash_name(now: NaiveDateTime) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = RandomState::new().build_hasher();
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    h.write_i64(now.and_utc().timestamp_micros());
    let mut random = h.finish();
    let ts = (now.and_utc().timestamp_millis() / 100).rem_euclid(32_i64.pow(4));
    let mut out = String::with_capacity(10);
    let mut push = |v: u64| out.push(char::from(BASE32HEX[usize::try_from(v & 31).unwrap_or(0)]));
    push(random);
    random >>= 5;
    for shift in [10, 5, 0] {
        push(u64::try_from(ts >> shift).unwrap_or(0));
    }
    for _ in 0..6 {
        push(random);
        random >>= 5;
    }
    out
}

/// Minggu ISO yang dibuat berurutan di awal/akhir tahun (`determine_consecutive_week_number`).
fn week_number(t: NaiveDateTime) -> String {
    let w = t.iso_week().week();
    match (t.month(), w) {
        (1, w) if w >= 52 => "00".into(),
        (12, w) if w <= 1 => "53".into(),
        (_, w) => format!("{w:02}"),
    }
}

fn part_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && n.as_i64().is_none() => format!("{f:.0}"),
            _ => n.to_string(),
        },
        other => other.to_string().trim().to_string(),
    }
}

/// Setara `parse_naming_series(parts, doc=row)`: bagian dipisah `.`; `#...` = nomor urut (prefix = teks
/// sebelumnya), `YY`/`MM`/`DD`/`YYYY`/`JJJ`/`WW`/`timestamp` = tanggal, `{field}` atau nama field = nilai field.
pub fn parse_series(ctx: &mut Ctx<'_>, parts: &[&str], row: &Row) -> Result<String> {
    let mut name = String::new();
    let mut series_set = false;
    let today = ctx.now();
    for &e in parts.iter().filter(|e| !e.is_empty()) {
        let part = if e.starts_with('#') {
            if series_set {
                String::new()
            } else {
                series_set = true;
                let n = ctx.store.next_series(&name)?;
                format!("{n:0width$}", width = e.len())
            }
        } else if let Some(parser) = ctx.registry.naming_var_for(e) {
            parser(ctx, row, e)?
        } else {
            match e {
                "YY" => today.format("%y").to_string(),
                "MM" => today.format("%m").to_string(),
                "DD" => today.format("%d").to_string(),
                "YYYY" => today.format("%Y").to_string(),
                "JJJ" => today.format("%j").to_string(),
                "WW" => week_number(today),
                "timestamp" if today.nanosecond() == 0 => today.format("%Y-%m-%d %H:%M:%S").to_string(),
                "timestamp" => today.format("%Y-%m-%d %H:%M:%S%.6f").to_string(),
                _ if e.starts_with('{') || row.contains_key(e) => {
                    let key = e.replace(['{', '}'], "");
                    part_text(row.get(&key).unwrap_or(&Value::Null))
                }
                _ => e.to_string(),
            }
        };
        name.push_str(&part);
    }
    Ok(name)
}

/// Setara `make_autoname(key, doc=row)`; `key` tanpa `#` diberi `.#####`.
pub fn make_autoname(ctx: &mut Ctx<'_>, key: &str, row: &Row) -> Result<String> {
    if key == "hash" {
        return Ok(hash_name(ctx.now()));
    }
    let mut series = key.to_string();
    if !series.contains('#') {
        series.push_str(".#####");
    }
    if !series.contains(".#") {
        return Err(Error::validation_kind(
            "InvalidNamingSeriesError",
            format!("Invalid naming series {series}: dot (.) missing before the numeric placeholders"),
        ));
    }
    let parts: Vec<&str> = series.split('.').collect();
    parse_series(ctx, &parts, row)
}

/// `-.###` menjadi `.-.###` agar `{field}-.###` dan `{field}.-.###` sama-sama didukung.
fn normalize_dash_series(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    let bytes = s.as_bytes();
    for (i, ch) in s.char_indices() {
        let starts = bytes[i..].starts_with(b"-.#") && (i == 0 || bytes[i - 1] != b'.');
        if starts {
            out.push('.');
        }
        out.push(ch);
    }
    out
}

/// Mengganti setiap `{param}` dengan hasil `parse_series([param])`.
fn replace_braced(ctx: &mut Ctx<'_>, text: &str, row: &Row) -> Result<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        let Some(len) = rest[start..].find('}') else { break };
        let inner = &rest[start + 1..start + len];
        let valid = !inner.is_empty() && inner.chars().all(|c| c.is_alphanumeric() || " _|#".contains(c));
        out.push_str(&rest[..start]);
        if valid {
            out.push_str(&parse_series(ctx, &[inner], row)?);
        } else {
            out.push_str(&rest[start..=start + len]);
        }
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Langkah awal penamaan dokumen baru. Mengembalikan `true` bila nama sudah final (amend atau Single),
/// sehingga hook `autoname` dan aturan DocType dilewati.
pub fn prepare(ctx: &mut Ctx<'_>, meta: &DocType, row: &mut Row) -> Result<bool> {
    let autoname = meta.autoname.as_deref().unwrap_or("").to_lowercase();
    if autoname != "prompt" && autoname != "uuid" {
        row.insert("name".into(), Value::String(String::new()));
    }
    let amended_from = text(row, "amended_from").to_string();
    if !amended_from.is_empty() {
        // Aturan default "Amend Counter"; "Default Naming" (Amended Document Naming Settings) belum didukung.
        let prev = store::get(ctx.store, &meta.name, &amended_from)?;
        let name = if prev.as_ref().is_none_or(|p| text(p, "amended_from").is_empty()) {
            format!("{amended_from}-1")
        } else {
            let (prefix, n) = amended_from
                .rsplit_once('-')
                .unwrap_or(("", amended_from.as_str()));
            format!("{prefix}-{}", crate::num::cint(&Value::String(n.into()), 0) + 1)
        };
        row.insert("name".into(), Value::String(name));
        return Ok(true);
    }
    if meta.issingle {
        row.insert("name".into(), Value::String(meta.name.clone()));
        return Ok(true);
    }
    Ok(false)
}

/// Langkah akhir: terapkan aturan `autoname` DocType bila nama masih kosong, fallback hash, lalu validasi.
pub fn finish(ctx: &mut Ctx<'_>, meta: &DocType, row: &mut Row) -> Result<()> {
    if text(row, "name").is_empty() {
        let autoname = meta.autoname.clone().unwrap_or_default();
        let lower = autoname.to_lowercase();
        let name = if let Some(field) = lower.strip_prefix("field:").map(|_| autoname[6..].trim()) {
            let v = part_text(row.get(field).unwrap_or(&Value::Null))
                .trim()
                .to_string();
            if v.is_empty() {
                let label = meta.field(field).map_or(field, |f| f.title());
                return Err(Error::validation(format!("{label} is required")));
            }
            v
        } else if lower.starts_with("naming_series:") {
            let series = naming_series(meta, row)?;
            row.insert("naming_series".into(), Value::String(series.clone()));
            make_autoname(ctx, &format!("{series}.#####"), row)?
        } else if lower.starts_with("prompt") {
            return Err(Error::validation("Please set the document name"));
        } else if let Some(pattern) = lower.strip_prefix("format:").map(|_| &autoname[7..]) {
            let name = replace_braced(ctx, &normalize_dash_series(pattern), row)?;
            if name.contains('#') && !name.contains('{') {
                make_autoname(ctx, &name, row)?
            } else {
                name
            }
        } else if autoname.contains('#') {
            let with_params = replace_braced(ctx, &autoname, row)?;
            make_autoname(ctx, &normalize_dash_series(&with_params), row)?
        } else if lower == "autoincrement" {
            ctx.store.next_sequence(&meta.name)?.to_string()
        } else if lower == "uuid" {
            return Err(Error::validation(format!("autoname {autoname} belum didukung")));
        } else {
            String::new()
        };
        let name = if name.is_empty() {
            hash_name(ctx.now())
        } else {
            name
        };
        row.insert("name".into(), Value::String(name));
    }
    let name = text(row, "name").trim().to_string();
    validate_name(meta, &name)?;
    row.insert("name".into(), Value::String(name));
    Ok(())
}

/// Nilai `naming_series` dokumen, atau pilihan pertama yang tidak kosong (`get_default_naming_series`).
fn naming_series(meta: &DocType, row: &Row) -> Result<String> {
    let current = text(row, "naming_series");
    if !current.is_empty() {
        return Ok(current.to_string());
    }
    meta.field("naming_series")
        .and_then(|f| f.options.as_deref())
        .and_then(|o| o.lines().map(str::trim).find(|l| !l.is_empty()))
        .map(str::to_string)
        .ok_or_else(|| Error::validation("Naming Series mandatory"))
}

/// Setara `validate_name`.
pub fn validate_name(meta: &DocType, name: &str) -> Result<()> {
    let err = |m: String| Error::validation_kind("NameError", m);
    if name.is_empty() {
        return Err(err(format!("No Name Specified for {}", meta.name)));
    }
    if name.starts_with(&format!("New {}", meta.name)) {
        return Err(err(
            "There were some errors setting the name, please contact the administrator".into(),
        ));
    }
    if !meta.issingle && name == meta.name && name != "DocType" {
        return Err(err(format!("Name of {} cannot be {name}", meta.name)));
    }
    if name.contains(['<', '>']) {
        return Err(err("Name cannot contain special characters like '<', '>'".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use frappe_meta::chrono::NaiveDate;
    use frappe_meta::serde_json::json;

    use super::*;
    use crate::context::Registry;
    use crate::store::MemoryStore;

    fn fixed() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 21)
            .and_then(|d| d.and_hms_opt(9, 30, 0))
            .unwrap_or_default()
    }

    fn meta(autoname: &str) -> DocType {
        DocType::from_json(
            &json!({"name": "Thing", "autoname": autoname, "fields": [
            {"fieldname": "naming_series", "fieldtype": "Select", "options": "\nTH-.YYYY.-\nX-"},
            {"fieldname": "title", "fieldtype": "Data", "label": "Title"}]})
            .to_string(),
        )
        .expect("meta")
    }

    fn name_for(ctx: &mut Ctx<'_>, autoname: &str, row: Value) -> Result<String> {
        let mut row = row.as_object().cloned().unwrap_or_default();
        let m = meta(autoname);
        prepare(ctx, &m, &mut row)?;
        finish(ctx, &m, &mut row)?;
        Ok(text(&row, "name").to_string())
    }

    #[test]
    fn autoname_rules() -> Result<()> {
        let (mut store, reg) = (MemoryStore::default(), Registry::default());
        let mut ctx = Ctx::new(&mut store, &reg, "Administrator");
        ctx.clock = fixed;
        let c = &mut ctx;
        assert_eq!(name_for(c, "naming_series:", json!({}))?, "TH-2026-00001");
        assert_eq!(
            name_for(c, "naming_series:", json!({"naming_series": "TH-.YYYY.-"}))?,
            "TH-2026-00002"
        );
        assert_eq!(name_for(c, "field:title", json!({"title": " Alpha "}))?, "Alpha");
        assert!(matches!(
            name_for(c, "field:title", json!({})),
            Err(Error::Validation { ref message, .. }) if message == "Title is required"
        ));
        assert_eq!(name_for(c, "QG-.#####", json!({}))?, "QG-00001");
        assert_eq!(name_for(c, "{title}-.###", json!({"title": "AB"}))?, "AB-001");
        assert_eq!(
            name_for(c, "format:LOG-{MM}-{title}-{####}", json!({"title": "z"}))?,
            "LOG-12-z-0001"
        );
        assert_eq!(name_for(c, "Prompt", json!({"name": "Manual"}))?, "Manual");
        assert!(name_for(c, "Prompt", json!({})).is_err());
        let h = name_for(c, "hash", json!({"name": "ignored"}))?;
        assert_eq!(h.len(), 10);
        assert!(h.bytes().all(|b| BASE32HEX.contains(&b)));
        assert_ne!(h, name_for(c, "", json!({}))?, "hash names are unique");
        assert_eq!(
            name_for(c, "hash", json!({"amended_from": "SO-0001"}))?,
            "SO-0001-1"
        );
        Ok(())
    }

    #[test]
    fn week_numbers_are_consecutive() {
        let d = |y, m, day| {
            NaiveDate::from_ymd_opt(y, m, day)
                .and_then(|d| d.and_hms_opt(0, 0, 0))
                .unwrap_or_default()
        };
        assert_eq!(
            week_number(d(2027, 1, 1)),
            "00",
            "1 Jan 2027 is ISO week 53 of 2026"
        );
        assert_eq!(
            week_number(d(2024, 12, 30)),
            "53",
            "30 Dec 2024 is ISO week 1 of 2025"
        );
        assert_eq!(week_number(d(2026, 6, 15)), "25");
    }
}
