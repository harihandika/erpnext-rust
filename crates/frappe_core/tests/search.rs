//! Pencarian Link (FRM-06-003).

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::search::{LinkResult, SearchArgs, search_link};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, test_store, users};

const THING: &str = r#"{"name": "Thing", "module": "Test", "autoname": "field:code", "title_field": "title",
  "show_title_field_in_link": 1, "search_fields": "city", "fields": [
    {"fieldname": "code", "fieldtype": "Data"}, {"fieldname": "title", "fieldtype": "Data"},
    {"fieldname": "city", "fieldtype": "Data"}, {"fieldname": "disabled", "fieldtype": "Check"}],
  "permissions": [{"role": "All", "read": 1}]}"#;

fn names(results: &[LinkResult]) -> Vec<&str> {
    results.iter().map(|r| r.value.as_str()).collect()
}

fn only_codes(_: &mut Ctx<'_>, args: &SearchArgs) -> Result<Vec<Vec<Value>>> {
    Ok(vec![vec![json!(format!("Q-{}", args.txt))]])
}

#[test]
fn search_matches_orders_and_filters() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?.load_json(&[THING])?;
    builtin::register(&mut reg)?;
    reg.search_query("app.queries.codes", only_codes);
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    users::add_user(&mut ctx, "budi@example.com", "Budi", &[])?;
    for (code, title, city, disabled) in [
        ("B-AB", "Baut", "Bogor", 0),
        ("AB-1", "Antena", "Depok", 0),
        ("AB-2", "AB-2", "Depok", 0),
        ("Z-1", "Kabel AB", "Solo", 0),
        ("AB-9", "Mati", "Solo", 1),
        ("C-1", "Cat", "Abepura", 0),
    ] {
        let row = json!({"name": code, "code": code, "title": title, "city": city, "disabled": disabled,
            "idx": 0, "docstatus": 0, "creation": "2026-12-22 00:00:00"});
        let Value::Object(row) = row else { continue };
        ctx.store.insert("Thing", row)?;
    }

    let search = |ctx: &mut Ctx<'_>, v: Value| -> Result<Vec<LinkResult>> {
        search_link(ctx, frappe_core::meta::serde_json::from_value(v)?)
    };
    let found = search(&mut ctx, json!({"doctype": "Thing", "txt": "ab"}))?;
    // Yang namanya diawali teks lebih dulu (urut nama), lalu sisanya; yang disabled tidak ikut.
    assert_eq!(names(&found), ["AB-1", "AB-2", "B-AB", "C-1", "Z-1"]);
    assert_eq!(found[0].label.as_deref(), Some("Antena"));
    assert_eq!(found[0].description, "AB-1, Depok");
    assert_eq!(found[1].description, "AB-2, Depok", "nama selalu ikut deskripsi");

    let paged = search(
        &mut ctx,
        json!({"doctype": "Thing", "txt": "ab", "page_length": 2}),
    )?;
    assert_eq!(paged.len(), 2);
    let filtered = search(
        &mut ctx,
        json!({"doctype": "Thing", "txt": "", "filters": "{\"city\": \"Solo\", \"include_disabled\": 1}"}),
    )?;
    let mut solo = names(&filtered);
    solo.sort_unstable();
    assert_eq!(solo, ["AB-9", "Z-1"]);

    let custom = search(
        &mut ctx,
        json!({"doctype": "Thing", "txt": "x", "query": "app.queries.codes"}),
    )?;
    assert_eq!(names(&custom), ["Q-x"]);

    ctx.user = "budi@example.com".into();
    assert_eq!(
        search(&mut ctx, json!({"doctype": "Thing", "txt": "baut"}))?.len(),
        1
    );
    ctx.user = "Guest".into();
    assert!(search(&mut ctx, json!({"doctype": "Thing", "txt": "baut"})).is_err());
    Ok(())
}
