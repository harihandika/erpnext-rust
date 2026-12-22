//! Rename dokumen dan pembaruan semua rujukannya (FRM-09-005). Port dari `frappe/model/rename_doc.py`.
//!
//! Rujukan dicari di DocType yang terdaftar di [`crate::Registry`]: field Link (juga Single dan baris anak),
//! Dynamic Link, `parent` baris anak, field `autoname` `field:`, dan Version.
//!
//! Belum: rename DocType, File, penugasan ToDo, user settings, password `__Auth`.

use frappe_meta::serde_json::Value;
use frappe_meta::{DocType, FieldType};

use crate::collab;
use crate::context::Ctx;
use crate::document::{self, Controller};
use crate::permissions::{self, Perm};
use crate::store::{self, Row};
use crate::{Error, Result, naming};

/// Pilihan `rename_doc`.
#[derive(Debug, Clone, Copy, Default)]
pub struct RenameOptions {
    /// Boleh walau DocType tidak `allow_rename`.
    pub force: bool,
    /// Gabungkan ke dokumen yang sudah ada; dokumen lama dihapus.
    pub merge: bool,
}

fn allow_rename(meta: &DocType) -> bool {
    meta.extra
        .get("allow_rename")
        .is_some_and(|v| crate::num::cint(v, 0) != 0)
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn validate(
    ctx: &mut Ctx<'_>,
    meta: &DocType,
    old: &str,
    new: &str,
    options: RenameOptions,
) -> Result<String> {
    if meta.issingle {
        return Err(Error::validation("Single DocTypes cannot be renamed"));
    }
    let new = new.trim().to_string();
    // Target dikunci agar tidak diubah orang lain selama rename.
    let exists = store::lock(ctx.store, &meta.name, &new)?;
    let old_row = document::load(ctx, meta, old)?.ok_or_else(|| {
        Error::validation(format!(
            "Can't rename {old} to {new} because {old} doesn't exist."
        ))
    })?;
    if old == new {
        return Err(Error::validation(
            "No changes made because old and new name are the same.",
        ));
    }
    if options.merge && !exists {
        return Err(Error::validation(format!(
            "{} {new} does not exist, select a new target to merge",
            meta.name
        )));
    }
    if !options.merge && exists {
        return Err(Error::validation(format!(
            "Another {} with name {new} exists, select another name",
            meta.name
        )));
    }
    let ignore = ctx.flags.ignore_permissions;
    if !ignore {
        if !permissions::has_permission(ctx, &meta.name, Perm::Write, Some(&old_row))? {
            return Err(Error::PermissionDenied(format!(
                "You need write permission on {} {old} to rename",
                meta.name
            )));
        }
        if options.merge {
            let target = document::load(ctx, meta, &new)?;
            if !permissions::has_permission(ctx, &meta.name, Perm::Write, target.as_ref())? {
                return Err(Error::PermissionDenied(format!(
                    "You need write permission on {} {new} to merge",
                    meta.name
                )));
            }
        }
    }
    if !options.force && !ignore && !allow_rename(meta) {
        return Err(Error::validation(format!(
            "{} not allowed to be renamed",
            meta.name
        )));
    }
    naming::validate_name(meta, &new)?;
    Ok(new)
}

fn update(ctx: &mut Ctx<'_>, doctype: &str, name: &str, field: &str, value: &str) -> Result<()> {
    store::set_value(ctx.store, doctype, name, &[(field, Value::from(value))])
}

/// Semua field Link/Dynamic Link yang merujuk `(meta, old)` dipindah ke `new`.
fn update_links(ctx: &mut Ctx<'_>, meta: &DocType, old: &str, new: &str) -> Result<()> {
    let registry = ctx.registry;
    let mut doctypes: Vec<&DocType> = registry.doctypes().filter(|d| !d.is_virtual).collect();
    doctypes.sort_by(|a, b| a.name.cmp(&b.name));
    for link_dt in doctypes {
        for f in &link_dt.fields {
            let type_field = match (&f.fieldtype, f.options.as_deref()) {
                (FieldType::Link, Some(o)) if o == meta.name => None,
                (FieldType::DynamicLink, Some(o)) => Some(o),
                _ => continue,
            };
            if link_dt.issingle {
                let values = ctx.store.singles(&link_dt.name)?;
                if text(&values, &f.fieldname) == old
                    && type_field.is_none_or(|t| text(&values, t) == meta.name)
                {
                    let mut set = Row::new();
                    set.insert(f.fieldname.clone(), Value::from(new));
                    ctx.store.set_singles(&link_dt.name, &set, false)?;
                }
                continue;
            }
            let mut filters = vec![(f.fieldname.as_str(), Value::from(old))];
            if let Some(t) = type_field {
                filters.push((t, Value::from(meta.name.as_str())));
            }
            for row in ctx.store.find(&link_dt.name, &filters)? {
                update(ctx, &link_dt.name, text(&row, "name"), &f.fieldname, new)?;
            }
        }
    }
    if registry.has("Version") {
        let filters = [
            ("ref_doctype", Value::from(meta.name.as_str())),
            ("docname", Value::from(old)),
        ];
        for row in ctx.store.find("Version", &filters)? {
            update(ctx, "Version", text(&row, "name"), "docname", new)?;
        }
    }
    Ok(())
}

/// `rename_parent_and_child`: nama dokumen, field `autoname`, dan `parent` baris anak.
fn rename_rows(ctx: &mut Ctx<'_>, meta: &DocType, old: &str, new: &str) -> Result<()> {
    ctx.store.rename(&meta.name, old, new)?;
    if let Some(field) = meta.autoname.as_deref().and_then(|a| a.strip_prefix("field:")) {
        update(ctx, &meta.name, new, field, new)?;
    }
    for (_, child) in meta.table_fields() {
        let filters = [
            ("parent", Value::from(old)),
            ("parenttype", Value::from(meta.name.as_str())),
        ];
        for row in ctx.store.find(child, &filters)? {
            update(ctx, child, text(&row, "name"), "parent", new)?;
        }
    }
    Ok(())
}

/// `frappe.rename_doc`: mengganti nama `old` menjadi `new` dalam satu transaksi; mengembalikan nama akhir.
/// Hook [`Controller::before_rename`] boleh mengganti nama baru, [`Controller::after_rename`] dijalankan sesudahnya.
pub fn rename<T: Controller>(
    ctx: &mut Ctx<'_>,
    old: &str,
    new: &str,
    options: RenameOptions,
) -> Result<String> {
    ctx.transaction(|ctx| {
        let meta = ctx.doctype(T::DOCTYPE)?;
        let mut doc: T = document::get(ctx, old)?;
        let new = doc
            .before_rename(ctx, old, new, options.merge)?
            .unwrap_or_else(|| new.to_string());
        let new = validate(ctx, meta, old, &new, options)?;
        if !options.merge {
            rename_rows(ctx, meta, old, &new)?;
        }
        update_links(ctx, meta, old, &new)?;
        let mut doc: T = document::get(ctx, &new)?;
        doc.after_rename(ctx, old, &new, options.merge)?;
        if ctx.registry.has("Comment") && meta.name != "Comment" {
            let message = if options.merge {
                format!("merged {old} into {new}")
            } else {
                format!("renamed from {old} to {new}")
            };
            collab::add_comment(ctx, &meta.name, &new, "Edit", &message)?;
        }
        if options.merge {
            ctx.with_flags(
                |f| f.ignore_permissions = true,
                |ctx| document::force_delete::<T>(ctx, old),
            )?;
        }
        Ok(new)
    })
}
