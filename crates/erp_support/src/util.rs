//! Fungsi bantu bersama modul Support.

use frappe_core::doctypes::ToDo;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Result, document, store};

pub(crate) fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

pub(crate) fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn int(row: &Row, key: &str) -> i64 {
    row.get(key).map_or(0, |v| cint(v, 0))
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

/// Detik sebagai Decimal (dua desimal, seperti `round(time_diff_in_seconds(...), 2)`).
pub(crate) fn seconds(duration: frappe_core::meta::chrono::Duration) -> Decimal {
    let micros = duration.num_microseconds().unwrap_or(0);
    Decimal::new(micros, 6).round_dp(2).normalize()
}

/// `close_all_assignments`: ToDo terbuka dokumen ini ditutup.
pub(crate) fn close_all_assignments(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<()> {
    if !ctx.registry.has(ToDo::DOCTYPE) {
        return Ok(());
    }
    let rows = ctx.store.find(
        ToDo::DOCTYPE,
        &[
            ("reference_type", Value::from(doctype)),
            ("reference_name", Value::from(name)),
            ("status", Value::from("Open")),
        ],
    )?;
    for row in rows {
        let mut todo: ToDo = document::get(ctx, text(&row, "name"))?;
        todo.status = Some("Closed".into());
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| document::save(ctx, &mut todo),
        )?;
    }
    Ok(())
}
