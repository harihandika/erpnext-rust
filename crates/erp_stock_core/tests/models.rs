//! STK-01-001: semua DocType Stock inti bisa dibuat tabelnya dan dibaca-tulis tanpa kehilangan nilai.

use erp_stock_core::{DOCTYPE_JSON, Warehouse};
use frappe_core::meta::serde_json::{self, Value, json};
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
    for f in dt.value_fields() {
        let value = match f.fieldtype {
            FieldType::Check => json!(1),
            FieldType::Int => json!(42),
            FieldType::Float | FieldType::Currency | FieldType::Percent => json!(12.5),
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
fn every_stock_doctype_round_trips() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(DOCTYPE_JSON)?;
    assert_eq!(reg.doctypes().count(), 40);
    let mut store = test_store(&reg)?; // PostgreSQL: tabel dibuat dari metadata
    let mut checked = 0;
    let mut names: Vec<String> = reg.doctypes().map(|d| d.name.clone()).collect();
    names.sort();
    for name in names {
        let dt = reg.get(&name)?;
        if dt.issingle {
            continue;
        }
        let mut row = sample(dt);
        // `autoincrement`: kolom name bertipe bigint. Penamaannya sendiri belum didukung pipeline (FRM-04-004).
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
        checked += 1;
    }
    assert!(checked >= 38, "{checked}");
    Ok(())
}

#[test]
fn generated_structs_read_api_documents() -> Result<()> {
    let warehouse: Warehouse = serde_json::from_value(json!({"warehouse_name": "Gudang", "is_group": 1}))?;
    assert!(warehouse.is_group);
    Ok(())
}
