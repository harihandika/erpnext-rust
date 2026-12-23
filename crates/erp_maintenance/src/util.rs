//! Fungsi bantu bersama modul Maintenance: akses baris, tanggal, Serial No, dan Event.

use frappe_core::doctypes::Event;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::{NaiveDate, NaiveDateTime};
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

/// `formatdate` dengan format bawaan `dd-mm-yyyy`.
pub(crate) fn fmt_date(date: Option<NaiveDate>) -> String {
    date.map(|d| d.format("%d-%m-%Y").to_string()).unwrap_or_default()
}

/// Tanggal dari nilai baris (`YYYY-MM-DD`, boleh diikuti jam).
pub(crate) fn date(row: &Row, key: &str) -> Option<NaiveDate> {
    let raw = text(row, key);
    raw.get(..10)
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
}

/// Tanggal-jam dari nilai baris.
pub(crate) fn datetime(row: &Row, key: &str) -> Option<NaiveDateTime> {
    let raw = text(row, key);
    let raw = raw.get(..19).unwrap_or(raw);
    NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S")
        .ok()
        .or_else(|| date(row, key).and_then(|d| d.and_hms_opt(0, 0, 0)))
}

/// Baris yang cocok; kosong bila DocType itu tidak terdaftar (modulnya tidak dimuat).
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

/// Satu field dari `doctype` `name` (`frappe.db.get_value`), kosong bila tidak ada.
pub(crate) fn value(ctx: &mut Ctx<'_>, doctype: &str, name: &str, field: &str) -> Result<String> {
    Ok(get_row(ctx, doctype, name)?
        .map(|r| text(&r, field).to_string())
        .unwrap_or_default())
}

/// `get_serial_nos`: nomor seri dipisah baris baru atau koma.
pub(crate) fn split_serial_nos(raw: &str) -> Vec<String> {
    raw.split(['\n', ','])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// Nama dokumen Serial No untuk nomor seri `number` milik `item_code` (nama sama dengan nomornya bila tidak
/// ditemukan, supaya validasi berikutnya melaporkannya).
fn serial_name(ctx: &mut Ctx<'_>, item_code: &str, number: &str) -> Result<String> {
    if get_row(ctx, "Serial No", number)?.is_some() {
        return Ok(number.to_string());
    }
    let rows = find(
        ctx,
        "Serial No",
        &[
            ("item_code", Value::from(item_code)),
            ("serial_no", Value::from(number)),
        ],
    )?;
    Ok(rows
        .first()
        .map(|r| text(r, "name").to_string())
        .unwrap_or_else(|| number.to_string()))
}

/// `get_serial_batch_list_from_item(...)[0]`: Serial No dari bundle atau dari teks nomor seri baris.
pub(crate) fn serial_nos_of(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    bundle: &Option<String>,
    serial_no: &Option<String>,
) -> Result<Vec<String>> {
    let mut out = Vec::new();
    if let Some(bundle) = bundle.as_deref().filter(|b| !b.is_empty()) {
        for entry in find(ctx, "Serial and Batch Entry", &[("parent", Value::from(bundle))])? {
            let serial = text(&entry, "serial_no").to_string();
            if !serial.is_empty() && !out.contains(&serial) {
                out.push(serial);
            }
        }
        return Ok(out);
    }
    for number in split_serial_nos(s(serial_no)) {
        let name = serial_name(ctx, item_code, &number)?;
        if !out.contains(&name) {
            out.push(name);
        }
    }
    Ok(out)
}

/// `validate_serial_no_for_customer`: Serial No yang masih di gudang ditolak. Peringatan pelanggan lain
/// hanya `msgprint` di Python, jadi tidak menghentikan proses.
pub(crate) fn validate_serial_no_for_customer(serial: &Row) -> Result<()> {
    let warehouse = text(serial, "warehouse");
    if !warehouse.is_empty() {
        let number = match text(serial, "serial_no") {
            "" => text(serial, "name"),
            n => n,
        };
        return throw(format!(
            "Serial No {} is still in stock in Warehouse {}",
            bold(number),
            bold(warehouse)
        ));
    }
    Ok(())
}

/// User dari Sales Person melalui Employee-nya (`get_user_of_sales_person`).
pub(crate) fn user_of_sales_person(ctx: &mut Ctx<'_>, sales_person: &str) -> Result<Option<String>> {
    let employee = value(ctx, "Sales Person", sales_person, "employee")?;
    if employee.is_empty() {
        return Ok(None);
    }
    let user = value(ctx, "Employee", &employee, "user_id")?;
    Ok((!user.is_empty()).then_some(user))
}

/// `delete_events`: Event yang pesertanya merujuk dokumen ini.
pub(crate) fn delete_events(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<()> {
    let mut events = Vec::new();
    for row in ctx.store.find(
        "Event Participants",
        &[
            ("reference_doctype", Value::from(doctype)),
            ("reference_docname", Value::from(name)),
        ],
    )? {
        let parent = text(&row, "parent").to_string();
        if !parent.is_empty() && !events.contains(&parent) {
            events.push(parent);
        }
    }
    ctx.with_flags(
        |f| f.ignore_permissions = true,
        |ctx| {
            for event in &events {
                if store::get(ctx.store, Event::DOCTYPE, event)?.is_some() {
                    document::force_delete::<Event>(ctx, event)?;
                }
            }
            Ok(())
        },
    )
}
