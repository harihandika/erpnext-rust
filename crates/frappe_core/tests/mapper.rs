//! `get_mapped_doc` (`frappe.model.mapper`).

use frappe_core::mapper::{TableMap, get_mapped_doc};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Error, Registry, Result, Row, test_store};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Test Party", "module": "Test", "fields": [
        {"fieldname": "territory", "fieldtype": "Data", "label": "Territory"}]}"#,
    r#"{"name": "Test Offer", "module": "Test", "fields": [
        {"fieldname": "customer", "fieldtype": "Link", "options": "Test Party", "label": "Customer"},
        {"fieldname": "secret", "fieldtype": "Data", "label": "Secret", "no_copy": 1},
        {"fieldname": "items", "fieldtype": "Table", "options": "Test Offer Item"}]}"#,
    r#"{"name": "Test Offer Item", "module": "Test", "istable": 1, "fields": [
        {"fieldname": "item", "fieldtype": "Data", "label": "Item"},
        {"fieldname": "qty", "fieldtype": "Int", "label": "Qty"}]}"#,
    r#"{"name": "Test Deal", "module": "Test", "fields": [
        {"fieldname": "customer", "fieldtype": "Link", "options": "Test Party", "label": "Customer"},
        {"fieldname": "territory", "fieldtype": "Data", "label": "Territory",
         "fetch_from": "customer.territory"},
        {"fieldname": "offer", "fieldtype": "Link", "options": "Test Offer", "label": "Offer"},
        {"fieldname": "secret", "fieldtype": "Data", "label": "Secret"},
        {"fieldname": "lines", "fieldtype": "Table", "options": "Test Deal Item"}]}"#,
    r#"{"name": "Test Deal Item", "module": "Test", "istable": 1, "fields": [
        {"fieldname": "item", "fieldtype": "Data", "label": "Item"},
        {"fieldname": "qty", "fieldtype": "Int", "label": "Qty"},
        {"fieldname": "offer", "fieldtype": "Link", "options": "Test Offer", "label": "Offer"},
        {"fieldname": "offer_item", "fieldtype": "Data", "label": "Offer Item"}]}"#,
];

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn child(name: &str, parent: &str, idx: i64, item: &str, qty: i64) -> Row {
    row(
        json!({"name": name, "parent": parent, "parenttype": "Test Offer", "parentfield": "items",
        "idx": idx, "docstatus": 1, "item": item, "qty": qty}),
    )
}

#[test]
fn maps_parent_and_children() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?.load_json(DOCTYPES)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.store
        .insert("Test Party", row(json!({"name": "P", "territory": "Jawa"})))?;
    ctx.store.insert(
        "Test Offer",
        row(json!({"name": "OFF-1", "docstatus": 1, "customer": "P", "secret": "x"})),
    )?;
    ctx.store.insert(
        "Test Offer",
        row(json!({"name": "OFF-2", "docstatus": 0, "customer": "P"})),
    )?;
    ctx.store
        .insert("Test Offer Item", child("a", "OFF-1", 1, "Pena", 4))?;
    ctx.store
        .insert("Test Offer Item", child("b", "OFF-1", 2, "Habis", 0))?;

    let maps = || {
        [
            TableMap::new("Test Offer", "Test Deal").require("docstatus", 1),
            TableMap::new("Test Offer Item", "Test Deal Item")
                .fields(&[("name", "offer_item")])
                .when(|r| r.get("qty").is_some_and(|q| frappe_core::num::cint(q, 0) != 0))
                .then(|_, source, target, parent| {
                    let qty = source.get("qty").map_or(0, |q| frappe_core::num::cint(q, 0));
                    target.insert("qty".into(), Value::from(qty / 2));
                    let offer = parent.get("name").cloned().unwrap_or(Value::Null);
                    target.insert("offer".into(), offer);
                    Ok(())
                }),
        ]
    };
    let mapped = get_mapped_doc(&mut ctx, "Test Offer", "OFF-1", &mut maps(), None)?;
    let deal = Value::Object(mapped.target);
    assert_eq!(deal["doctype"], json!("Test Deal"));
    assert_eq!(deal["customer"], json!("P"));
    assert_eq!(deal["territory"], json!("Jawa"));
    assert_eq!(deal["offer"], json!("OFF-1"));
    assert_eq!(deal.get("secret"), None);
    assert_eq!(deal["lines"].as_array().map(Vec::len), Some(1));
    assert_eq!(deal["lines"][0]["item"], json!("Pena"));
    assert_eq!(deal["lines"][0]["qty"], json!(2));
    assert_eq!(deal["lines"][0]["offer"], json!("OFF-1"));
    assert_eq!(deal["lines"][0]["offer_item"], json!("a"));
    assert_eq!(deal["lines"][0]["idx"], json!(1));
    assert_eq!(deal["lines"][0]["parentfield"], json!("lines"));

    let draft = get_mapped_doc(&mut ctx, "Test Offer", "OFF-2", &mut maps(), None);
    assert!(matches!(draft, Err(Error::Validation { .. })), "{draft:?}");
    Ok(())
}
