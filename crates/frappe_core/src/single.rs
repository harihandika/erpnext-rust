//! Single DocType (FRM-03-004): DocType pengaturan dengan satu record, disimpan per field di `tabSingles`.
//! Port dari `get_singles_dict`, `get_single_value`, `set_single_value` (`frappe/database/database.py`) serta
//! `load_from_db`, `update_single`, dan `_fix_numeric_types` (`frappe/model/document.py`).
//!
//! Pipeline dokumen memakai modul ini otomatis untuk DocType `issingle`:
//! - [`get_doc`] (`frappe.get_single`) membaca dokumen. Bila belum pernah disimpan, hasilnya dokumen baru dengan
//!   nilai default.
//! - `document::save` menulis ulang semua field. Tabel anak tetap di tabelnya sendiri dengan `parent` = nama
//!   DocType.
//!
//! Nilai `tabSingles` berupa teks. Saat dibaca, nilai diubah ke format baris yang sama dengan DocType biasa,
//! termasuk nilai yang ditulis Python (`true`/`false`, waktu tanpa mikrodetik). Dengan begitu cek konflik
//! `modified` dan `has_value_changed` tetap benar.
//!
//! Belum: cache nilai per request (`frappe.db.value_cache`).

use frappe_meta::chrono::{NaiveDateTime, NaiveTime};
use frappe_meta::serde_json::Value;
use frappe_meta::{DocType, FieldType};

use crate::document::{self, Controller, apply_defaults};
use crate::store::{Row, Store};
use crate::{Ctx, Error, Result};

const DATETIME: &str = "%Y-%m-%d %H:%M:%S%.6f";

/// Tipe field menurut meta, termasuk kolom standar (`get_default_df`).
fn field_type(meta: &DocType, field: &str) -> Option<FieldType> {
    match field {
        "creation" | "modified" => Some(FieldType::Datetime),
        "docstatus" | "idx" => Some(FieldType::Int),
        "name" | "owner" | "modified_by" => Some(FieldType::Data),
        _ => meta
            .fields
            .iter()
            .find(|f| f.fieldname == field)
            .map(|f| f.fieldtype.clone()),
    }
}

/// `cint(sbool(value))`.
fn int(s: &str) -> i64 {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" => 1,
        "false" => 0,
        other => crate::num::cint(&Value::from(other), 0),
    }
}

/// `flt(value)` dalam format baris (desimal sebagai string tanpa nol di belakang).
fn decimal(s: &str) -> Value {
    Value::String(crate::num::flt(&Value::from(s)).normalize().to_string())
}

/// Waktu dalam format `document::to_row`; teks yang tidak terbaca dibiarkan.
fn datetime(s: &str) -> String {
    NaiveDateTime::parse_from_str(s.trim(), "%Y-%m-%d %H:%M:%S%.f")
        .map_or_else(|_| s.to_string(), |t| t.format(DATETIME).to_string())
}

fn time(s: &str) -> String {
    NaiveTime::parse_from_str(s.trim(), "%H:%M:%S%.f")
        .map_or_else(|_| s.to_string(), |t| t.format("%H:%M:%S%.6f").to_string())
}

/// Nilai teks ke format baris dokumen (`_fix_numeric_types`): Check null menjadi 0, Int dan desimal di-cast bila
/// ada isinya, waktu diseragamkan.
fn load_value(ft: Option<&FieldType>, text: Option<&str>) -> Value {
    let Some(s) = text else {
        return if matches!(ft, Some(FieldType::Check)) {
            Value::from(0)
        } else {
            Value::Null
        };
    };
    match ft {
        Some(FieldType::Check | FieldType::Int | FieldType::LongInt) => Value::from(int(s)),
        Some(ft) if ft.is_float_like() => decimal(s),
        Some(FieldType::Datetime) => Value::String(datetime(s)),
        Some(FieldType::Time) => Value::String(time(s)),
        _ => Value::String(s.to_string()),
    }
}

/// `frappe.utils.cast` untuk [`get_value`]: nilai kosong menjadi nilai terendah tipenya.
fn cast(ft: &FieldType, text: Option<&str>) -> Value {
    let s = text.unwrap_or("");
    match ft {
        FieldType::Int | FieldType::Check => Value::from(int(s)),
        ft if ft.is_float_like() => decimal(s),
        FieldType::Data
        | FieldType::Text
        | FieldType::SmallText
        | FieldType::LongText
        | FieldType::TextEditor
        | FieldType::Select
        | FieldType::Link
        | FieldType::DynamicLink => Value::String(s.to_string()),
        FieldType::Date if s.is_empty() => Value::from("0001-01-01"),
        FieldType::Datetime if s.is_empty() => Value::from("0001-01-01 00:00:00.000000"),
        FieldType::Datetime => Value::String(datetime(s)),
        FieldType::Time => text.map_or(Value::Null, |s| Value::String(time(s))),
        _ => text.map_or(Value::Null, Value::from),
    }
}

/// `load_from_db` untuk Single: isi `tabSingles`, atau dokumen baru dengan default bila belum pernah disimpan.
pub(crate) fn load_row(ctx: &mut Ctx<'_>, meta: &DocType) -> Result<Row> {
    let stored = ctx.store.singles(&meta.name)?;
    let mut row = Row::new();
    if stored.is_empty() {
        apply_defaults(ctx, meta, &mut row)?;
    }
    for (field, v) in stored {
        let value = load_value(field_type(meta, &field).as_ref(), v.as_str());
        row.insert(field, value);
    }
    for f in meta.value_fields().filter(|f| f.fieldtype == FieldType::Check) {
        row.entry(f.fieldname.clone()).or_insert(Value::from(0));
    }
    row.insert("name".into(), Value::from(meta.name.as_str()));
    Ok(row)
}

/// `update_single`: tulis ulang semua field dokumen Single, tanpa tabel anak, `doctype`, dan field virtual.
/// Kunci yang tidak ada di meta (custom field di `extra`) ikut ditulis agar tidak hilang.
pub(crate) fn write_row(store: &mut dyn Store, meta: &DocType, row: &Row) -> Result<()> {
    let skip = |k: &str| {
        k == "doctype"
            || meta
                .fields
                .iter()
                .any(|f| f.fieldname == k && (f.is_virtual() || !f.fieldtype.stores_value()))
    };
    let values: Row = row
        .iter()
        .filter(|(k, v)| !skip(k) && !v.is_array() && !v.is_object())
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    store.set_singles(&meta.name, &values, true)
}

/// `frappe.get_single(doctype)` / `frappe.get_doc(doctype)` untuk Single DocType.
pub fn get_doc<T: Controller>(ctx: &mut Ctx<'_>) -> Result<T> {
    document::get(ctx, T::DOCTYPE)
}

/// `frappe.db.get_single_value(doctype, field)`: nilai di-cast menurut tipe field. Field yang belum disimpan
/// menghasilkan nilai terendah tipenya (`0`, `""`). Error bila field tidak ada di meta.
pub fn get_value(ctx: &mut Ctx<'_>, doctype: &str, field: &str) -> Result<Value> {
    let meta = ctx.doctype(doctype)?;
    let ft = field_type(meta, field).ok_or_else(|| {
        Error::validation(format!(
            "Field <strong>{field}</strong> does not exist on <strong>{doctype}</strong>"
        ))
    })?;
    let stored = ctx.store.singles(doctype)?;
    Ok(cast(&ft, stored.get(field).and_then(Value::as_str)))
}

/// `frappe.db.set_single_value(doctype, {field: value})`: tulis field tanpa controller, validasi, dan
/// permission. `modified` dan `modified_by` ikut diperbarui (`update_modified=True`).
pub fn set_value(ctx: &mut Ctx<'_>, doctype: &str, values: &[(&str, Value)]) -> Result<()> {
    let mut row: Row = values
        .iter()
        .map(|(k, v)| ((*k).to_string(), v.clone()))
        .collect();
    row.insert(
        "modified".into(),
        Value::String(ctx.now().format(DATETIME).to_string()),
    );
    row.insert("modified_by".into(), Value::String(ctx.user.clone()));
    ctx.transaction(|ctx| ctx.store.set_singles(doctype, &row, false))
}

/// `frappe.get_system_settings(key)`: nilai dari dokumen System Settings tanpa cek permission. Bila belum pernah
/// disimpan, default DocType dipakai (`enable_scheduler` = 0, `dormant_days` = 4). Kunci yang tidak ada = null.
pub fn system_setting(ctx: &mut Ctx<'_>, key: &str) -> Result<Value> {
    let meta = ctx.doctype("System Settings")?;
    Ok(load_row(ctx, meta)?.remove(key).unwrap_or(Value::Null))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_written_by_python_are_normalised() {
        let check = Some(&FieldType::Check);
        assert_eq!(load_value(check, Some("true")), Value::from(1));
        assert_eq!(load_value(check, Some("False")), Value::from(0));
        assert_eq!(load_value(check, None), Value::from(0), "Check null menjadi 0");
        assert_eq!(
            load_value(Some(&FieldType::Int), None),
            Value::Null,
            "Int null tetap null"
        );
        assert_eq!(load_value(Some(&FieldType::Int), Some("3.0")), Value::from(3));
        assert_eq!(
            load_value(Some(&FieldType::Currency), Some("12.50")),
            Value::from("12.5")
        );
        assert_eq!(
            load_value(Some(&FieldType::Datetime), Some("2026-12-22 08:00:00")),
            Value::from("2026-12-22 08:00:00.000000")
        );
        assert_eq!(
            load_value(Some(&FieldType::Time), Some("9:45:10")),
            Value::from("09:45:10.000000")
        );
        assert_eq!(load_value(Some(&FieldType::Data), Some("x")), Value::from("x"));
    }

    #[test]
    fn cast_like_frappe() {
        assert_eq!(cast(&FieldType::Int, None), Value::from(0));
        assert_eq!(cast(&FieldType::Float, None), Value::from("0"));
        assert_eq!(cast(&FieldType::Data, None), Value::from(""));
        assert_eq!(cast(&FieldType::Date, None), Value::from("0001-01-01"));
        assert_eq!(cast(&FieldType::Check, Some("1")), Value::from(1));
        assert_eq!(cast(&FieldType::Password, None), Value::Null);
    }
}
