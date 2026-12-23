//! Kurs mata uang (port `get_exchange_rate`, `get_stored_exchange_rate`, `get_pegged_rate` dari
//! `erpnext/setup/utils.py`).
//!
//! Kurs diambil dari dokumen Currency Exchange (arah langsung, lalu kebalikan), lalu dari mata uang terpatok
//! (Pegged Currencies). Penyedia kurs eksternal (Currency Exchange Settings, HTTP) belum diport: bila tidak ada
//! catatan kurs hasilnya 0, sama dengan Python saat penyedia gagal.

use std::collections::HashMap;

use frappe_core::dates::{add_days, iso};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::Value;
use frappe_core::query::{Filter, ListQuery, get_all};
use frappe_core::{Ctx, Result};

use crate::value::{record, setting, setting_flag, setting_int, text, throw, to_float};

/// Sisi transaksi kurs (`args` Python).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// `for_buying`.
    Buying,
    /// `for_selling`.
    Selling,
    /// Tanpa sisi.
    Any,
}

impl Side {
    fn reverse(self) -> Side {
        match self {
            Side::Buying => Side::Selling,
            Side::Selling => Side::Buying,
            Side::Any => Side::Any,
        }
    }

    /// Dari teks `for_buying`/`for_selling` atau `buying`/`selling`.
    pub fn from_args(args: &str) -> Side {
        match args.trim_start_matches("for_") {
            "buying" => Side::Buying,
            "selling" => Side::Selling,
            _ => Side::Any,
        }
    }
}

/// `get_stored_exchange_rate`: kurs terbaru dari Currency Exchange pada atau sebelum `date` (dan sesudah
/// `checkpoint`). Pada tanggal yang sama, catatan khusus sisi yang diminta mengalahkan catatan untuk dua sisi.
pub fn get_stored_exchange_rate(
    ctx: &mut Ctx<'_>,
    from: &str,
    to: &str,
    date: NaiveDate,
    side: Side,
    checkpoint: Option<NaiveDate>,
) -> Result<Option<f64>> {
    if !ctx.registry.has("Currency Exchange") {
        return Ok(None);
    }
    let mut filters = vec![
        Filter::new("date", "<=", iso(date)),
        Filter::eq("from_currency", from),
        Filter::eq("to_currency", to),
    ];
    let mut order = "date desc".to_string();
    match side {
        Side::Buying => {
            filters.push(Filter::eq("for_buying", 1));
            order.push_str(", for_selling asc");
        }
        Side::Selling => {
            filters.push(Filter::eq("for_selling", 1));
            order.push_str(", for_buying asc");
        }
        Side::Any => {}
    }
    if let Some(checkpoint) = checkpoint {
        filters.push(Filter::new("date", ">", iso(checkpoint)));
    }
    let query = ListQuery::filtered(filters)
        .fields(&["exchange_rate"])
        .order_by(&format!("{order}, name desc"))
        .limit(1);
    Ok(get_all(ctx, "Currency Exchange", &query)?
        .first()
        .map(|r| r.get("exchange_rate").map_or(0.0, to_float)))
}

/// `(pegged_against, ratio)` per mata uang (`get_pegged_currencies`).
fn pegged_currencies(ctx: &mut Ctx<'_>) -> Result<HashMap<String, (String, f64)>> {
    if !ctx.registry.has("Pegged Currency Details") {
        return Ok(HashMap::new());
    }
    Ok(ctx
        .store
        .find(
            "Pegged Currency Details",
            &[("parent", Value::from("Pegged Currencies"))],
        )?
        .into_iter()
        .map(|r| {
            let row = Value::Object(r);
            (
                text(&row, "source_currency").to_string(),
                (
                    text(&row, "pegged_against").to_string(),
                    row.get("pegged_exchange_rate").map_or(0.0, to_float),
                ),
            )
        })
        .collect())
}

fn pegged_rate(
    ctx: &mut Ctx<'_>,
    pegged: &HashMap<String, (String, f64)>,
    from: &str,
    to: &str,
    date: NaiveDate,
) -> Result<Option<f64>> {
    let (from_entry, to_entry) = (pegged.get(from), pegged.get(to));
    if let (Some((from_base, from_ratio)), Some((to_base, to_ratio))) = (from_entry, to_entry) {
        if from_base == to_base {
            return Ok(Some((1.0 / from_ratio) * to_ratio));
        }
        let base_rate = get_exchange_rate(ctx, from_base, to_base, date, Side::Any)?;
        if base_rate == 0.0 {
            return Ok(None);
        }
        return Ok(Some((1.0 / from_ratio) * base_rate * to_ratio));
    }
    if let Some((base, ratio)) = from_entry {
        if base == to {
            return Ok(Some(*ratio));
        }
    }
    if let Some((base, ratio)) = to_entry {
        if base == from {
            return Ok(Some(1.0 / ratio));
        }
    }
    Ok(None)
}

/// `get_exchange_rate(from_currency, to_currency, transaction_date, args)`: kurs `from` ke `to`; 1 bila sama,
/// 0 bila tidak ditemukan.
pub fn get_exchange_rate(
    ctx: &mut Ctx<'_>,
    from: &str,
    to: &str,
    date: NaiveDate,
    side: Side,
) -> Result<f64> {
    if from.is_empty() || to.is_empty() {
        return Ok(0.0);
    }
    if ctx.registry.has("Currency") {
        for currency in [from, to] {
            if record(ctx, "Currency", currency)?.is_none() {
                return throw(format!("Invalid currency: {currency}"));
            }
        }
    }
    if from == to {
        return Ok(1.0);
    }
    let checkpoint = if setting_flag(ctx, "Accounts Settings", "allow_stale")? {
        None
    } else {
        Some(add_days(
            date,
            -setting_int(ctx, "Accounts Settings", "stale_days")?,
        ))
    };
    if let Some(rate) = get_stored_exchange_rate(ctx, from, to, date, side, checkpoint)? {
        return Ok(rate);
    }
    if let Some(reverse) = get_stored_exchange_rate(ctx, to, from, date, side.reverse(), checkpoint)? {
        if reverse != 0.0 {
            return Ok(1.0 / reverse);
        }
    }
    let disabled = setting(ctx, "Currency Exchange Settings", "disabled")?;
    if frappe_core::num::cint(&disabled, 0) != 0 {
        return Ok(0.0);
    }
    if setting_flag(ctx, "Accounts Settings", "allow_pegged_currencies_exchange_rates")? {
        let pegged = pegged_currencies(ctx)?;
        if let Some(rate) = pegged_rate(ctx, &pegged, from, to, date)?.filter(|r| *r != 0.0) {
            return Ok(rate);
        }
    }
    // penyedia kurs eksternal belum diport (Python: "Unable to find exchange rate ...", hasil 0)
    Ok(0.0)
}
