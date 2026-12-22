//! Master sederhana: dibuat, dibaca, dan dihapus lewat pipeline dokumen (nama, field wajib, permission).

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::meta::{DocType, FieldType};
use frappe_core::resource::{create_doc, delete_doc, read_doc};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store};

/// Isi minimal: field wajib saja.
fn required(meta: &DocType) -> Row {
    let mut row = Row::new();
    for f in meta.value_fields().filter(|f| f.reqd) {
        let value = match f.fieldtype {
            FieldType::Check | FieldType::Int => json!(1),
            FieldType::Float | FieldType::Currency | FieldType::Percent => json!(1),
            FieldType::Date => json!("2026-12-22"),
            FieldType::Datetime => json!("2026-12-22 10:00:00"),
            FieldType::Select => Value::from(
                f.options
                    .as_deref()
                    .and_then(|o| o.lines().find(|l| !l.is_empty()))
                    .unwrap_or(""),
            ),
            _ => json!("Contoh"),
        };
        row.insert(f.fieldname.clone(), value);
    }
    row
}

#[test]
fn create_read_delete() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_crm::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    for doctype in [
        "Competitor",
        "Market Segment",
        "Opportunity Lost Reason",
        "Opportunity Type",
        "Sales Stage",
    ] {
        let meta = reg.get(doctype)?;
        let mut data = required(meta);
        if meta
            .autoname
            .as_deref()
            .is_none_or(|a| a.eq_ignore_ascii_case("prompt"))
        {
            data.insert("name".into(), json!("Contoh"));
        }
        if let Some(field) = meta.autoname.as_deref().and_then(|a| a.strip_prefix("field:")) {
            data.entry(field.to_string()).or_insert_with(|| json!("Contoh"));
        }
        let created = create_doc(&mut ctx, doctype, data.clone())?;
        let name = created
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        assert!(!name.is_empty(), "{doctype}");
        let saved = read_doc(&mut ctx, doctype, &name)?;
        for (key, value) in data.iter().filter(|(k, _)| *k != "name") {
            if value.is_string() {
                assert_eq!(saved.get(key), Some(value), "{doctype}.{key}");
            }
        }
        if meta.fields.iter().any(|f| f.reqd && f.fieldtype.stores_value()) {
            assert!(
                create_doc(&mut ctx, doctype, Row::new()).is_err(),
                "{doctype}: field wajib"
            );
        }
        delete_doc(&mut ctx, doctype, &name)?;
        assert!(read_doc(&mut ctx, doctype, &name).is_err(), "{doctype}: terhapus");
    }
    Ok(())
}
