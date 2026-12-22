//! Version log (bagian FRM-09-001 yang dipakai pipeline dokumen). Port dari `frappe/core/doctype/version/version.py`
//! dan `Document.save_version`.
//!
//! Dicatat bila DocType `track_changes` dan `Version` terdaftar di registri. Beda dengan Python: nilai disimpan
//! apa adanya (bukan `get_formatted`), dan judul Link (`show_title_field_in_link`) tidak dicari.

use frappe_meta::serde_json::{Value, json};
use frappe_meta::{DocType, FieldType};

use crate::context::Ctx;
use crate::store::Row;
use crate::{Result, naming};

fn value(row: &Row, key: &str) -> Value {
    row.get(key).cloned().unwrap_or(Value::Null)
}

fn children<'r>(row: &'r Row, key: &str) -> Vec<&'r Row> {
    row.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .collect()
}

fn ignore_versioning(f: &frappe_meta::DocField) -> bool {
    f.extra
        .get("ignore_versioning")
        .is_some_and(|v| crate::num::cint(v, 0) != 0)
}

/// Perubahan `[fieldname, lama, baru]` untuk field skalar.
fn changed(meta: &DocType, old: &Row, new: &Row) -> Vec<Value> {
    meta.fields
        .iter()
        .filter(|f| f.fieldtype.stores_value() && !f.fieldtype.is_table() && !ignore_versioning(f))
        .filter_map(|f| {
            let (mut a, mut b) = (value(old, &f.fieldname), value(new, &f.fieldname));
            if matches!(f.fieldtype, FieldType::Link | FieldType::DynamicLink) {
                // `cstr`: null dan "" sama.
                for v in [&mut a, &mut b] {
                    if v.is_null() {
                        *v = Value::from("");
                    }
                }
            }
            // Angka: null sama dengan 0 (`get_valid_dict` menulis 0), dan `1` sama dengan `1.0`.
            let numeric =
                f.fieldtype.is_float_like() || matches!(f.fieldtype, FieldType::Int | FieldType::Check);
            let same = if numeric {
                crate::num::flt(&a) == crate::num::flt(&b)
            } else {
                a == b
            };
            (!same).then(|| json!([f.fieldname, a, b]))
        })
        .collect()
}

fn without_ignored(meta: &DocType, row: &Row) -> Value {
    let mut row = row.clone();
    for f in meta.fields.iter().filter(|f| ignore_versioning(f)) {
        row.remove(&f.fieldname);
    }
    Value::Object(row)
}

/// `get_diff`: `None` bila tidak ada perubahan yang berarti.
pub fn diff(ctx: &Ctx<'_>, meta: &DocType, old: &Row, new: &Row) -> Result<Option<Value>> {
    let mut fields = changed(meta, old, new);
    let (mut added, mut removed, mut row_changed) = (Vec::new(), Vec::new(), Vec::new());
    // Baris anak dokumen amend dicocokkan lewat `_amended_from`.
    let amended = !value(new, "amended_from").is_null() && value(new, "amended_from") == value(old, "name");
    let key = if amended { "_amended_from" } else { "name" };
    for (field, child) in meta.table_fields() {
        if ignore_versioning(field) {
            continue;
        }
        let child_meta = ctx.doctype(child)?;
        let old_rows = children(old, &field.fieldname);
        let mut found = Vec::new();
        for (i, row) in children(new, &field.fieldname).into_iter().enumerate() {
            let id = value(row, key);
            let prev = old_rows.iter().find(|o| !id.is_null() && value(o, "name") == id);
            match prev {
                Some(prev) => {
                    found.push(id);
                    let diff = changed(child_meta, prev, row);
                    if !diff.is_empty() {
                        row_changed.push(json!([field.fieldname, i, value(row, "name"), diff]));
                    }
                }
                None => added.push(json!([field.fieldname, without_ignored(child_meta, row)])),
            }
        }
        for row in old_rows.iter().filter(|o| !found.contains(&value(o, "name"))) {
            removed.push(json!([field.fieldname, without_ignored(child_meta, row)]));
        }
    }
    for k in ["name", "docstatus"] {
        let (a, b) = (value(old, k), value(new, k));
        if a != b {
            fields.push(json!([k, a, b]));
        }
    }
    if fields.is_empty() && added.is_empty() && removed.is_empty() && row_changed.is_empty() {
        return Ok(None);
    }
    Ok(Some(json!({
        "changed": fields,
        "added": added,
        "removed": removed,
        "row_changed": row_changed,
        "data_import": null,
        "updater_reference": null,
    })))
}

/// `save_version`: menulis baris `Version` untuk perubahan dari `old` ke `new`.
pub(crate) fn save(ctx: &mut Ctx<'_>, meta: &DocType, old: &Row, new: &Row) -> Result<()> {
    if !meta.track_changes || meta.name == "Version" || !ctx.registry.has("Version") {
        return Ok(());
    }
    let Some(data) = diff(ctx, meta, old, new)? else {
        return Ok(());
    };
    let now = ctx.now().format("%Y-%m-%d %H:%M:%S%.6f").to_string();
    let Value::Object(row) = json!({
        "name": naming::hash_name(ctx.now()),
        "owner": ctx.user,
        "creation": now,
        "modified": now,
        "modified_by": ctx.user,
        "docstatus": 0,
        "idx": 0,
        "ref_doctype": meta.name,
        "docname": value(new, "name"),
        "data": data.to_string(),
    }) else {
        return Ok(());
    };
    ctx.store.insert("Version", row)
}
