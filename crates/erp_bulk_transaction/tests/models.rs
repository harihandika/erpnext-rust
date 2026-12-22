//! Semua DocType erp_bulk_transaction bisa dibuat tabelnya dan dibaca-tulis tanpa kehilangan nilai.

use erp_bulk_transaction::DOCTYPE_JSON;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::meta::{DocType, FieldType};
use frappe_core::{Registry, Result, Row, test_store};

fn sample(dt: &DocType) -> Row {
    let mut row = Row::new();
    for (k, v) in [
        ("name", json!("sample")),
        ("docstatus", json!(0)),
        ("idx", json!(1)),
    ] {
        row.insert(k.into(), v);
    }
    for f in dt.value_fields().filter(|f| !f.is_virtual()) {
        let value = match f.fieldtype {
            FieldType::Check => json!(1),
            FieldType::Int => json!(42),
            FieldType::Float
            | FieldType::Currency
            | FieldType::Percent
            | FieldType::Rating
            | FieldType::Duration => json!(12.5),
            FieldType::Date => json!("2026-12-22"),
            FieldType::Datetime => json!("2026-12-22 10:20:30.000000"),
            FieldType::Time => json!("10:20:30.000000"),
            FieldType::Json => json!("{}"),
            _ => json!("teks"),
        };
        row.insert(f.fieldname.clone(), value);
    }
    row
}

#[test]
fn every_doctype_round_trips() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(DOCTYPE_JSON)?;
    assert_eq!(reg.doctypes().count(), 2);
    let mut store = test_store(&reg)?; // PostgreSQL: tabel dibuat dari metadata
    let mut names: Vec<String> = reg.doctypes().map(|d| d.name.clone()).collect();
    names.sort();
    for name in names {
        let dt = reg.get(&name)?;
        if dt.issingle || dt.is_virtual {
            continue;
        }
        let mut row = sample(dt);
        // `autoincrement`: kolom name bertipe bigint.
        let name_value = if dt.autoname.as_deref() == Some("autoincrement") {
            row.insert("name".into(), json!(7));
            json!(7)
        } else {
            json!("sample")
        };
        store.insert(&name, row.clone())?;
        let found = store.find(&name, &[("name", name_value)])?;
        for (key, value) in &row {
            let got = found[0].get(key).unwrap_or(&Value::Null);
            // PostgreSQL mengembalikan numeric sebagai teks desimal (format `document::to_row`).
            let same = match value.as_f64() {
                Some(a) => got.as_f64().or_else(|| got.as_str()?.parse().ok()) == Some(a),
                None => got == value,
            };
            assert!(same, "{name}.{key}: {value} dibaca {got}");
        }
    }
    Ok(())
}
