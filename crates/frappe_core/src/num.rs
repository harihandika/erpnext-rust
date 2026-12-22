//! Angka gaya Frappe (FRM-02-005): `flt`, `cint`, `rounded`, dan presisi per field.
//!
//! Port dari `frappe/utils/data.py` dan `frappe/model/meta.py::get_field_precision`. Semua hitungan memakai
//! `Decimal`, bukan `f64`; trik epsilon untuk float di Python tidak diperlukan, tapi pembulatan awal (8 atau 12
//! digit) tetap ditiru agar hasil identik pada kasus angka 9 berulang.

use std::str::FromStr;

use frappe_meta::rust_decimal::prelude::ToPrimitive;
use frappe_meta::rust_decimal::{Decimal, RoundingStrategy};
use frappe_meta::serde_json::Value;
use frappe_meta::{DocField, FieldType};

/// Metode pembulatan (`System Settings.rounding_method`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Rounding {
    /// `Banker's Rounding (legacy)`, default Frappe: tie ke genap bila presisi 0, selain itu tie naik.
    #[default]
    BankersLegacy,
    /// `Banker's Rounding`: tie selalu ke genap.
    Bankers,
    /// `Commercial Rounding`: tie menjauhi nol.
    Commercial,
}

impl Rounding {
    /// Dari nilai setting Frappe; `None` bila nama tidak dikenal (`InvalidRoundingMethod`).
    pub fn from_setting(name: &str) -> Option<Rounding> {
        match name {
            "" | "Banker's Rounding (legacy)" => Some(Rounding::BankersLegacy),
            "Banker's Rounding" => Some(Rounding::Bankers),
            "Commercial Rounding" => Some(Rounding::Commercial),
            _ => None,
        }
    }
}

/// Setara `rounded(num, precision, rounding_method)`.
pub fn rounded(num: Decimal, precision: u32, method: Rounding) -> Decimal {
    use RoundingStrategy::{MidpointAwayFromZero, MidpointNearestEven, MidpointTowardZero};
    let p = precision.min(16);
    match method {
        Rounding::Commercial => num.round_dp_with_strategy(p, MidpointAwayFromZero),
        Rounding::Bankers => num
            .round_dp_with_strategy(p + 12, MidpointNearestEven)
            .round_dp_with_strategy(p, MidpointNearestEven),
        Rounding::BankersLegacy => {
            let pre = num.round_dp_with_strategy(p + 8, MidpointNearestEven);
            let tie = match (p, pre.is_sign_negative()) {
                (0, _) => MidpointNearestEven,
                (_, false) => MidpointAwayFromZero,
                (_, true) => MidpointTowardZero,
            };
            pre.round_dp_with_strategy(p, tie)
        }
    }
}

/// Setara `flt(value)`: angka atau teks (koma ribuan diabaikan); nilai yang tidak bisa dibaca menjadi 0.
pub fn flt(value: &Value) -> Decimal {
    let text = match value {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.replace(',', ""),
        Value::Bool(b) => return Decimal::from(u8::from(*b)),
        _ => return Decimal::ZERO,
    };
    let text = text.trim();
    Decimal::from_str(text)
        .or_else(|_| Decimal::from_scientific(text))
        .unwrap_or(Decimal::ZERO)
}

/// Setara `cint(value, default)`: angka pecahan dipotong ke arah nol.
pub fn cint(value: &Value, default: i64) -> i64 {
    let text = match value {
        Value::Bool(b) => return i64::from(*b),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.trim().to_string(),
        _ => return default,
    };
    text.parse()
        .ok()
        .or_else(|| {
            let d = Decimal::from_str(&text)
                .or_else(|_| Decimal::from_scientific(&text))
                .ok()?;
            d.trunc().to_i64()
        })
        .unwrap_or(default)
}

/// Setting angka sistem: metode pembulatan dan presisi default.
#[derive(Debug, Clone)]
pub struct NumberSettings {
    /// `rounding_method`.
    pub rounding: Rounding,
    /// `currency_precision`; kosong berarti ikut format angka.
    pub currency_precision: Option<u32>,
    /// `float_precision`; kosong atau 0 berarti 3.
    pub float_precision: Option<u32>,
    /// Jumlah desimal format angka sistem (`#,###.##` = 2).
    pub number_format_precision: u32,
}

impl Default for NumberSettings {
    fn default() -> Self {
        NumberSettings {
            rounding: Rounding::BankersLegacy,
            currency_precision: None,
            float_precision: None,
            number_format_precision: 2,
        }
    }
}

impl NumberSettings {
    /// Setara `get_field_precision(df)` (tanpa format angka per mata uang).
    pub fn precision(&self, field: &DocField) -> u32 {
        if let Some(p) = field.precision.as_deref().filter(|p| !p.trim().is_empty()) {
            return u32::try_from(cint(&Value::String(p.into()), 0)).unwrap_or(0);
        }
        if field.fieldtype == FieldType::Currency {
            return self.currency_precision.unwrap_or(self.number_format_precision);
        }
        self.float_precision.filter(|p| *p > 0).unwrap_or(3)
    }

    /// Membulatkan nilai field sesuai presisinya, setara `flt(value, doc.precision(field))`.
    pub fn round_field(&self, field: &DocField, value: Decimal) -> Decimal {
        rounded(value, self.precision(field), self.rounding)
    }
}

#[cfg(test)]
mod tests {
    use frappe_meta::serde_json::json;

    use super::*;

    fn d(s: &str) -> Decimal {
        Decimal::from_str(s).expect("decimal")
    }

    #[test]
    fn rounding_matches_frappe_docs_and_tests() {
        let r = |x: &str, p, m| rounded(d(x), p, m).normalize().to_string();
        // contoh docstring flt(): 43.5 -> 44, 42.5 -> 42, 10500.5666 -> 10500.57
        assert_eq!(r("43.5", 0, Rounding::BankersLegacy), "44");
        assert_eq!(r("42.5", 0, Rounding::BankersLegacy), "42");
        assert_eq!(r("10500.5666", 2, Rounding::BankersLegacy), "10500.57");
        // legacy: tie dengan presisi > 0 selalu naik (ke +inf)
        assert_eq!(r("1.245", 2, Rounding::BankersLegacy), "1.25");
        assert_eq!(r("1.235", 2, Rounding::BankersLegacy), "1.24");
        assert_eq!(r("-1.235", 2, Rounding::BankersLegacy), "-1.23");
        // banker's: tie ke genap
        assert_eq!(r("1.245", 2, Rounding::Bankers), "1.24");
        assert_eq!(r("-0.5", 0, Rounding::Bankers), "0");
        // commercial: tie menjauhi nol
        assert_eq!(r("2.675", 2, Rounding::Commercial), "2.68");
        assert_eq!(r("-2.5", 0, Rounding::Commercial), "-3");
        // pembulatan awal 8 digit ala legacy
        assert_eq!(r("1.234999999999", 2, Rounding::BankersLegacy), "1.24");
    }

    #[test]
    fn flt_and_cint_accept_frappe_inputs() {
        assert_eq!(flt(&json!("10,500.50")), d("10500.50"));
        assert_eq!(flt(&json!("a")), Decimal::ZERO);
        assert_eq!(flt(&Value::Null), Decimal::ZERO);
        assert_eq!(cint(&json!("100"), 0), 100);
        assert_eq!(cint(&json!("3.7"), 0), 3);
        assert_eq!(cint(&json!(-3.7), 0), -3);
        assert_eq!(cint(&json!("a"), 7), 7);
        assert_eq!(cint(&json!("1,000"), 7), 7, "Python int()/float() menolak koma");
        assert_eq!(cint(&Value::Null, 0), 0);
        assert_eq!(
            Rounding::from_setting("Commercial Rounding"),
            Some(Rounding::Commercial)
        );
        assert_eq!(Rounding::from_setting("Unknown"), None);
    }

    #[test]
    fn field_precision_follows_settings() {
        let field = |ft: &str, precision: &str| -> DocField {
            serde_json::from_value(json!({"fieldname": "x", "fieldtype": ft, "precision": precision}))
                .expect("field")
        };
        let s = NumberSettings::default();
        assert_eq!(s.precision(&field("Currency", "")), 2);
        assert_eq!(s.precision(&field("Float", "")), 3);
        assert_eq!(s.precision(&field("Float", "5")), 5);
        let s = NumberSettings {
            currency_precision: Some(0),
            float_precision: Some(4),
            ..NumberSettings::default()
        };
        assert_eq!(s.precision(&field("Currency", "")), 0);
        assert_eq!(s.precision(&field("Percent", "")), 4);
        assert_eq!(s.round_field(&field("Currency", ""), d("10.5")), d("10"));
    }
}
