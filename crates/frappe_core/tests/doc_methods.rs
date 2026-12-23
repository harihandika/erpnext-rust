//! `run_doc_method`, `msgprint`, dan `autoname = autoincrement` (`frappe.handler`, `frappe.model.naming`).

use frappe_core::document::{self, Controller};
use frappe_core::meta::serde::{Deserialize, Serialize};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::meta::{DocBase, DocTypeInfo};
use frappe_core::method::{self, DocMethod};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Error, Registry, Result, Row, test_store};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Test Board", "module": "Test", "autoname": "field:title", "fields": [
        {"fieldname": "title", "fieldtype": "Data", "label": "Title", "reqd": 1},
        {"fieldname": "count", "fieldtype": "Int", "label": "Count"},
        {"fieldname": "notes", "fieldtype": "Table", "options": "Test Note"}],
        "permissions": [{"role": "All", "read": 1}]}"#,
    r#"{"name": "Test Note", "module": "Test", "istable": 1, "autoname": "autoincrement", "fields": [
        {"fieldname": "note", "fieldtype": "Data", "label": "Note"}]}"#,
    r#"{"name": "Test Log", "module": "Test", "autoname": "autoincrement", "fields": [
        {"fieldname": "note", "fieldtype": "Data", "label": "Note"}]}"#,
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
doctype!(Board, "Test Board");
doctype!(Log, "Test Log");

fn add_count(ctx: &mut Ctx<'_>, row: &mut Row, args: Value) -> Result<Value> {
    let by = args.get("by").and_then(Value::as_i64).unwrap_or(1);
    let count = row.get("count").and_then(Value::as_i64).unwrap_or(0) + by;
    row.insert("count".into(), count.into());
    ctx.msgprint_with(format!("Ditambah {by}"), "Hitung", Some("green"));
    Ok(json!(count))
}

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?.load_json(DOCTYPES)?;
    frappe_core::builtin::register(&mut reg)?;
    reg.controller::<Board>().doc_method(
        "Test Board",
        "add_count",
        DocMethod::new(add_count).methods(&["POST"]),
    );
    Ok(reg)
}

fn form(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

#[test]
fn autoincrement_names_parents_and_children() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let mut board: Board = serde_json::from_value(json!({
        "title": "A", "notes": [{"note": "satu"}, {"note": "dua"}]
    }))?;
    document::insert(&mut ctx, &mut board)?;

    let board: Board = document::get(&mut ctx, "A")?;
    let names: Vec<&str> = board.fields["notes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n["name"].as_str())
        .collect();
    assert_eq!(names, ["1", "2"]);

    // Baris yang sudah bernama dipertahankan saat disimpan ulang.
    let mut board = board;
    if let Some(Value::Array(rows)) = board.fields.get_mut("notes") {
        rows.push(json!({"note": "tiga"}));
    }
    document::save(&mut ctx, &mut board)?;
    let board: Board = document::get(&mut ctx, "A")?;
    assert_eq!(board.fields["notes"][2]["name"], json!("3"));
    assert_eq!(board.fields["notes"].as_array().map(Vec::len), Some(3));

    for expected in ["1", "2"] {
        let mut log: Log = serde_json::from_value(json!({"note": "x"}))?;
        document::insert(&mut ctx, &mut log)?;
        assert_eq!(log.base.name, expected);
        assert_eq!(document::get::<Log>(&mut ctx, expected)?.base.name, expected);
    }
    Ok(())
}

#[test]
fn run_doc_method_on_stored_and_form_documents() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let mut board: Board = serde_json::from_value(json!({"title": "A", "count": 4}))?;
    document::insert(&mut ctx, &mut board)?;

    let call = json!({"dt": "Test Board", "dn": "A", "method": "add_count", "args": "{\"by\": 3}"});
    let out = method::execute(&mut ctx, "run_doc_method", "POST", form(call.clone()))?;
    assert_eq!(out, json!(7));
    assert_eq!(ctx.response_docs.len(), 1);
    assert_eq!(ctx.response_docs[0]["count"], json!(7));
    assert_eq!(ctx.response_docs[0]["doctype"], json!("Test Board"));
    assert_eq!(ctx.messages.len(), 1);
    assert_eq!(
        ctx.messages[0].to_json(),
        json!({"message": "Ditambah 3", "title": "Hitung", "indicator": "green"})
    );

    // Hanya metode HTTP yang diizinkan method itu.
    let out = method::execute(&mut ctx, "run_doc_method", "GET", form(call));
    assert!(matches!(out, Err(Error::PermissionDenied(_))), "{out:?}");

    // `docs` dari form: dokumen baru belum disimpan.
    let docs = json!({"doctype": "Test Board", "__islocal": 1, "title": "B", "count": 1}).to_string();
    let out = method::execute(
        &mut ctx,
        "frappe.handler.run_doc_method",
        "POST",
        form(json!({"docs": docs, "method": "add_count"})),
    )?;
    assert_eq!(out, json!(2));

    // Dokumen tersimpan yang berubah sejak dibuka ditolak (`check_if_latest`).
    let stale =
        json!({"doctype": "Test Board", "name": "A", "title": "A", "modified": "2000-01-01 00:00:00"});
    let out = method::execute(
        &mut ctx,
        "run_doc_method",
        "POST",
        form(json!({"docs": stale, "method": "add_count"})),
    );
    assert!(matches!(out, Err(Error::Conflict { .. })), "{out:?}");

    let out = method::execute(
        &mut ctx,
        "run_doc_method",
        "POST",
        form(json!({"dt": "Test Board", "dn": "A", "method": "hapus"})),
    );
    assert!(matches!(out, Err(Error::PermissionDenied(m)) if m.contains("not whitelisted")));

    let target = method::doc_method_target(&form(json!({"docs": docs, "method": "add_count"})));
    assert_eq!(target, Some(("Test Board".into(), "add_count".into())));
    Ok(())
}
