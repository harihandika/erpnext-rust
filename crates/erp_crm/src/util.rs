//! Fungsi bantu bersama modul CRM: akses baris, nilai Single, catatan CRM (`CRMNote`), dan kunci nomor telepon
//! (CRM-04-005, port `crm/doctype/utils.py`).

use frappe_core::doctypes::{Event, EventParticipants, ToDo};
use frappe_core::meta::chrono::NaiveDateTime;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Result, collab, document, single, store};

use crate::CrmNote;

/// `PHONE_NUMBER_MATCH_LENGTH`: jumlah digit terakhir yang dibandingkan.
pub const PHONE_NUMBER_MATCH_LENGTH: usize = 10;
/// `MINIMUM_PHONE_NUMBER_LENGTH`: nomor yang lebih pendek tidak dicocokkan.
pub const MINIMUM_PHONE_NUMBER_LENGTH: usize = 7;

pub(crate) fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

pub(crate) fn opt(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_string())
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

/// `frappe.has_permission(doctype, ptype, name)`; `false` bila dokumen tidak ada.
pub(crate) fn can(ctx: &mut Ctx<'_>, doctype: &str, ptype: frappe_core::Perm, name: &str) -> Result<bool> {
    match get_row(ctx, doctype, name)? {
        Some(row) => frappe_core::permissions::has_permission(ctx, doctype, ptype, Some(&row)),
        None => Ok(false),
    }
}

/// `frappe.db.get_value(doctype, filters, field)` sebagai teks (kosong bila tidak ada).
pub(crate) fn value(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    filters: &[(&str, Value)],
    field: &str,
) -> Result<String> {
    let mut rows = find(ctx, doctype, filters)?;
    rows.sort_by(|a, b| text(b, "creation").cmp(text(a, "creation")));
    Ok(rows
        .first()
        .map(|r| text(r, field).to_string())
        .unwrap_or_default())
}

/// Field Check di Single DocType (`frappe.db.get_single_value`); `false` bila DocType tidak terdaftar.
pub(crate) fn single_flag(ctx: &mut Ctx<'_>, doctype: &str, field: &str) -> Result<bool> {
    if !ctx.registry.has(doctype) {
        return Ok(false);
    }
    Ok(cint(&single::get_value(ctx, doctype, field)?, 0) != 0)
}

/// Field Int di Single DocType.
pub(crate) fn single_int(ctx: &mut Ctx<'_>, doctype: &str, field: &str) -> Result<i64> {
    if !ctx.registry.has(doctype) {
        return Ok(0);
    }
    Ok(cint(&single::get_value(ctx, doctype, field)?, 0))
}

/// `strip_number`: hanya digit, tanpa nol di depan.
pub fn strip_number(number: &str) -> String {
    number
        .chars()
        .filter(char::is_ascii_digit)
        .collect::<String>()
        .trim_start_matches('0')
        .to_string()
}

/// `get_phone_number_key`: digit terakhir yang dipakai membandingkan nomor, atau `None` bila terlalu pendek.
pub fn get_phone_number_key(number: &str) -> Option<String> {
    let digits = strip_number(number);
    if digits.len() < MINIMUM_PHONE_NUMBER_LENGTH {
        return None;
    }
    Some(digits[digits.len().saturating_sub(PHONE_NUMBER_MATCH_LENGTH)..].to_string())
}

/// `get_phone_number_like_pattern`: pola LIKE longgar untuk nomor tersimpan dengan format apa pun.
pub fn get_phone_number_like_pattern(key: &str) -> String {
    let tail = &key[key.len().saturating_sub(MINIMUM_PHONE_NUMBER_LENGTH)..];
    let mut out = String::from("%");
    for (i, c) in tail.chars().enumerate() {
        if i > 0 {
            out.push('%');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// `get_leads_with_phone_number` (dan `get_contacts_with_phone_number` untuk `Contact Phone`): nama dokumen yang
/// salah satu field teleponnya cocok dengan `number`.
pub fn matching_phone_numbers(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    fields: &[&str],
    number: &str,
) -> Result<Vec<String>> {
    let Some(key) = get_phone_number_key(number) else {
        return Ok(Vec::new());
    };
    let mut rows = find(ctx, doctype, &[])?;
    rows.sort_by(|a, b| text(b, "creation").cmp(text(a, "creation")));
    let mut out: Vec<String> = Vec::new();
    for row in rows {
        let hit = fields
            .iter()
            .any(|f| get_phone_number_key(text(&row, f)).as_deref() == Some(key.as_str()));
        let name = if doctype == "Contact Phone" {
            text(&row, "parent")
        } else {
            text(&row, "name")
        };
        if hit && !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
    }
    Ok(out)
}

/// `get_last_issue_from_customer`: Issue terbaru pelanggan (`name`, `subject`, `customer`).
pub fn get_last_issue_from_customer(ctx: &mut Ctx<'_>, customer: &str) -> Result<Option<Row>> {
    let mut issues = find(ctx, "Issue", &[("customer", Value::from(customer))])?;
    issues.sort_by(|a, b| text(b, "creation").cmp(text(a, "creation")));
    Ok(issues.into_iter().next().map(|mut issue| {
        issue.retain(|key, _| matches!(key.as_str(), "name" | "subject" | "customer"));
        issue
    }))
}

/// `get_scheduled_employees_for_popup`: user karyawan aktif yang berjaga sekarang pada Communication Medium.
pub fn get_scheduled_employees_for_popup(ctx: &mut Ctx<'_>, medium: &str) -> Result<Vec<String>> {
    let Some(row) = get_row(ctx, "Communication Medium", medium)? else {
        return Ok(Vec::new());
    };
    if int(&row, "disabled") == 1 {
        return Ok(Vec::new());
    }
    let now = ctx.now();
    let time = now.format("%H:%M:%S").to_string();
    let weekday = now.format("%A").to_string();
    // Time disimpan sebagai "H:MM:SS" atau "HH:MM:SS".
    let padded = |value: &str| format!("{value:0>8}");
    let mut groups: Vec<String> = find(
        ctx,
        "Communication Medium Timeslot",
        &[
            ("parent", Value::from(medium)),
            ("day_of_week", Value::from(weekday.as_str())),
        ],
    )?
    .iter()
    .filter(|slot| padded(text(slot, "from_time")) <= time && padded(text(slot, "to_time")) >= time)
    .map(|slot| text(slot, "employee_group").to_string())
    .collect();
    let catch_all = text(&row, "catch_all");
    if groups.is_empty() && !catch_all.is_empty() {
        groups.push(catch_all.to_string());
    }
    let mut users = std::collections::BTreeSet::new();
    for group in groups {
        let members = find(
            ctx,
            "Employee Group Table",
            &[("parent", Value::from(group.as_str()))],
        )?;
        for member in members {
            let Some(employee) = get_row(ctx, "Employee", text(&member, "employee"))? else {
                continue;
            };
            let user = text(&employee, "user_id");
            if text(&employee, "status") == "Active" && !user.is_empty() {
                users.insert(user.to_string());
            }
        }
    }
    Ok(users.into_iter().collect())
}

/// `CRMNote.set_note_authors`: catatan lama mempertahankan penulisnya; catatan baru diberi pengguna dan waktu
/// sekarang, kecuali salinan catatan Lead sumber (`source_leads`) yang penulisnya sudah terisi.
pub(crate) fn set_note_authors(
    ctx: &mut Ctx<'_>,
    notes: &mut [CrmNote],
    previous: Option<&[CrmNote]>,
    source_leads: &[String],
) -> Result<()> {
    let saved = previous.unwrap_or(&[]);
    let mut new_rows = Vec::new();
    for (i, row) in notes.iter_mut().enumerate() {
        match saved
            .iter()
            .find(|p| !row.base.name.is_empty() && p.base.name == row.base.name)
        {
            Some(p) => {
                row.added_by = p.added_by.clone();
                row.added_on = p.added_on;
            }
            None => new_rows.push(i),
        }
    }
    let carried = new_rows
        .iter()
        .any(|i| notes[*i].added_by.is_some() && notes[*i].added_on.is_some());
    let mut lead_notes: Vec<(String, String, Option<NaiveDateTime>)> = Vec::new();
    if carried {
        for lead in source_leads {
            for n in find(
                ctx,
                "CRM Note",
                &[
                    ("parenttype", Value::from("Lead")),
                    ("parent", Value::from(lead.as_str())),
                ],
            )? {
                let mut n = n;
                n.retain(|_, v| !v.is_null());
                let note: CrmNote = frappe_core::meta::serde_json::from_value(Value::Object(n))?;
                lead_notes.push((
                    s(&note.note).to_string(),
                    s(&note.added_by).to_string(),
                    note.added_on,
                ));
            }
        }
    }
    let now = ctx.now();
    for i in new_rows {
        let row = &mut notes[i];
        let key = (
            s(&row.note).to_string(),
            s(&row.added_by).to_string(),
            row.added_on,
        );
        if !(row.added_by.is_some() && row.added_on.is_some() && lead_notes.contains(&key)) {
            row.added_by = Some(ctx.user.clone());
            row.added_on = Some(now);
        }
    }
    Ok(())
}

/// Kolom standar yang tidak pernah disalin `get_mapped_doc` (`default_fields` + `child_table_fields`).
const NO_MAP: &[&str] = &[
    "doctype",
    "name",
    "owner",
    "creation",
    "modified",
    "modified_by",
    "docstatus",
    "idx",
    "parent",
    "parentfield",
    "parenttype",
    "amended_from",
];

/// Bagian `get_mapped_doc` yang dipakai CRM: `target` (dokumen baru dengan default) diisi field bernama sama dari
/// `source` (kecuali `no_copy` di sumber/tujuan, tabel, dan kolom standar), lalu `field_map` (`sumber -> tujuan`;
/// sumber `doctype` berarti nama DocType sumber, sumber berupa tabel menyalin barisnya tanpa nama).
pub(crate) fn map_fields(
    ctx: &Ctx<'_>,
    source_doctype: &str,
    source: &Row,
    target: &mut Row,
    target_doctype: &str,
    field_map: &[(&str, &str)],
) -> Result<()> {
    let source_meta = ctx.doctype(source_doctype)?;
    let target_meta = ctx.doctype(target_doctype)?;
    let skip = |name: &str| {
        NO_MAP.contains(&name)
            || source_meta
                .field(name)
                .is_some_and(|f| f.no_copy || f.fieldtype.is_table())
    };
    for f in target_meta.value_fields() {
        if f.no_copy || skip(&f.fieldname) {
            continue;
        }
        let Some(v) = source.get(&f.fieldname) else {
            continue;
        };
        if v.is_null() || v.as_str() == Some("") {
            continue;
        }
        target.insert(f.fieldname.clone(), v.clone());
    }
    for (from, to) in field_map {
        let v = if *from == "doctype" {
            Value::from(source_doctype)
        } else {
            source.get(*from).cloned().unwrap_or(Value::Null)
        };
        let v = match v {
            Value::Array(rows) => Value::Array(
                rows.into_iter()
                    .map(|r| match r {
                        Value::Object(mut row) => {
                            for k in NO_MAP {
                                row.remove(*k);
                            }
                            Value::Object(row)
                        }
                        other => other,
                    })
                    .collect(),
            ),
            other => other,
        };
        if !v.is_null() {
            target.insert((*to).to_string(), v);
        }
    }
    Ok(())
}

/// Validasi alamat email sederhana (`validate_email_address(throw=True)`).
pub(crate) fn validate_email_address(email: &str) -> Result<()> {
    let email = email.trim();
    let valid = email.split_once('@').is_some_and(|(local, domain)| {
        !local.is_empty()
            && domain.contains('.')
            && !domain.starts_with('.')
            && !domain.ends_with('.')
            && !email.contains(char::is_whitespace)
            && !domain.contains('@')
    });
    if valid {
        Ok(())
    } else {
        Err(Error::validation_kind(
            "InvalidEmailAddressError",
            format!("{email} is not a valid Email Address"),
        ))
    }
}

/// `parse_full_name`: nama depan, tengah, belakang.
pub(crate) fn parse_full_name(full_name: &str) -> (Option<String>, Option<String>, Option<String>) {
    let names: Vec<&str> = full_name.split_whitespace().collect();
    let first = names.first().map(|s| (*s).to_string());
    let middle = (names.len() > 2).then(|| names[1..names.len() - 1].join(" "));
    let last = (names.len() > 1).then(|| names[names.len() - 1].to_string());
    (first, middle, last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_number_keys() {
        assert_eq!(strip_number("+91 78883-83332"), "917888383332");
        assert_eq!(strip_number("07888383332"), "7888383332");
        assert_eq!(
            get_phone_number_key("+91 78883-83332").as_deref(),
            Some("7888383332")
        );
        assert_eq!(get_phone_number_key("12345"), None);
        assert_eq!(get_phone_number_like_pattern("7888383332"), "%8%3%8%3%3%3%2%");
        assert_eq!(
            parse_full_name("Ani Budi Citra"),
            (Some("Ani".into()), Some("Budi".into()), Some("Citra".into()))
        );
        assert_eq!(parse_full_name("Ani"), (Some("Ani".into()), None, None));
        assert!(validate_email_address("a@b.co").is_ok());
        assert!(validate_email_address("a@b").is_err());
    }
}

/// `can_read_source`: Lead/Opportunity asal boleh disalin catatannya.
fn can_read_source(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<bool> {
    Ok(ctx.flags.ignore_permissions || can(ctx, doctype, frappe_core::Perm::Read, name)?)
}

/// `copy_comments`: komentar dokumen asal disalin ke `target`.
pub(crate) fn copy_comments(
    ctx: &mut Ctx<'_>,
    (doctype, name): (&str, &str),
    (target_doctype, target): (&str, &str),
) -> Result<()> {
    if !can_read_source(ctx, doctype, name)? {
        return Ok(());
    }
    let comments = find(
        ctx,
        "Comment",
        &[
            ("reference_doctype", Value::from(doctype)),
            ("reference_name", Value::from(name)),
            ("comment_type", Value::from("Comment")),
        ],
    )?;
    for comment in comments {
        collab::add_comment(ctx, target_doctype, target, "Comment", text(&comment, "content"))?;
    }
    Ok(())
}

/// `link_open_tasks`: ToDo terbuka dipindahkan ke `target`.
pub(crate) fn link_open_tasks(
    ctx: &mut Ctx<'_>,
    (doctype, name): (&str, &str),
    (target_doctype, target): (&str, &str),
) -> Result<()> {
    if !can_read_source(ctx, doctype, name)? {
        return Ok(());
    }
    let todos = find(
        ctx,
        "ToDo",
        &[
            ("reference_type", Value::from(doctype)),
            ("reference_name", Value::from(name)),
            ("status", Value::from("Open")),
        ],
    )?;
    for todo in todos {
        let mut doc: ToDo = document::get(ctx, text(&todo, "name"))?;
        doc.reference_type = Some(target_doctype.into());
        doc.reference_name = Some(target.into());
        document::save(ctx, &mut doc)?;
    }
    Ok(())
}

/// `link_open_events`: `target` ditambahkan sebagai peserta Event terbuka milik dokumen asal.
pub(crate) fn link_open_events(
    ctx: &mut Ctx<'_>,
    (doctype, name): (&str, &str),
    (target_doctype, target): (&str, &str),
) -> Result<()> {
    if !can_read_source(ctx, doctype, name)? {
        return Ok(());
    }
    let participants = find(
        ctx,
        "Event Participants",
        &[
            ("reference_doctype", Value::from(doctype)),
            ("reference_docname", Value::from(name)),
        ],
    )?;
    for participant in participants {
        let event_name = text(&participant, "parent").to_string();
        let open = get_row(ctx, "Event", &event_name)?.is_some_and(|e| text(&e, "status") == "Open");
        if !open {
            continue;
        }
        let mut event: Event = document::get(ctx, &event_name)?;
        event.event_participants.push(EventParticipants {
            reference_doctype: Some(target_doctype.into()),
            reference_docname: Some(target.into()),
            ..EventParticipants::default()
        });
        document::save(ctx, &mut event)?;
    }
    Ok(())
}
