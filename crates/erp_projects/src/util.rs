//! Fungsi bantu bersama modul Projects: akses baris, pesan, dan baris anak sebagai struct.

use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde::de::DeserializeOwned;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::num::{cint, flt};
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Result, store};

pub(crate) fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

pub(crate) fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn int(row: &Row, key: &str) -> i64 {
    row.get(key).map_or(0, |v| cint(v, 0))
}

pub(crate) fn dec(row: &Row, key: &str) -> Decimal {
    row.get(key).map_or(Decimal::ZERO, flt)
}

pub(crate) fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

/// `frappe.bold`.
pub(crate) fn bold(value: &str) -> String {
    format!("<strong>{value}</strong>")
}

/// Baris `doctype` yang cocok; kosong bila DocType itu tidak terdaftar (modulnya tidak dimuat).
pub(crate) fn find(ctx: &mut Ctx<'_>, doctype: &str, filters: &[(&str, Value)]) -> Result<Vec<Row>> {
    if !ctx.registry.has(doctype) {
        return Ok(Vec::new());
    }
    ctx.store.find(doctype, filters)
}

/// Baris `name` dari `doctype`, atau `None` bila tidak ada atau DocType tidak terdaftar.
pub(crate) fn get_row(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Option<Row>> {
    if !ctx.registry.has(doctype) || name.is_empty() {
        return Ok(None);
    }
    store::get(ctx.store, doctype, name)
}

/// Baris (mis. baris anak dari `find`) sebagai struct hasil codegen.
pub(crate) fn parse<T: DeserializeOwned>(row: Row) -> Result<T> {
    Ok(serde_json::from_value(Value::Object(row))?)
}

/// Mata uang perusahaan (`erpnext.get_company_currency`), atau default global `currency`.
pub(crate) fn company_currency(ctx: &mut Ctx<'_>, company: &str) -> Result<String> {
    let currency = get_row(ctx, "Company", company)?
        .map(|r| text(&r, "default_currency").to_string())
        .unwrap_or_default();
    if !currency.is_empty() {
        return Ok(currency);
    }
    Ok(frappe_core::defaults::get_default(ctx, "currency", "__default")?.unwrap_or_default())
}

/// `erpnext.setup.utils.get_exchange_rate` (sederhana): kurs Currency Exchange terakhir pada atau sebelum
/// `date`; 1 untuk mata uang yang sama, 0 bila tidak ada.
pub(crate) fn get_exchange_rate(ctx: &mut Ctx<'_>, from: &str, to: &str, date: &str) -> Result<Decimal> {
    if from.is_empty() || to.is_empty() {
        return Ok(Decimal::ZERO);
    }
    if from == to {
        return Ok(Decimal::ONE);
    }
    let mut rates: Vec<Row> = find(
        ctx,
        "Currency Exchange",
        &[
            ("from_currency", Value::from(from)),
            ("to_currency", Value::from(to)),
        ],
    )?
    .into_iter()
    .filter(|r| date.is_empty() || text(r, "date").get(..10).unwrap_or("") <= date)
    .collect();
    rates.sort_by(|a, b| text(b, "date").cmp(text(a, "date")));
    Ok(rates.first().map_or(Decimal::ZERO, |r| dec(r, "exchange_rate")))
}
