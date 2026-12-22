//! Aturan pipeline dokumen di luar siklus dasar: back-link saat hapus/cancel, Version log, `doc_events`,
//! `set_only_once`, `unique`, batas angka, dan opsi field Data.

use frappe_core::document::{self, Controller, DocEvent};
use frappe_core::meta::serde::{Deserialize, Serialize};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::meta::{DocBase, DocTypeInfo};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Error, Registry, Result, Row, test_store};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Test Party", "module": "Test", "autoname": "field:title", "track_changes": 1, "fields": [
        {"fieldname": "title", "fieldtype": "Data", "label": "Title", "reqd": 1, "set_only_once": 1},
        {"fieldname": "code", "fieldtype": "Data", "label": "Code", "unique": 1},
        {"fieldname": "email", "fieldtype": "Data", "label": "Email", "options": "Email"},
        {"fieldname": "score", "fieldtype": "Int", "label": "Score", "min_value": 1, "max_value": 10},
        {"fieldname": "enabled", "fieldtype": "Check", "label": "Enabled"},
        {"fieldname": "note", "fieldtype": "Data", "label": "Note"}]}"#,
    r#"{"name": "Test Invoice", "module": "Test", "autoname": "INV-.###", "is_submittable": 1, "fields": [
        {"fieldname": "party", "fieldtype": "Link", "options": "Test Party"},
        {"fieldname": "amended_from", "fieldtype": "Link", "options": "Test Invoice"},
        {"fieldname": "lines", "fieldtype": "Table", "options": "Test Line"}]}"#,
    r#"{"name": "Test Line", "module": "Test", "istable": 1, "fields": [
        {"fieldname": "ref_type", "fieldtype": "Link", "options": "DocType"},
        {"fieldname": "ref_name", "fieldtype": "Dynamic Link", "options": "ref_type"}]}"#,
];

macro_rules! doctype {
    ($name:ident, $doctype:literal) => {
        #[derive(Debug, Default, Clone, Serialize, Deserialize)]
        #[serde(crate = "frappe_core::meta::serde")]
        struct $name {
            #[serde(flatten)]
            base: DocBase,
            #[serde(flatten)]
            fields: serde_json::Map<String, Value>,
        }
        impl DocTypeInfo for $name {
            const DOCTYPE: &'static str = $doctype;
            const MODULE: &'static str = "Test";
            const IS_CHILD: bool = false;
            const IS_SINGLE: bool = false;
            const IS_SUBMITTABLE: bool = false;
            const IS_TREE: bool = false;
            fn base(&self) -> &DocBase {
                &self.base
            }
            fn base_mut(&mut self) -> &mut DocBase {
                &mut self.base
            }
        }
        impl Controller for $name {}
    };
}
doctype!(Party, "Test Party");
doctype!(Invoice, "Test Invoice");

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?.load_json(DOCTYPES)?;
    Ok(reg)
}

fn doc<T: frappe_core::meta::serde::de::DeserializeOwned>(v: Value) -> Result<T> {
    Ok(serde_json::from_value(v)?)
}

fn failure<T: std::fmt::Debug>(r: Result<T>) -> (String, String) {
    match r {
        Err(e) => (e.kind().to_string(), e.to_string()),
        Ok(v) => panic!("expected error, got {v:?}"),
    }
}

fn party(ctx: &mut Ctx<'_>, title: &str) -> Result<Party> {
    let mut p: Party = doc(json!({"title": title}))?;
    document::insert(ctx, &mut p)?;
    Ok(p)
}

#[test]
fn links_block_delete() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    party(&mut ctx, "ACME")?;

    let mut inv: Invoice = doc(json!({"party": "ACME"}))?;
    document::insert(&mut ctx, &mut inv)?;
    let (kind, message) = failure(document::delete::<Party>(&mut ctx, "ACME"));
    assert_eq!(kind, "LinkExistsError");
    assert_eq!(message, "You can disable this Test Party instead of deleting it.");
    assert!(
        document::get::<Party>(&mut ctx, "ACME").is_ok(),
        "hapus dibatalkan"
    );

    Ok(())
}

#[test]
fn cancel_checks_submitted_references_only() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");

    let mut first: Invoice = doc(json!({}))?;
    document::insert(&mut ctx, &mut first)?;
    document::submit(&mut ctx, &mut first)?;
    let mut second: Invoice =
        doc(json!({"lines": [{"ref_type": "Test Invoice", "ref_name": first.base.name}]}))?;
    document::insert(&mut ctx, &mut second)?;

    // Rujukan draft menghalangi hapus, tidak menghalangi cancel.
    document::submit(&mut ctx, &mut second)?;
    let mut blocked = first.clone();
    let (kind, message) = failure(document::cancel(&mut ctx, &mut blocked));
    assert_eq!(kind, "LinkExistsError");
    assert_eq!(
        message,
        format!(
            "Cannot delete or cancel because Test Invoice {} is linked with Test Invoice {}",
            first.base.name, second.base.name
        )
    );
    document::cancel(&mut ctx, &mut second)?;
    document::cancel(&mut ctx, &mut first)?;
    // Rujukan dari dokumen batal: Dynamic Link tidak menghalangi hapus.
    document::delete::<Invoice>(&mut ctx, &first.base.name)?;

    party(&mut ctx, "ACME")?;
    let mut inv: Invoice = doc(json!({"party": "ACME"}))?;
    document::insert(&mut ctx, &mut inv)?;
    let (kind, _) = failure(document::delete::<Party>(&mut ctx, "ACME"));
    assert_eq!(kind, "LinkExistsError");
    document::force_delete::<Party>(&mut ctx, "ACME")?;
    Ok(())
}

#[test]
fn versions_record_changes() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let mut p = party(&mut ctx, "ACME")?;
    assert!(ctx.store.find("Version", &[])?.is_empty(), "insert tidak dicatat");
    document::save(&mut ctx, &mut p)?;
    assert!(ctx.store.find("Version", &[])?.is_empty(), "tanpa perubahan");

    p.fields.insert("note".into(), json!("baru"));
    document::save(&mut ctx, &mut p)?;
    let versions = ctx.store.find("Version", &[("docname", json!("ACME"))])?;
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0]["ref_doctype"], "Test Party");
    let data: Value = serde_json::from_str(versions[0]["data"].as_str().unwrap_or("{}"))?;
    assert_eq!(data["changed"], json!([["note", null, "baru"]]));

    document::delete::<Party>(&mut ctx, "ACME")?;
    assert!(ctx.store.find("Version", &[])?.is_empty(), "riwayat ikut dihapus");
    Ok(())
}

#[test]
fn field_rules() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let mut a: Party = doc(json!({"title": "A", "code": "X", "email": "a@b.com", "score": 5}))?;
    document::insert(&mut ctx, &mut a)?;

    let insert = |ctx: &mut Ctx<'_>, v: Value| -> Result<()> {
        let mut p: Party = doc(v)?;
        document::insert(ctx, &mut p)
    };
    let (kind, message) = failure(insert(&mut ctx, json!({"title": "B", "code": "X"})));
    assert_eq!(
        (kind.as_str(), message.as_str()),
        ("UniqueValidationError", "Code must be unique")
    );
    let (kind, _) = failure(insert(&mut ctx, json!({"title": "B", "email": "salah"})));
    assert_eq!(kind, "InvalidEmailAddressError");
    for score in [-1, 11] {
        let (kind, _) = failure(insert(&mut ctx, json!({"title": "B", "score": score})));
        assert_eq!(kind, "ValidationError");
    }
    insert(&mut ctx, json!({"title": "B"}))?;

    a.fields.insert("title".into(), json!("A2"));
    let (kind, message) = failure(document::save(&mut ctx, &mut a));
    assert_eq!(kind, "CannotChangeConstantError");
    assert_eq!(message, "Value cannot be changed for Title");
    Ok(())
}

fn stamp_note(_: &mut Ctx<'_>, doctype: &str, row: &mut Row) -> Result<()> {
    let seen = row.get("note").and_then(Value::as_str).unwrap_or("").to_string();
    row.insert("note".into(), json!(format!("{seen}[{doctype}]")));
    Ok(())
}

fn stamp_all(_: &mut Ctx<'_>, _: &str, row: &mut Row) -> Result<()> {
    let seen = row.get("note").and_then(Value::as_str).unwrap_or("").to_string();
    row.insert("note".into(), json!(format!("{seen}[*]")));
    Ok(())
}

fn refuse(_: &mut Ctx<'_>, _: &str, _: &mut Row) -> Result<()> {
    Err(Error::validation("no delete"))
}

#[test]
fn doc_events_run_after_controller_hooks() -> Result<()> {
    let mut reg = registry()?;
    reg.doc_event("*", DocEvent::Validate, stamp_all)
        .doc_event("Test Party", DocEvent::Validate, stamp_note)
        .doc_event("Test Party", DocEvent::OnTrash, refuse);
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let p = party(&mut ctx, "ACME")?;
    // DocType dulu, lalu "*".
    assert_eq!(p.fields["note"], "[Test Party][*]");
    let stored = document::get::<Party>(&mut ctx, "ACME")?;
    assert_eq!(stored.fields["note"], "[Test Party][*]");
    assert_eq!(
        failure(document::delete::<Party>(&mut ctx, "ACME")).1,
        "no delete"
    );
    assert!(document::get::<Party>(&mut ctx, "ACME").is_ok());
    Ok(())
}
