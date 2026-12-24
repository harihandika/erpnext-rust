//! Daftar portal (`erpnext/controllers/website_list_for_contact.py`).

use erp_transactions::website_list_for_contact::{
    TransactionList, add_role_for_portal_user, get_customers_suppliers, get_transaction_list,
    has_website_permission, link_portal_users_to_contacts,
};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store, users};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Customer", "module": "Selling", "fields": [
        {"fieldname": "customer_name", "fieldtype": "Data"}]}"#,
    r#"{"name": "Portal User", "module": "Utilities", "istable": 1, "fields": [
        {"fieldname": "user", "fieldtype": "Data"}]}"#,
    r#"{"name": "Sales Order", "module": "Selling", "is_submittable": 1, "fields": [
        {"fieldname": "customer", "fieldtype": "Data", "label": "Customer"},
        {"fieldname": "status", "fieldtype": "Data", "label": "Status"},
        {"fieldname": "currency", "fieldtype": "Data", "label": "Currency"},
        {"fieldname": "grand_total", "fieldtype": "Currency", "label": "Total"},
        {"fieldname": "per_billed", "fieldtype": "Percent", "label": "Billed"},
        {"fieldname": "per_delivered", "fieldtype": "Percent", "label": "Delivered"},
        {"fieldname": "items", "fieldtype": "Table", "options": "Sales Order Item"}]}"#,
    r#"{"name": "Sales Order Item", "module": "Selling", "istable": 1, "fields": [
        {"fieldname": "item_name", "fieldtype": "Data", "label": "Item"},
        {"fieldname": "valuation_rate", "fieldtype": "Currency", "label": "Cost"}]}"#,
];

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn order(ctx: &mut Ctx<'_>, name: &str, customer: &str, item: &str) -> Result<()> {
    ctx.store.insert(
        "Sales Order",
        row(
            json!({"name": name, "docstatus": 1, "customer": customer, "status": "To Bill",
            "currency": "IDR", "grand_total": 100.0, "per_billed": 50.0, "per_delivered": 100.0,
            "creation": format!("2026-01-01 00:00:0{}", &name[3..])}),
        ),
    )?;
    ctx.store.insert(
        "Sales Order Item",
        row(
            json!({"name": format!("{name}-1"), "parent": name, "parenttype": "Sales Order",
            "parentfield": "items", "idx": 1, "docstatus": 1, "item_name": item, "valuation_rate": 7.0}),
        ),
    )
}

#[test]
fn portal_user_sees_own_orders() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    reg.load_json(DOCTYPES)?;
    let mut db = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *db, &reg, "Administrator");
    users::add_role(&mut ctx, "Customer", false)?;
    users::add_role(&mut ctx, "Desk Role", true)?;
    users::add_role(&mut ctx, "System Manager", true)?;
    users::add_user(&mut ctx, "p@x.test", "P", &["Customer"])?;
    ctx.store
        .insert("Customer", row(json!({"name": "K1", "customer_name": "Satu"})))?;
    ctx.store.insert(
        "Portal User",
        row(
            json!({"name": "pu1", "parent": "K1", "parenttype": "Customer", "parentfield": "portal_users",
            "idx": 1, "user": "p@x.test"}),
        ),
    )?;
    order(&mut ctx, "SO-1", "K1", "Meja")?;
    order(&mut ctx, "SO-2", "K2", "Kursi")?;

    ctx.user = "p@x.test".into();
    let parties = get_customers_suppliers(&mut ctx, "Sales Order")?;
    assert_eq!(parties.customers, Some(vec!["K1".to_string()]));
    assert_eq!(parties.suppliers, None);
    assert!(has_website_permission(&mut ctx, "Sales Order", "SO-1")?);
    assert!(!has_website_permission(&mut ctx, "Sales Order", "SO-2")?);

    let list = get_transaction_list(&mut ctx, "Sales Order", &TransactionList::default())?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["name"], Value::from("SO-1"));
    assert_eq!(list[0]["status_display"], Value::from("50.0% Billed, Delivered"));
    assert_eq!(list[0]["items_preview"], Value::from("Meja"));
    assert!(list[0].get("valuation_rate").is_none() && list[0].get("items").is_none());

    // Tanpa role System Manager hanya pesan.
    add_role_for_portal_user(&mut ctx, "p@x.test", "Desk Role")?;
    assert!(
        ctx.store
            .find("Has Role", &[("role", Value::from("Desk Role"))])?
            .is_empty()
    );

    ctx.user = "Administrator".into();
    add_role_for_portal_user(&mut ctx, "p@x.test", "Desk Role")?;
    assert_eq!(
        ctx.store
            .find("Has Role", &[("role", Value::from("Desk Role"))])?
            .len(),
        1
    );
    let user = ctx.store.find("User", &[("name", Value::from("p@x.test"))])?;
    assert_eq!(user[0]["user_type"], Value::from("System User"));

    ctx.store.insert(
        "Contact",
        row(
            json!({"name": "C1", "first_name": "P", "email_id": "P@x.test", "docstatus": 0, "idx": 0,
            "modified": "2026-01-01 00:00:00.000000", "creation": "2026-01-01 00:00:00.000000",
            "owner": "Administrator", "modified_by": "Administrator"}),
        ),
    )?;
    let customer = json!({"name": "K1", "portal_users": [{"user": "p@x.test"}]});
    link_portal_users_to_contacts(&mut ctx, "Customer", &customer, None)?;
    link_portal_users_to_contacts(&mut ctx, "Customer", &customer, None)?;
    let links = ctx.store.find("Dynamic Link", &[("parent", Value::from("C1"))])?;
    assert_eq!(links.len(), 1);
    assert_eq!(links[0]["link_name"], Value::from("K1"));
    Ok(())
}
