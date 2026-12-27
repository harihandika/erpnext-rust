//! Custom Field dan Property Setter (FRM-02-004).

use frappe_core::doctypes::{CustomField, Gender, PropertySetter};
use frappe_core::meta::serde_json::{self, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, custom, document, test_store};

fn doc<T: frappe_core::meta::serde::de::DeserializeOwned>(v: serde_json::Value) -> Result<T> {
    Ok(serde_json::from_value(v)?)
}

fn message<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(e) => e.to_string(),
        Ok(v) => panic!("expected error, got {v:?}"),
    }
}

#[test]
fn custom_fields_and_property_setters_change_meta_and_schema() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    assert!(custom::apply(&mut *store, &reg)?.is_none());

    {
        let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
        let mut field: CustomField = doc(json!({"dt": "Gender", "label": "Short Code!",
            "fieldtype": "Data", "insert_after": "append", "reqd": 1}))?;
        document::insert(&mut ctx, &mut field)?;
        assert_eq!(field.base.name, "Gender-custom_short_code");

        let mut again: CustomField = doc(json!({"dt": "Gender", "fieldname": "gender",
            "label": "Gender", "fieldtype": "Data"}))?;
        assert_eq!(
            message(document::insert(&mut ctx, &mut again)),
            "A field with the name gender already exists in Gender"
        );

        field.fieldtype = Some("Int".into());
        assert_eq!(
            message(document::save(&mut ctx, &mut field)),
            "Fieldtype of custom_short_code in Gender cannot be changed from Data to Int"
        );

        for value in ["0", "1"] {
            let mut ps: PropertySetter = doc(json!({"doctype_or_field": "DocType",
                "doc_type": "Gender", "property": "track_changes", "property_type": "Check",
                "value": value}))?;
            document::insert(&mut ctx, &mut ps)?;
            assert_eq!(ps.base.name, "Gender-main-track_changes");
        }
        assert_eq!(
            ctx.store.find("Property Setter", &[])?.len(),
            1,
            "yang lama diganti"
        );
    }

    let changed = custom::apply(&mut *store, &reg)?;
    let changed = changed.as_ref().unwrap_or(&reg);
    let meta = changed.get("Gender")?;
    assert!(meta.track_changes);
    let names: Vec<&str> = meta.fields.iter().map(|f| f.fieldname.as_str()).collect();
    assert_eq!(names, ["gender", "custom_short_code"]);
    assert_eq!(reg.get("Gender")?.fields.len(), 1, "registri asal tidak berubah");

    // Validasi, kolom database, dan nilai di `extra` mengikuti meta baru.
    let mut ctx = Ctx::new(&mut *store, changed, "Administrator");
    let mut g: Gender = doc(json!({"gender": "Other"}))?;
    assert!(message(document::insert(&mut ctx, &mut g)).contains("mandatory"));
    let mut g: Gender = doc(json!({"gender": "Other", "custom_short_code": "O"}))?;
    document::insert(&mut ctx, &mut g)?;
    let read: Gender = document::get(&mut ctx, "Other")?;
    assert_eq!(read.extra["custom_short_code"], "O");

    document::delete::<CustomField>(&mut ctx, "Gender-custom_short_code")?;
    let after = custom::apply(&mut *store, &reg)?;
    let after = after.as_ref().unwrap_or(&reg);
    assert_eq!(after.get("Gender")?.fields.len(), 1);
    Ok(())
}

/// `custom::Cache`: hasil dipakai ulang selama tidak ada perubahan lewat Rust, dan dibuang segera setelah Custom
/// Field atau Property Setter ditulis atau dihapus.
#[test]
fn custom_cache_is_reused_until_a_rust_write() -> Result<()> {
    use std::sync::Arc;

    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let cache = custom::Cache::default();
    assert!(cache.get(&mut *store, &reg)?.is_none());

    let mut field: CustomField = doc(json!({"dt": "Gender", "label": "Kode", "fieldtype": "Data"}))?;
    {
        let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
        document::insert(&mut ctx, &mut field)?;
    }
    let first = cache
        .get(&mut *store, &reg)?
        .expect("penyesuaian terlihat setelah ditulis");
    assert_eq!(first.get("Gender")?.fields.len(), 2);
    let again = cache.get(&mut *store, &reg)?.expect("dari cache");
    assert!(Arc::ptr_eq(&first, &again), "tanpa perubahan, objek yang sama");

    {
        let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
        document::delete::<CustomField>(&mut ctx, &field.base.name)?;
    }
    let after = cache.get(&mut *store, &reg)?;
    assert!(
        after.is_none_or(|r| r.get("Gender").is_ok_and(|m| m.fields.len() == 1)),
        "penghapusan terlihat segera"
    );
    Ok(())
}
