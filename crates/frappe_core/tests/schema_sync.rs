//! Sinkron tabel ke DocType di PostgreSQL (`PgStore::sync_table`, port `DBTable.sync`/`PostgresTable.alter`).
//! Butuh fitur `postgres` dan `FRAPPE_TEST_PG_URL`; tanpa itu tes dilewati.
#![cfg(feature = "postgres")]

use frappe_core::meta::DocType;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::schema::CurrentColumn;
use frappe_core::{PgStore, Registry, Result, Row, Store};

fn probe(fields: Value) -> Result<DocType> {
    let text = json!({"name": "Sync Probe", "module": "Test", "sort_field": "modified", "fields": fields});
    Ok(DocType::from_json(&text.to_string())?)
}

fn column<'a>(columns: &'a [CurrentColumn], name: &str) -> Option<&'a CurrentColumn> {
    columns.iter().find(|c| c.name == name)
}

fn store() -> Result<Option<(PgStore, Registry)>> {
    let Ok(url) = std::env::var("FRAPPE_TEST_PG_URL") else {
        return Ok(None);
    };
    let mut reg = Registry::default();
    reg.load_json(frappe_core::CORE_DOCTYPE_JSON)?;
    let store = PgStore::temp_schema(&url, &reg)?;
    Ok(Some((store, reg)))
}

/// Tabel yang dibuat `create_table` sudah sesuai menurut `alter_table`. Satu-satunya tambahan, seperti di Frappe,
/// adalah index `modified` untuk tabel anak dengan `sort_field` `modified` (tidak dibuat oleh `create`). Sinkron
/// kedua tidak mengubah apa pun.
#[test]
fn created_tables_need_no_alter() -> Result<()> {
    let Some((mut store, reg)) = store()? else {
        return Ok(());
    };
    for dt in reg.doctypes() {
        for statement in store.sync_table(dt)? {
            assert!(
                dt.istable && statement.contains("_modified_index"),
                "{}: {statement}",
                dt.name
            );
        }
        assert_eq!(store.sync_table(dt)?, Vec::<String>::new(), "{}", dt.name);
    }
    Ok(())
}

#[test]
fn sync_adds_changes_and_drops_like_frappe() -> Result<()> {
    let Some((mut store, _)) = store()? else {
        return Ok(());
    };
    let v1 = probe(json!([
        {"fieldname": "title", "fieldtype": "Data"},
        {"fieldname": "level", "fieldtype": "Data"},
        {"fieldname": "ref", "fieldtype": "Data", "unique": 1},
        {"fieldname": "note", "fieldtype": "Data", "search_index": 1}
    ]))?;
    assert!(store.sync_table(&v1)?[0].starts_with("create table"));
    let row: Row = json!({"name": "P1", "title": "A", "level": "7", "ref": "R1", "note": "x"})
        .as_object()
        .cloned()
        .unwrap_or_default();
    store.insert("Sync Probe", row)?;

    let v2 = probe(json!([
        {"fieldname": "title", "fieldtype": "Data", "default": "Tanpa judul"},
        {"fieldname": "level", "fieldtype": "Int", "default": "3"},
        {"fieldname": "code", "fieldtype": "Data", "search_index": 1},
        {"fieldname": "ref", "fieldtype": "Data", "unique": 1},
        {"fieldname": "note", "fieldtype": "Data"},
        {"fieldname": "day", "fieldtype": "Date"}
    ]))?;
    let applied = store.sync_table(&v2)?;
    assert!(!applied.is_empty());
    assert_eq!(
        store.sync_table(&v2)?,
        Vec::<String>::new(),
        "sinkron kedua tidak mengubah apa pun"
    );

    let columns = store.table_columns_description("tabSync Probe")?;
    let level = column(&columns, "level");
    assert_eq!(level.map(|c| c.column_type.as_str()), Some("int"));
    assert_eq!(level.and_then(|c| c.default.as_deref()), Some("3"));
    assert!(level.is_some_and(|c| c.not_nullable));
    assert!(
        column(&columns, "code").is_some_and(|c| c.index),
        "search_index baru diberi index"
    );
    assert!(
        column(&columns, "note").is_some_and(|c| !c.index),
        "index lama dihapus"
    );
    assert_eq!(
        column(&columns, "title").and_then(|c| c.default.as_deref()),
        Some("'Tanpa judul'")
    );
    assert!(column(&columns, "day").is_some());
    let rows = store.find("Sync Probe", &[("name", json!("P1"))])?;
    assert_eq!(
        rows.first().map(|r| &r["level"]),
        Some(&json!(7)),
        "nilai lama dikonversi"
    );

    let v3 = probe(json!([
        {"fieldname": "title", "fieldtype": "Data", "default": "Tanpa judul"},
        {"fieldname": "level", "fieldtype": "Int", "default": "3"},
        {"fieldname": "code", "fieldtype": "Data", "search_index": 1},
        {"fieldname": "note", "fieldtype": "Data"},
        {"fieldname": "day", "fieldtype": "Date"}
    ]))?;
    store.sync_table(&v3)?;
    let columns = store.table_columns_description("tabSync Probe")?;
    assert!(
        column(&columns, "ref").is_some_and(|c| !c.unique),
        "unique field yang dihapus dari DocType dilepas, kolomnya tetap"
    );
    assert_eq!(store.sync_table(&v3)?, Vec::<String>::new());
    Ok(())
}
