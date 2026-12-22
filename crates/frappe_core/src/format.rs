//! Format angka, uang, dan terbilang (FRM-09-006). Port `fmt_money`, `money_in_words`, dan `in_words` dari
//! `frappe/utils/data.py` (`num2words` untuk bahasa Inggris, termasuk sistem India `lakh`/`crore`).
//!
//! `fmt_money` sengaja memakai `f64` seperti Python agar pembulatan tampilannya identik; hitungan uang tetap
//! memakai [`Decimal`](frappe_meta::rust_decimal::Decimal) ([`crate::num`]). Diuji dengan golden test dari kode
//! Python asli (`tools/golden/money.py`). Satu beda disengaja: untuk nilai di bawah 1e-4 Python mencetak notasi
//! ilmiah yang rusak; di sini angka desimal biasa.

use frappe_meta::rust_decimal::Decimal;
use frappe_meta::rust_decimal::prelude::ToPrimitive;
use frappe_meta::serde_json::Value;

use crate::context::Ctx;
use crate::num::{cint, flt};
use crate::{Result, defaults, store};

/// Format angka (`NUMBER_FORMAT_MAP`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NumberFormat {
    /// Teks format, mis. `#,##,###.##`.
    pub string: &'static str,
    /// Pemisah desimal (kosong = tanpa desimal).
    pub decimal: &'static str,
    /// Pemisah ribuan.
    pub thousands: &'static str,
    /// Jumlah desimal.
    pub precision: u32,
}

const fn format(
    string: &'static str,
    decimal: &'static str,
    thousands: &'static str,
    precision: u32,
) -> NumberFormat {
    NumberFormat {
        string,
        decimal,
        thousands,
        precision,
    }
}

/// Semua format yang dikenal; yang pertama adalah bawaan.
pub const NUMBER_FORMATS: &[NumberFormat] = &[
    format("#,###.##", ".", ",", 2),
    format("#.###,##", ",", ".", 2),
    format("# ###.##", ".", " ", 2),
    format("# ###,##", ",", " ", 2),
    format("#'###.##", ".", "'", 2),
    format("#, ###.##", ".", ", ", 2),
    format("#,##,###.##", ".", ",", 2),
    format("#,###.###", ".", ",", 3),
    format("#.###", "", ".", 0),
    format("#,###", "", ",", 0),
    format("#.########", ".", "", 8),
];

impl NumberFormat {
    /// Format bernama `text`, atau bawaan bila tidak dikenal.
    pub fn parse(text: &str) -> NumberFormat {
        NUMBER_FORMATS
            .iter()
            .find(|f| f.string == text)
            .copied()
            .unwrap_or(NUMBER_FORMATS[0])
    }
}

/// Simbol mata uang untuk [`format_money`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CurrencyStyle {
    /// Simbol (atau kode).
    pub symbol: String,
    /// Simbol di kanan.
    pub symbol_on_right: bool,
    /// `fraction_units` (bawaan 100).
    pub fraction_units: i64,
}

/// `str(float)` Python.
fn python_repr(value: f64) -> String {
    if value != 0.0 && value.abs() < 1e-4 {
        let exp = format!("{value:e}");
        let (mantissa, power) = exp.split_once('e').unwrap_or((&exp, "0"));
        let power: i32 = power.parse().unwrap_or(0);
        return format!("{mantissa}e-{:02}", -power);
    }
    let text = format!("{value}");
    if text.contains('.') {
        text
    } else {
        format!("{text}.0")
    }
}

/// Bagian inti `fmt_money`: angka dengan pemisah ribuan, tanpa simbol. `currency` dipakai untuk presisi di atas 2.
pub fn format_number(
    amount: Decimal,
    precision: Option<u32>,
    format: NumberFormat,
    currency: Option<&CurrencyStyle>,
) -> String {
    let value = amount.to_f64().unwrap_or(0.0);
    let mut precision = precision.unwrap_or(format.precision) as usize;
    if !format.decimal.is_empty() && precision > 2 {
        let fraction: f64 = format!("{:.precision$}", value.rem_euclid(1.0))
            .parse()
            .unwrap_or(0.0);
        let repr = python_repr(fraction);
        let decimals = repr.split('.').nth(1).unwrap_or(&repr).len();
        if decimals < 3 {
            precision = match currency {
                Some(c) => {
                    let units = if c.fraction_units == 0 {
                        100
                    } else {
                        c.fraction_units
                    };
                    units.to_string().len() - 1
                }
                None => format.precision as usize,
            };
        } else if decimals < precision {
            precision = decimals;
        }
    }
    let text = format!("{value:.precision$}");
    let negative = text.parse::<f64>().is_ok_and(|v| v < 0.0);
    let unsigned = text.trim_start_matches('-');
    let (mut integer, decimals) = unsigned.split_once('.').unwrap_or((unsigned, ""));

    let mut parts = Vec::new();
    if integer.len() > 3 {
        let (rest, last) = integer.split_at(integer.len() - 3);
        parts.push(last);
        integer = rest;
        let group = if format.string == "#,##,###.##" { 2 } else { 3 };
        while integer.len() > group {
            let (rest, last) = integer.split_at(integer.len() - group);
            parts.push(last);
            integer = rest;
        }
    }
    parts.push(integer);
    parts.reverse();
    let mut out = parts.join(format.thousands);
    if precision > 0 && !format.decimal.is_empty() {
        out.push_str(format.decimal);
        out.push_str(decimals);
    }
    if negative && out != "0" {
        out.insert(0, '-');
    }
    out
}

/// Angka terformat dengan simbol mata uang.
pub fn format_money(
    amount: Decimal,
    precision: Option<u32>,
    format: NumberFormat,
    currency: Option<&CurrencyStyle>,
) -> String {
    let number = format_number(amount, precision, format, currency);
    match currency {
        Some(c) if c.symbol_on_right => format!("{number} {}", c.symbol),
        Some(c) => format!("{} {number}", c.symbol),
        None => number,
    }
}

fn currency_row(ctx: &mut Ctx<'_>, currency: &str) -> Result<crate::Row> {
    if !ctx.registry.has("Currency") {
        return Ok(crate::Row::new());
    }
    Ok(store::get(ctx.store, "Currency", currency)?.unwrap_or_default())
}

fn style(ctx: &mut Ctx<'_>, currency: &str) -> Result<CurrencyStyle> {
    let row = currency_row(ctx, currency)?;
    let symbol = row
        .get("symbol")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(currency);
    Ok(CurrencyStyle {
        symbol: symbol.to_string(),
        symbol_on_right: row.get("symbol_on_right").is_some_and(|v| cint(v, 0) != 0),
        fraction_units: row.get("fraction_units").map_or(100, |v| cint(v, 100)),
    })
}

/// `frappe.utils.fmt_money` dengan setting site (`number_format`, `currency_precision`, `hide_currency_symbol`).
pub fn fmt_money(
    ctx: &mut Ctx<'_>,
    amount: Decimal,
    precision: Option<u32>,
    currency: Option<&str>,
) -> Result<String> {
    let format = NumberFormat::parse(&ctx.number_format);
    let precision = precision.or(ctx.numbers.currency_precision);
    let style = match currency.filter(|c| !c.is_empty()) {
        Some(c) => Some(style(ctx, c)?),
        None => None,
    };
    let hidden = ctx.registry.has("DefaultValue")
        && matches!(
            defaults::get_global(ctx, "hide_currency_symbol")?.as_deref(),
            Some("1" | "Yes")
        );
    Ok(if hidden {
        format_number(amount, precision, format, style.as_ref())
    } else {
        format_money(amount, precision, format, style.as_ref())
    })
}

const UNITS: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: [&str; 10] = [
    "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];
const WESTERN: &[(u64, &str)] = &[
    (1_000_000_000_000_000_000, "quintillion"),
    (1_000_000_000_000_000, "quadrillion"),
    (1_000_000_000_000, "trillion"),
    (1_000_000_000, "billion"),
    (1_000_000, "million"),
    (1_000, "thousand"),
    (100, "hundred"),
];
const INDIAN: &[(u64, &str)] = &[
    (10_000_000, "crore"),
    (100_000, "lakh"),
    (1_000, "thousand"),
    (100, "hundred"),
];

fn cardinal(n: u64, scales: &[(u64, &str)]) -> String {
    if n < 20 {
        return UNITS[n as usize].to_string();
    }
    if n < 100 {
        let tens = TENS[(n / 10) as usize];
        return match n % 10 {
            0 => tens.to_string(),
            u => format!("{tens} {}", UNITS[u as usize]),
        };
    }
    let (scale, name) = scales
        .iter()
        .find(|(s, _)| n >= *s)
        .copied()
        .unwrap_or((100, "hundred"));
    let mut out = format!("{} {name}", cardinal(n / scale, scales));
    let rest = n % scale;
    if rest > 0 {
        out.push_str(if rest < 100 { " and " } else { ", " });
        out.push_str(&cardinal(rest, scales));
    }
    out
}

/// `in_words` (bahasa Inggris, tanda hubung diganti spasi). Sistem India (`in_million` = false) hanya sampai
/// 10^10, di atasnya memakai sistem Barat seperti Python.
pub fn in_words(integer: u64, in_million: bool) -> String {
    let scales = if !in_million && integer < 10_000_000_000 {
        INDIAN
    } else {
        WESTERN
    };
    cardinal(integer, scales)
}

/// `str.title()` Python.
fn title(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_word = false;
    for c in text.chars() {
        if c.is_alphabetic() {
            if in_word {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
            }
            in_word = true;
        } else {
            out.push(c);
            in_word = false;
        }
    }
    out
}

/// Mata uang untuk [`words_for`].
#[derive(Debug, Clone, Copy)]
pub struct MoneyWords<'a> {
    /// Kode mata uang, mis. `IDR`.
    pub main: &'a str,
    /// Nama pecahan, mis. `Sen`.
    pub fraction: &'a str,
    /// `fraction_units`; 0 = tanpa pecahan.
    pub fraction_units: i64,
}

/// Inti `money_in_words`; `in_million` = false untuk format angka `#,##,###.##`. Angka negatif menghasilkan teks
/// kosong.
pub fn words_for(number: Decimal, currency: MoneyWords<'_>, in_million: bool) -> String {
    let value = number.to_f64().unwrap_or(0.0);
    if value < 0.0 {
        return String::new();
    }
    let (units, length) = if currency.fraction_units > 0 {
        let length = (currency.fraction_units as f64).log10().ceil() as usize;
        (currency.fraction_units, length)
    } else {
        (0, 0)
    };
    let text = format!("{value:.length$}");
    let (main, fraction) = text.split_once('.').unwrap_or((&text, "00"));
    let fraction_value: Decimal = flt(&Value::from(format!("0.{fraction}")));
    let fraction_words = || {
        let parts = (fraction_value * Decimal::from(units))
            .trunc()
            .to_u64()
            .unwrap_or(0);
        title(&in_words(parts, in_million))
    };
    let whole = main.parse::<u64>().unwrap_or(0);
    let zero_fraction = matches!(fraction, "0" | "00" | "000");
    let out = if main == "0" && zero_fraction {
        format!("{} Zero", currency.main)
    } else if main == "0" {
        format!("{} {}", fraction_words(), currency.fraction)
    } else {
        let words = title(&in_words(whole, in_million));
        let mut out = if currency.main == "DZD" {
            format!("{words} Dinars")
        } else {
            format!("{} {words}", currency.main)
        };
        if cint(&Value::from(fraction), 0) != 0 {
            out = format!("{out} and {} {}", fraction_words(), currency.fraction);
        }
        out
    };
    let suffix = if currency.main == "DZD" { "." } else { " only." };
    format!("{out}{suffix}")
}

/// `frappe.utils.money_in_words`. `currency` kosong memakai default global `currency` (bawaan INR).
pub fn money_in_words(ctx: &mut Ctx<'_>, number: Decimal, currency: Option<&str>) -> Result<String> {
    let main = match currency.filter(|c| !c.is_empty()) {
        Some(c) => c.to_string(),
        None => {
            let global = if ctx.registry.has("DefaultValue") {
                defaults::get_global(ctx, "currency")?
            } else {
                None
            };
            global.filter(|c| !c.is_empty()).unwrap_or_else(|| "INR".into())
        }
    };
    let row = currency_row(ctx, &main)?;
    let fraction = row
        .get("fraction")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut units = row.get("fraction_units").map_or(0, |v| cint(v, 0));
    if fraction.is_empty() && units == 0 {
        units = 0;
    }
    let words = MoneyWords {
        main: &main,
        fraction: &fraction,
        fraction_units: units,
    };
    Ok(words_for(number, words, ctx.number_format != "#,##,###.##"))
}
