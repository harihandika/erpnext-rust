//! Rename dokumen dan pembaruan rujukan (FRM-09-005).

use frappe_core::doctypes::{Address, Country, DynamicLink, Gender, Language};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::rename::{RenameOptions, rename};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, document, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    Ok(reg)
}

fn doc<T: frappe_core::meta::serde::de::DeserializeOwned>(v: serde_json::Value) -> Result<T> {
    Ok(serde_json::from_value(v)?)
}

fn message<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(e) => e.to_string(),
        Ok(v) => panic!("expected error, got {v:?}"),
    }
}

fn country(ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
    let mut c: Country = doc(json!({"country_name": name, "code": "id"}))?;
    document::insert(ctx, &mut c)
}

#[test]
fn rename_and_merge_move_links() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    country(&mut ctx, "Indonesia")?;
    country(&mut ctx, "Nusantara Lama")?;

    let mut a: Address = doc(json!({"address_title": "Kantor", "address_type": "Billing",
        "address_line1": "Jl. 1", "city": "Jakarta", "country": "Indonesia"}))?;
    a.links = vec![DynamicLink {
        link_doctype: Some("Country".into()),
        link_name: Some("Indonesia".into()),
        ..DynamicLink::default()
    }];
    document::insert(&mut ctx, &mut a)?;

    assert_eq!(
        message(rename::<Country>(
            &mut ctx,
            "Indonesia",
            "Republik",
            RenameOptions::default()
        )),
        "Country not allowed to be renamed"
    );
    let plain = RenameOptions {
        force: true,
        merge: false,
    };
    assert_eq!(
        message(rename::<Country>(&mut ctx, "Indonesia", "Indonesia", plain)),
        "No changes made because old and new name are the same."
    );
    assert_eq!(
        message(rename::<Country>(&mut ctx, "Indonesia", "Nusantara Lama", plain)),
        "Another Country with name Nusantara Lama exists, select another name"
    );

    assert_eq!(
        rename::<Country>(&mut ctx, "Indonesia", " Republik ", plain)?,
        "Republik"
    );
    let c: Country = document::get(&mut ctx, "Republik")?;
    assert_eq!(c.country_name.as_deref(), Some("Republik"), "field autoname ikut");
    assert!(document::get::<Country>(&mut ctx, "Indonesia").is_err());
    let a: Address = document::get(&mut ctx, "Kantor-Billing")?;
    assert_eq!(a.country.as_deref(), Some("Republik"));
    assert_eq!(a.links[0].link_name.as_deref(), Some("Republik"));

    // Merge: rujukan pindah ke target, dokumen lama hilang.
    let merge = RenameOptions { merge: true, ..plain };
    rename::<Country>(&mut ctx, "Republik", "Nusantara Lama", merge)?;
    let a: Address = document::get(&mut ctx, "Kantor-Billing")?;
    assert_eq!(a.country.as_deref(), Some("Nusantara Lama"));
    assert_eq!(ctx.store.find("Country", &[])?.len(), 1);

    // Baris anak mengikuti induk yang di-rename.
    let force = RenameOptions { force: true, ..plain };
    rename::<Address>(&mut ctx, "Kantor-Billing", "Kantor Pusat", force)?;
    let a: Address = document::get(&mut ctx, "Kantor Pusat")?;
    assert_eq!(a.links.len(), 1);
    let rows = ctx
        .store
        .find("Dynamic Link", &[("parent", Value::from("Kantor Pusat"))])?;
    assert_eq!(rows.len(), 1);
    Ok(())
}

#[test]
fn rename_permission_and_hook() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let mut l: Language = doc(json!({"language_code": "id", "language_name": "Indonesia"}))?;
    document::insert(&mut ctx, &mut l)?;
    let options = RenameOptions::default();
    assert!(message(rename::<Language>(&mut ctx, "id", "1x", options)).starts_with("Name must begin"));
    let mut g: Gender = doc(json!({"gender": "Male"}))?;
    document::insert(&mut ctx, &mut g)?;
    ctx.user = "Guest".into();
    assert!(message(rename::<Gender>(&mut ctx, "Male", "M", options)).starts_with("not permitted"));
    Ok(())
}
