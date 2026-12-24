//! Promotional Scheme: validasi slab dan pembentukan Pricing Rule.

use erp_transactions::promotional_scheme::{on_trash, on_update, validate};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, test_store};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Pricing Rule", "module": "Accounts", "fields": [
        {"fieldname": "title", "fieldtype": "Data"}, {"fieldname": "promotional_scheme", "fieldtype": "Data"},
        {"fieldname": "promotional_scheme_id", "fieldtype": "Data"},
        {"fieldname": "applicable_for", "fieldtype": "Data"}, {"fieldname": "customer", "fieldtype": "Data"},
        {"fieldname": "disable", "fieldtype": "Check"}]}"#,
    r#"{"name": "Coupon Code", "module": "Accounts", "fields": [
        {"fieldname": "pricing_rule", "fieldtype": "Link", "options": "Pricing Rule"}]}"#,
];

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn scheme() -> Value {
    json!({"name": "Promo", "selling": 1, "apply_on": "Item Code", "applicable_for": "Customer",
        "customer": [{"customer": "K1"}, {"customer": "K2"}],
        "items": [{"item_code": "A", "uom": "Nos"}],
        "price_discount_slabs": [{"name": "s1", "idx": 1, "min_qty": 1.0, "max_qty": 5.0,
            "rate_or_discount": "Discount Percentage", "discount_percentage": 10.0, "min_amount": 0.0}]})
}

#[test]
fn overlapping_slabs_are_rejected() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?.load_json(DOCTYPES)?;
    let mut db = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *db, &reg, "Administrator");
    let mut doc = scheme();
    validate(&mut ctx, &doc)?;
    doc["price_discount_slabs"] = json!([
        {"name": "s1", "idx": 1, "min_qty": 1.0, "max_qty": 5.0},
        {"name": "s2", "idx": 2, "min_qty": 5.0, "max_qty": 0.0}]);
    assert!(validate(&mut ctx, &doc).is_err());
    doc["price_discount_slabs"][1]["min_qty"] = Value::from(6.0);
    validate(&mut ctx, &doc)?;
    doc["customer"] = json!([]);
    assert!(validate(&mut ctx, &doc).is_err());
    Ok(())
}

#[test]
fn rules_follow_slabs_and_applicable_for() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?.load_json(DOCTYPES)?;
    let mut db = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *db, &reg, "Administrator");
    let changes = on_update(&mut ctx, &scheme())?;
    assert!(changes.delete.is_empty());
    assert_eq!(changes.save.len(), 2);
    let first = &changes.save[0];
    assert_eq!(first["customer"], Value::from("K1"));
    assert_eq!(first["promotional_scheme_id"], Value::from("s1"));
    assert_eq!(first["price_or_product_discount"], Value::from("Price"));
    assert_eq!(first["items"][0]["item_code"], Value::from("A"));
    assert_eq!(first["discount_percentage"], Value::from(10.0));

    // Aturan lama: satu untuk customer yang dicabut, satu untuk slab terhapus yang dipakai kupon.
    for (name, slab, customer) in [("PR-1", "s1", "K1"), ("PR-2", "s1", "K9"), ("PR-3", "lama", "K1")] {
        ctx.store.insert(
            "Pricing Rule",
            row(
                json!({"name": name, "promotional_scheme": "Promo", "promotional_scheme_id": slab,
                "applicable_for": "Customer", "customer": customer, "disable": 0,
                "creation": "2026-01-01 00:00:00.000000"}),
            ),
        )?;
    }
    ctx.store
        .insert("Coupon Code", row(json!({"name": "C1", "pricing_rule": "PR-3"})))?;
    let changes = on_update(&mut ctx, &scheme())?;
    assert_eq!(changes.delete, vec!["PR-2".to_string()]);
    assert_eq!(changes.disable, vec!["PR-3".to_string()]);
    let names: Vec<&str> = changes.save.iter().filter_map(|r| r["name"].as_str()).collect();
    assert_eq!(names, vec!["PR-1"]);
    assert_eq!(changes.save.len(), 2);
    assert_eq!(on_trash(&mut ctx, "Promo")?.len(), 3);
    Ok(())
}
