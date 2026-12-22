//! Cek back-link sebelum dokumen dihapus atau dibatalkan (FRM-04-002). Port dari `check_if_doc_is_linked` dan
//! `check_if_doc_is_dynamically_linked` di `frappe/model/delete_doc.py`.
//!
//! Field Link dan Dynamic Link dicari di DocType yang terdaftar di [`crate::Registry`]. Di database bersama,
//! DocType yang tidak didaftarkan di Rust (termasuk custom field di DocType seperti itu) tidak ikut dicek.

use frappe_meta::serde_json::Value;
use frappe_meta::{DocStatus, DocType, FieldType};

use crate::context::Ctx;
use crate::store::Row;
use crate::{Error, Result};

/// Operasi yang dicek (`method` di Python).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkCheck {
    /// Hapus: semua rujukan menghalangi (Dynamic Link: kecuali dari dokumen batal).
    Delete,
    /// Cancel: hanya rujukan dari dokumen yang sudah submit.
    Cancel,
}

/// Hook `ignore_links_on_delete` bawaan Frappe (`frappe/hooks.py`).
pub const IGNORE_LINKS_ON_DELETE: &[&str] = &[
    "Attachment Queue",
    "Communication",
    "ToDo",
    "DocShare",
    "Email Unsubscribe",
    "Activity Log",
    "File",
    "Version",
    "Document Follow",
    "Comment",
    "View Log",
    "Tag Link",
    "Notification Log",
    "Email Queue",
    "Document Share Key",
];

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn blocks(method: LinkCheck, status: i64, dynamic: bool) -> bool {
    match method {
        LinkCheck::Delete => !dynamic || status != DocStatus::Cancelled.as_i64(),
        LinkCheck::Cancel => status == DocStatus::Submitted.as_i64(),
    }
}

fn exists_error(doctype: &str, name: &str, ref_doctype: &str, ref_name: &str) -> Error {
    // Single DocType cukup disebut sekali.
    let reference = if ref_doctype == ref_name {
        ref_name.to_string()
    } else {
        format!("{ref_doctype} {ref_name}")
    };
    Error::validation_kind(
        "LinkExistsError",
        format!("Cannot delete or cancel because {doctype} {name} is linked with {reference}"),
    )
}

/// Gagal dengan `LinkExistsError` bila dokumen `name` masih dirujuk. `ignored` = `doc.ignore_linked_doctypes`
/// (hanya berlaku saat cancel).
pub fn check(
    ctx: &mut Ctx<'_>,
    meta: &DocType,
    name: &str,
    method: LinkCheck,
    ignored: &[&str],
) -> Result<()> {
    let registry = ctx.registry;
    let mut doctypes: Vec<&DocType> = registry.doctypes().filter(|d| !d.is_virtual).collect();
    doctypes.sort_by(|a, b| a.name.cmp(&b.name));
    let skip = |dt: &str| match method {
        LinkCheck::Delete => registry.ignores_links_on_delete(dt),
        LinkCheck::Cancel => ignored.contains(&dt),
    };
    // Link statis (semua DocType), lalu Dynamic Link, seperti dua fungsi di Python.
    for dynamic in [false, true] {
        for link_dt in &doctypes {
            if skip(&link_dt.name) {
                continue;
            }
            for f in &link_dt.fields {
                let type_field = match (&f.fieldtype, f.options.as_deref()) {
                    (FieldType::Link, Some(o)) if !dynamic && o == meta.name => None,
                    (FieldType::DynamicLink, Some(o)) if dynamic => Some(o),
                    _ => continue,
                };
                if method == LinkCheck::Cancel && f.fieldname == "amended_from" {
                    continue;
                }
                if link_dt.issingle {
                    let values = ctx.store.singles(&link_dt.name)?;
                    let status = crate::num::cint(values.get("docstatus").unwrap_or(&Value::Null), 0);
                    let matches = text(&values, &f.fieldname) == name
                        && type_field
                            .is_none_or(|t| text(&values, t) == meta.name && blocks(method, status, true));
                    if matches {
                        return Err(exists_error(&meta.name, name, &link_dt.name, &link_dt.name));
                    }
                    continue;
                }
                let mut filters = vec![(f.fieldname.as_str(), Value::from(name))];
                if let Some(t) = type_field {
                    filters.push((t, Value::from(meta.name.as_str())));
                }
                for row in ctx.store.find(&link_dt.name, &filters)? {
                    let status = row.get("docstatus").and_then(Value::as_i64).unwrap_or(0);
                    if !blocks(method, status, dynamic) {
                        continue;
                    }
                    let parent = text(&row, "parent");
                    let (ref_dt, ref_name) = if link_dt.istable && !parent.is_empty() {
                        (text(&row, "parenttype"), parent)
                    } else {
                        (link_dt.name.as_str(), text(&row, "name"))
                    };
                    if skip(ref_dt) {
                        continue;
                    }
                    // Rujukan ke diri sendiri tidak menghalangi (hanya link statis di Python).
                    let own = if parent.is_empty() {
                        text(&row, "name")
                    } else {
                        parent
                    };
                    if !dynamic && link_dt.name == meta.name && own == name {
                        continue;
                    }
                    return Err(exists_error(&meta.name, name, ref_dt, ref_name));
                }
            }
        }
    }
    Ok(())
}
