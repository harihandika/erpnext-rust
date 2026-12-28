//! `custom::Cache`: hasil dipakai ulang selama tidak ada perubahan lewat Rust, dan dibuang segera setelah Custom
//! Field atau Property Setter ditulis atau dihapus.
//!
//! Sengaja satu tes di berkas sendiri: nomor versi cache berlaku untuk seluruh proses, jadi tes lain yang menulis
//! Custom Field secara paralel akan membuang cache di tengah pemeriksaan.

use std::sync::Arc;

use frappe_core::doctypes::CustomField;
use frappe_core::meta::serde_json::{self, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, custom, document, test_store};

#[test]
fn custom_cache_is_reused_until_a_rust_write() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let cache = custom::Cache::default();
    assert!(cache.get(&mut *store, &reg)?.is_none());

    let mut field: CustomField = serde_json::from_value(json!({"dt": "Gender", "label": "Kode",
        "fieldtype": "Data"}))?;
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
