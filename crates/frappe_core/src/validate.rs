//! Validasi generik berbasis metadata (FRM-04-003). Port dari `BaseDocument._validate_*` dan
//! `Document._validate_links` / `validate_update_after_submit`.
//!
//! Belum: validasi field `Phone` per kode negara dan sanitasi HTML.

use frappe_meta::rust_decimal::Decimal;
use frappe_meta::serde_json::Value;
use frappe_meta::{DocField, DocStatus, DocType, FieldType};

use crate::context::{Ctx, Registry};
use crate::num::{cint, flt};
use crate::schema::VARCHAR_LEN;
use crate::store::{self, Row};
use crate::{Error, Result, data_option};

/// Nilai dianggap kosong (`None`, `""`, `[]`).
pub fn is_blank(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.trim().is_empty(),
        Some(Value::Array(a)) => a.is_empty(),
        _ => false,
    }
}

fn text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// Satu baris dokumen (induk atau baris child table) beserta metadatanya.
struct RowRef<'r> {
    meta: &'r DocType,
    row: &'r Row,
    idx: Option<i64>,
}

fn rows<'r>(reg: &'r Registry, meta: &'r DocType, row: &'r Row) -> Result<Vec<RowRef<'r>>> {
    let mut out = vec![RowRef { meta, row, idx: None }];
    for (field, child) in meta.table_fields() {
        let Some(Value::Array(items)) = row.get(&field.fieldname) else {
            continue;
        };
        let child_meta = reg.get(child)?;
        for item in items.iter().filter_map(Value::as_object) {
            let idx = item.get("idx").and_then(Value::as_i64).unwrap_or(0);
            out.push(RowRef {
                meta: child_meta,
                row: item,
                idx: Some(idx),
            });
        }
    }
    Ok(out)
}

impl RowRef<'_> {
    fn label(&self, f: &DocField) -> String {
        match self.idx {
            Some(i) => format!("Row #{i}: {}", f.title()),
            None => f.title().to_string(),
        }
    }

    fn reference(&self) -> String {
        match self.idx {
            Some(i) => format!("{}, Row {i}", self.meta.name),
            None => format!("{} {}", self.meta.name, text(self.row.get("name"))),
        }
    }
}

/// Field wajib (`_validate_mandatory`) untuk induk dan semua baris anak.
pub fn mandatory(reg: &Registry, meta: &DocType, row: &Row) -> Result<()> {
    let mut missing = Vec::new();
    for r in rows(reg, meta, row)? {
        for f in r
            .meta
            .fields
            .iter()
            .filter(|f| f.reqd && (f.fieldtype.stores_value() || f.fieldtype.is_table()))
        {
            if is_blank(r.row.get(&f.fieldname)) {
                missing.push(r.label(f));
            }
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(Error::Mandatory {
            doctype: meta.name.clone(),
            fields: missing,
        })
    }
}

/// Pilihan Select, nilai tidak negatif, dan panjang kolom (`_validate_selects`, `_validate_non_negative`,
/// `_validate_length`) untuk induk dan semua baris anak.
pub fn values(reg: &Registry, meta: &DocType, row: &Row) -> Result<()> {
    for r in rows(reg, meta, row)? {
        for f in &r.meta.fields {
            let v = r.row.get(&f.fieldname);
            if is_blank(v) {
                continue;
            }
            let ft = &f.fieldtype;
            if *ft == FieldType::Select && f.fieldname != "naming_series" {
                let options: Vec<&str> = f.options.as_deref().unwrap_or("").split('\n').collect();
                let value = text(v);
                if options.iter().any(|o| !o.is_empty()) && !options.contains(&value.as_str()) {
                    return Err(Error::validation(format!(
                        "{} cannot be \"{value}\". It should be one of {}",
                        r.label(f),
                        options
                            .iter()
                            .filter(|o| !o.is_empty())
                            .map(|o| format!("\"{o}\""))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )));
                }
            }
            if f.non_negative
                && (ft.is_float_like() || *ft == FieldType::Int)
                && flt(v.unwrap_or(&Value::Null)) < Decimal::ZERO
            {
                return Err(Error::validation_kind(
                    "NonNegativeError",
                    format!("{}: Value cannot be negative for {}", r.meta.name, r.label(f)),
                ));
            }
            min_max(&r, f, v.unwrap_or(&Value::Null))?;
            data_field(&r, f, v.unwrap_or(&Value::Null))?;
            if r.meta.issingle {
                continue;
            }
            let too_long = |max: i64| {
                format!(
                    "{}: '{}' ({}) will get truncated, as max characters allowed is {max}",
                    r.reference(),
                    f.title(),
                    text(v)
                )
            };
            match crate::schema::column_type(f, crate::schema::Dialect::MariaDb)
                .as_deref()
                .map(|t| t.split('(').next().unwrap_or(t))
            {
                Some("varchar") => {
                    let max = if f.length > 0 { f.length } else { VARCHAR_LEN };
                    if i64::try_from(text(v).chars().count()).unwrap_or(i64::MAX) > max {
                        return Err(Error::validation_kind(
                            "CharacterLengthExceededError",
                            too_long(max),
                        ));
                    }
                }
                Some("int")
                    if *ft != FieldType::Check
                        && cint(v.unwrap_or(&Value::Null), 0).abs() > i64::from(i32::MAX) =>
                {
                    return Err(Error::validation_kind(
                        "CharacterLengthExceededError",
                        too_long(i64::from(i32::MAX)),
                    ));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// `_validate_min_max_value` (properti `min_value`/`max_value` field angka; 0 berarti tanpa batas).
fn min_max(r: &RowRef<'_>, f: &DocField, v: &Value) -> Result<()> {
    if !(f.fieldtype.is_float_like() || f.fieldtype == FieldType::Int) {
        return Ok(());
    }
    let limit = |key: &str| {
        let n = flt(f.extra.get(key).unwrap_or(&Value::Null));
        (!n.is_zero()).then_some(n)
    };
    let value = flt(v);
    let broken = match (limit("min_value"), limit("max_value")) {
        (Some(min), _) if value < min => Some(format!("Value cannot be less than {min} for")),
        (_, Some(max)) if value > max => Some(format!("Value cannot be greater than {max} for")),
        _ => None,
    };
    match broken {
        Some(msg) => Err(Error::validation(format!(
            "{msg} {}: {}",
            r.meta.name,
            r.label(f)
        ))),
        None => Ok(()),
    }
}

const STANDARD_USERS: &[&str] = &["Guest", "Administrator"];

/// `_validate_data_fields`: opsi field Data (`Email`, `Name`, `Phone`, `URL`, `IBAN`) dan skema URL Attach.
/// Field `Phone` (validasi nomor per negara, butuh data `phonenumbers`) belum dicek.
fn data_field(r: &RowRef<'_>, f: &DocField, v: &Value) -> Result<()> {
    let data = text(Some(v));
    let invalid =
        |kind: &'static str, what: &str| Err(Error::validation_kind(kind, format!("{data} {what}")));
    let bad_url = || Err(Error::validation(format!("'{data}' is not a valid URL")));
    if matches!(f.fieldtype, FieldType::Attach | FieldType::AttachImage) && data_option::unsafe_url(&data) {
        return bad_url();
    }
    if f.fieldtype != FieldType::Data {
        return Ok(());
    }
    match f.options.as_deref() {
        Some("Email") => {
            let owner = text(r.row.get("owner"));
            if STANDARD_USERS.contains(&owner.as_str()) && STANDARD_USERS.contains(&data.as_str()) {
                return Ok(());
            }
            match data_option::invalid_email(&data) {
                Some(bad) => Err(Error::validation_kind(
                    "InvalidEmailAddressError",
                    format!("{bad} is not a valid Email Address"),
                )),
                None => Ok(()),
            }
        }
        Some("Name") if !data_option::person_name(data.trim()) => {
            invalid("InvalidNameError", "is not a valid Name")
        }
        Some("Phone") if !data_option::phone(data.trim()) => {
            invalid("InvalidPhoneNumberError", "is not a valid Phone Number")
        }
        Some("URL") if !data_option::url(&data) || data_option::unsafe_url(&data) => bad_url(),
        Some("IBAN") if !data_option::iban(&data) => {
            Err(Error::validation(format!("'{data}' is not a valid IBAN")))
        }
        _ => Ok(()),
    }
}

/// Field `set_only_once` tidak boleh berubah setelah dibuat (`validate_set_only_once`). Seperti Python, hanya
/// field induk; tabel anak dibandingkan per baris.
pub fn set_only_once(reg: &Registry, meta: &DocType, prev: &Row, row: &Row) -> Result<()> {
    for f in meta.fields.iter().filter(|f| f.set_only_once) {
        let (a, b) = (prev.get(&f.fieldname), row.get(&f.fieldname));
        let same = if f.fieldtype.is_table() {
            let child = reg.get(f.options.as_deref().unwrap_or(""))?;
            let rows = |v: Option<&Value>| -> Vec<Row> {
                v.and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_object)
                    .map(|r| {
                        child
                            .value_fields()
                            .map(|f| {
                                (
                                    f.fieldname.clone(),
                                    r.get(&f.fieldname).cloned().unwrap_or(Value::Null),
                                )
                            })
                            .chain([("name".to_string(), r.get("name").cloned().unwrap_or(Value::Null))])
                            .collect()
                    })
                    .collect()
            };
            rows(a) == rows(b)
        } else {
            a.unwrap_or(&Value::Null) == b.unwrap_or(&Value::Null)
        };
        if !same {
            return Err(Error::validation_kind(
                "CannotChangeConstantError",
                format!("Value cannot be changed for {}", f.title()),
            ));
        }
    }
    Ok(())
}

/// Field `unique` tidak boleh sama dengan dokumen lain. Python mengandalkan constraint database lalu memberi
/// `UniqueValidationError`; di sini dicek lebih dulu (constraint tetap menjaga penyimpanan serentak).
pub fn unique(ctx: &mut Ctx<'_>, meta: &DocType, row: &Row) -> Result<()> {
    if meta.issingle {
        return Ok(());
    }
    let name = row.get("name").cloned().unwrap_or(Value::Null);
    for f in meta
        .fields
        .iter()
        .filter(|f| f.unique && f.fieldtype.stores_value())
    {
        let Some(v) = row.get(&f.fieldname).filter(|v| !is_blank(Some(v))) else {
            continue;
        };
        let others = ctx.store.find(&meta.name, &[(f.fieldname.as_str(), v.clone())])?;
        if others.iter().any(|o| o.get("name") != Some(&name)) {
            return Err(Error::validation_kind(
                "UniqueValidationError",
                format!("{} must be unique", f.title()),
            ));
        }
    }
    Ok(())
}

/// Link harus ada, tidak boleh merujuk dokumen batal, dan field `fetch_from` diisi dari dokumen Link
/// (`_validate_links` + `set_fetch_from_value`). Dilewati saat cancel.
pub fn links(ctx: &mut Ctx<'_>, meta: &DocType, row: &mut Row, is_new: bool) -> Result<()> {
    let docstatus = row.get("docstatus").and_then(Value::as_i64).unwrap_or(0);
    let mut invalid = Vec::new();
    let mut cancelled = Vec::new();
    link_row(
        ctx,
        meta,
        row,
        None,
        is_new,
        docstatus,
        meta.is_submittable,
        &mut invalid,
        &mut cancelled,
    )?;
    for (field, child) in meta.table_fields() {
        let child_meta = ctx.doctype(child)?;
        if let Some(Value::Array(items)) = row.get_mut(&field.fieldname) {
            for item in items.iter_mut().filter_map(Value::as_object_mut) {
                let idx = item.get("idx").and_then(Value::as_i64);
                link_row(
                    ctx,
                    child_meta,
                    item,
                    idx,
                    is_new,
                    docstatus,
                    meta.is_submittable,
                    &mut invalid,
                    &mut cancelled,
                )?;
            }
        }
    }
    if !invalid.is_empty() {
        return Err(Error::validation_kind(
            "LinkValidationError",
            format!("Could not find {}", invalid.join(", ")),
        ));
    }
    if !cancelled.is_empty() {
        return Err(Error::validation_kind(
            "CancelledLinkError",
            format!("Cannot link cancelled document: {}", cancelled.join(", ")),
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn link_row(
    ctx: &mut Ctx<'_>,
    meta: &DocType,
    row: &mut Row,
    idx: Option<i64>,
    is_new: bool,
    docstatus: i64,
    parent_submittable: bool,
    invalid: &mut Vec<String>,
    cancelled: &mut Vec<String>,
) -> Result<()> {
    let links: Vec<(&DocField, String)> = meta
        .fields
        .iter()
        .filter_map(|f| match f.fieldtype {
            FieldType::Link => Some((f, f.options.clone().unwrap_or_default())),
            FieldType::DynamicLink => Some((f, text(row.get(f.options.as_deref().unwrap_or(""))))),
            _ => None,
        })
        .collect();
    for (f, target) in links {
        let value = text(row.get(&f.fieldname));
        if value.is_empty() {
            continue;
        }
        let msg = match idx {
            Some(i) => format!("Row #{i}: {}: {value}", f.title()),
            None => format!("{}: {value}", f.title()),
        };
        if target.is_empty() {
            return Err(Error::validation(format!(
                "Options not set for link field {}",
                f.fieldname
            )));
        }
        let target_meta = ctx.registry.get(&target).ok();
        let found = if target == "DocType" {
            ctx.registry.has(&value).then(Row::new)
        } else if target_meta.is_some_and(|m| m.issingle) {
            Some(Row::new())
        } else {
            store::get(ctx.store, &target, &value)?
        };
        let Some(linked) = found else {
            invalid.push(msg);
            continue;
        };
        let prefix = format!("{}.", f.fieldname);
        let fetch: Vec<(String, Value)> = meta
            .fields
            .iter()
            .filter(|df| {
                df.fieldtype.stores_value()
                    && df.fetch_from.as_deref().is_some_and(|s| s.starts_with(&prefix))
                    && (!df.fetch_if_empty || is_blank(row.get(&df.fieldname)))
                    && (is_new || docstatus != DocStatus::Submitted.as_i64() || df.allow_on_submit)
            })
            .map(|df| {
                let source = df
                    .fetch_from
                    .as_deref()
                    .and_then(|s| s.rsplit('.').next())
                    .unwrap_or("");
                (
                    df.fieldname.clone(),
                    linked.get(source).cloned().unwrap_or(Value::Null),
                )
            })
            .collect();
        row.extend(fetch);
        let linked_cancelled =
            linked.get("docstatus").and_then(Value::as_i64) == Some(DocStatus::Cancelled.as_i64());
        if f.fieldname != "amended_from"
            && (parent_submittable || meta.is_submittable)
            && target_meta.is_some_and(|m| m.is_submittable)
            && linked_cancelled
        {
            cancelled.push(msg);
        }
    }
    Ok(())
}

/// Hanya field `allow_on_submit` yang boleh berubah setelah submit (`validate_update_after_submit`).
pub fn update_after_submit(reg: &Registry, meta: &DocType, prev: &Row, row: &Row) -> Result<()> {
    let check = |m: &DocType, old: &Row, new: &Row, idx: Option<i64>| -> Result<()> {
        for f in m
            .fields
            .iter()
            .filter(|f| !f.allow_on_submit && (f.fieldtype.stores_value() || f.fieldtype.is_table()))
        {
            let (a, b) = (old.get(&f.fieldname), new.get(&f.fieldname));
            if is_blank(a) && is_blank(b) {
                continue;
            }
            let changed = if f.fieldtype.is_table() {
                a.and_then(Value::as_array).map_or(0, Vec::len)
                    != b.and_then(Value::as_array).map_or(0, Vec::len)
            } else {
                a.unwrap_or(&Value::Null) != b.unwrap_or(&Value::Null)
            };
            if changed {
                let row_prefix = idx.map(|i| format!("Row #{i}: ")).unwrap_or_default();
                return Err(Error::validation_kind(
                    "UpdateAfterSubmitError",
                    format!(
                        "{row_prefix}Not allowed to change {} after submission from {} to {}",
                        f.title(),
                        text(a),
                        text(b)
                    ),
                ));
            }
        }
        Ok(())
    };
    check(meta, prev, row, None)?;
    for (field, child) in meta.table_fields() {
        let child_meta = reg.get(child)?;
        let old_rows = prev.get(&field.fieldname).and_then(Value::as_array);
        for new_row in row
            .get(&field.fieldname)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
        {
            let old = old_rows
                .into_iter()
                .flatten()
                .filter_map(Value::as_object)
                .find(|o| o.get("name") == new_row.get("name") && !is_blank(new_row.get("name")));
            match old {
                Some(old) => check(
                    child_meta,
                    old,
                    new_row,
                    new_row.get("idx").and_then(Value::as_i64),
                )?,
                None if field.allow_on_submit => {}
                None => {
                    return Err(Error::validation_kind(
                        "UpdateAfterSubmitError",
                        format!("Not allowed to change {} after submission", field.title()),
                    ));
                }
            }
        }
    }
    Ok(())
}
