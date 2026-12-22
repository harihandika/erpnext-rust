//! Serde helper untuk nilai dalam format Frappe.
//!
//! Frappe menyimpan boolean sebagai `0`/`1`, kadang mengirim angka sebagai string, memakai `""` untuk
//! nilai kosong, dan memformat tanggal sebagai `YYYY-MM-DD HH:MM:SS.ffffff` (bukan RFC 3339).
//! Fungsi di sini dipakai lewat `#[serde(with = ...)]` / `deserialize_with`, termasuk oleh kode hasil codegen.

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use rust_decimal::Decimal;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serializer};
use serde_json::Value;

fn value<'de, D: Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
    Value::deserialize(d)
}

fn is_blank(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        _ => false,
    }
}

/// Boolean dari `0`/`1`, `true`/`false`, `"0"`/`"1"`, atau null (= false). Ditulis sebagai `0`/`1`.
pub mod bool_int {
    use super::*;

    /// Membaca boolean gaya Frappe.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
        let v = value(d)?;
        match &v {
            Value::Bool(b) => Ok(*b),
            Value::Number(n) => Ok(n.as_f64().is_some_and(|x| x != 0.0)),
            Value::String(s) => match s.trim() {
                "" | "0" | "false" | "False" => Ok(false),
                "1" | "true" | "True" => Ok(true),
                other => Err(D::Error::custom(format!("bukan boolean: {other:?}"))),
            },
            Value::Null => Ok(false),
            other => Err(D::Error::custom(format!("bukan boolean: {other}"))),
        }
    }

    /// Menulis boolean sebagai `0`/`1`.
    pub fn serialize<S: Serializer>(b: &bool, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u8(u8::from(*b))
    }
}

/// Bilangan bulat dari angka atau string; null atau `""` menjadi 0.
pub mod int {
    use super::*;

    /// Membaca bilangan bulat gaya Frappe.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
        let v = value(d)?;
        if is_blank(&v) {
            return Ok(0);
        }
        match &v {
            Value::Number(n) => n
                .as_i64()
                .or_else(|| n.as_f64().filter(|x| x.fract() == 0.0).map(|x| x as i64))
                .ok_or_else(|| D::Error::custom(format!("bukan bilangan bulat: {n}"))),
            Value::String(s) => s.trim().parse().map_err(D::Error::custom),
            Value::Bool(b) => Ok(i64::from(*b)),
            other => Err(D::Error::custom(format!("bukan bilangan bulat: {other}"))),
        }
    }

    /// Menulis bilangan bulat apa adanya.
    pub fn serialize<S: Serializer>(n: &i64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_i64(*n)
    }
}

/// Desimal (Float, Currency, Percent, Duration, Rating) dari angka atau string, tanpa lewat `f64`.
/// Null atau `""` menjadi 0. Ditulis sebagai string agar presisi tidak hilang.
pub mod decimal {
    use std::str::FromStr;

    use super::*;

    /// Membaca desimal gaya Frappe.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Decimal, D::Error> {
        let v = value(d)?;
        if is_blank(&v) {
            return Ok(Decimal::ZERO);
        }
        let text = match &v {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.trim().to_string(),
            Value::Bool(b) => return Ok(Decimal::from(u8::from(*b))),
            other => return Err(D::Error::custom(format!("bukan angka: {other}"))),
        };
        Decimal::from_str(&text)
            .or_else(|_| Decimal::from_scientific(&text))
            .map_err(|e| D::Error::custom(format!("bukan angka {text:?}: {e}")))
    }

    /// Menulis desimal sebagai string.
    pub fn serialize<S: Serializer>(n: &Decimal, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&n.normalize().to_string())
    }
}

/// String opsional: null atau `""` menjadi `None`; angka diubah ke teks.
pub mod opt_string {
    use super::*;

    /// Membaca string opsional gaya Frappe.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        let v = value(d)?;
        Ok(match v {
            Value::Null => None,
            Value::String(s) if s.is_empty() => None,
            Value::String(s) => Some(s),
            Value::Number(n) => Some(n.to_string()),
            Value::Bool(b) => Some(u8::from(b).to_string()),
            other => Some(other.to_string()),
        })
    }

    /// Menulis `None` sebagai null.
    pub fn serialize<S: Serializer>(v: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(x) => s.serialize_str(x),
            None => s.serialize_none(),
        }
    }
}

const DATE_FMT: &str = "%Y-%m-%d";
const DATETIME_FMT: &str = "%Y-%m-%d %H:%M:%S%.6f";
const TIME_FMT: &str = "%H:%M:%S%.6f";

fn opt_text<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let v = value(d)?;
    if is_blank(&v) {
        return Ok(None);
    }
    match v {
        Value::String(s) => Ok(Some(s.trim().to_string())),
        other => Err(D::Error::custom(format!("bukan teks tanggal/waktu: {other}"))),
    }
}

/// Tanggal opsional `YYYY-MM-DD`.
pub mod opt_date {
    use super::*;

    /// Membaca tanggal; bagian waktu (bila ada) diabaikan.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<NaiveDate>, D::Error> {
        let Some(s) = opt_text(d)? else { return Ok(None) };
        let head = s.get(..10).unwrap_or(&s);
        NaiveDate::parse_from_str(head, DATE_FMT)
            .map(Some)
            .map_err(|e| D::Error::custom(format!("tanggal {s:?}: {e}")))
    }

    /// Menulis `YYYY-MM-DD`.
    pub fn serialize<S: Serializer>(v: &Option<NaiveDate>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(x) => s.serialize_str(&x.format(DATE_FMT).to_string()),
            None => s.serialize_none(),
        }
    }
}

/// Tanggal-waktu opsional `YYYY-MM-DD HH:MM:SS[.ffffff]` (juga menerima pemisah `T`).
pub mod opt_datetime {
    use super::*;

    /// Membaca tanggal-waktu gaya Frappe.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<NaiveDateTime>, D::Error> {
        let Some(s) = opt_text(d)? else { return Ok(None) };
        let norm = s.replacen('T', " ", 1);
        NaiveDateTime::parse_from_str(&norm, "%Y-%m-%d %H:%M:%S%.f")
            .or_else(|_| NaiveDateTime::parse_from_str(&norm, "%Y-%m-%d %H:%M"))
            .or_else(|_| NaiveDate::parse_from_str(&norm, DATE_FMT).map(|d| d.and_time(NaiveTime::MIN)))
            .map(Some)
            .map_err(|e| D::Error::custom(format!("tanggal-waktu {s:?}: {e}")))
    }

    /// Menulis `YYYY-MM-DD HH:MM:SS.ffffff`.
    pub fn serialize<S: Serializer>(v: &Option<NaiveDateTime>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(x) => s.serialize_str(&x.format(DATETIME_FMT).to_string()),
            None => s.serialize_none(),
        }
    }
}

/// Waktu opsional `HH:MM[:SS[.ffffff]]`.
pub mod opt_time {
    use super::*;

    /// Membaca waktu gaya Frappe.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<NaiveTime>, D::Error> {
        let Some(s) = opt_text(d)? else { return Ok(None) };
        NaiveTime::parse_from_str(&s, "%H:%M:%S%.f")
            .or_else(|_| NaiveTime::parse_from_str(&s, "%H:%M"))
            .map(Some)
            .map_err(|e| D::Error::custom(format!("waktu {s:?}: {e}")))
    }

    /// Menulis `HH:MM:SS.ffffff`.
    pub fn serialize<S: Serializer>(v: &Option<NaiveTime>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(x) => s.serialize_str(&x.format(TIME_FMT).to_string()),
            None => s.serialize_none(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    use super::*;

    #[derive(Debug, Deserialize, Serialize, PartialEq)]
    struct Sample {
        #[serde(default, with = "bool_int")]
        flag: bool,
        #[serde(default, with = "int")]
        qty: i64,
        #[serde(default, with = "decimal")]
        rate: Decimal,
        #[serde(default, with = "opt_string")]
        note: Option<String>,
        #[serde(default, with = "opt_date")]
        day: Option<NaiveDate>,
        #[serde(default, with = "opt_datetime")]
        at: Option<NaiveDateTime>,
        #[serde(default, with = "opt_time")]
        clock: Option<NaiveTime>,
    }

    #[test]
    fn reads_frappe_style_values() {
        let s: Sample = serde_json::from_str(
            r#"{"flag": 1, "qty": "3", "rate": 0.1, "note": "", "day": "2026-12-21",
                "at": "2026-12-21 10:15:30.123456", "clock": "08:30"}"#,
        )
        .expect("valid sample");
        assert!(s.flag);
        assert_eq!(s.qty, 3);
        assert_eq!(s.rate.to_string(), "0.1", "decimal must not pass through f64");
        assert_eq!(s.note, None);
        assert_eq!(s.day, NaiveDate::from_ymd_opt(2026, 12, 21));
        assert_eq!(
            s.at.map(|x| x.format("%H:%M:%S%.6f").to_string()).as_deref(),
            Some("10:15:30.123456")
        );
        assert_eq!(s.clock, NaiveTime::from_hms_opt(8, 30, 0));
    }

    #[test]
    fn nulls_and_missing_become_defaults() {
        let s: Sample =
            serde_json::from_str(r#"{"flag": null, "qty": null, "rate": "", "at": null}"#).expect("valid");
        assert!(!s.flag);
        assert_eq!(s.qty, 0);
        assert_eq!(s.rate, Decimal::ZERO);
        assert_eq!(s.at, None);
    }

    #[test]
    fn writes_frappe_style_values() {
        let s: Sample =
            serde_json::from_str(r#"{"flag": true, "rate": "12.500", "at": "2026-01-02T03:04:05"}"#)
                .expect("valid");
        let out = serde_json::to_value(&s).expect("serialize");
        assert_eq!(out["flag"], 1);
        assert_eq!(out["rate"], "12.5");
        assert_eq!(out["at"], "2026-01-02 03:04:05.000000");
    }
}
