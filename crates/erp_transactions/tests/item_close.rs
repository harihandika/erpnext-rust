//! Tutup baris item, permission company lewat link, dan bantuan pemetaan.

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::permissions::{Perm, has_permission};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, store, test_store, users};

use erp_transactions::item_close::{CloseArgs, update_closed_status};
use erp_transactions::mapper::get_qty_already_mapped;
use erp_transactions::{linked_company_permission, print_settings};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Sales Order", "module": "Selling", "is_submittable": 1, "fields": [
        {"fieldname": "status", "fieldtype": "Data", "label": "Status"},
        {"fieldname": "per_delivered", "fieldtype": "Percent", "label": "Delivered"},
        {"fieldname": "per_billed", "fieldtype": "Percent", "label": "Billed"},
        {"fieldname": "delivery_status", "fieldtype": "Data", "label": "Delivery Status"},
        {"fieldname": "billing_status", "fieldtype": "Data", "label": "Billing Status"},
        {"fieldname": "items", "fieldtype": "Table", "options": "Sales Order Item"}],
        "permissions": [{"role": "System Manager", "read": 1, "write": 1, "submit": 1}]}"#,
    r#"{"name": "Sales Order Item", "module": "Selling", "istable": 1, "fields": [
        {"fieldname": "item_code", "fieldtype": "Data", "label": "Item"},
        {"fieldname": "qty", "fieldtype": "Float", "label": "Qty"},
        {"fieldname": "delivered_qty", "fieldtype": "Float", "label": "Delivered"},
        {"fieldname": "amount", "fieldtype": "Currency", "label": "Amount"},
        {"fieldname": "billed_amt", "fieldtype": "Currency", "label": "Billed"},
        {"fieldname": "closed", "fieldtype": "Check", "label": "Closed"}]}"#,
    r#"{"name": "Company", "module": "Setup", "autoname": "field:company_name", "fields": [
        {"fieldname": "company_name", "fieldtype": "Data", "label": "Company"}],
        "permissions": [{"role": "All", "read": 1}]}"#,
    r#"{"name": "Project", "module": "Projects", "autoname": "field:title", "fields": [
        {"fieldname": "title", "fieldtype": "Data", "label": "Title"},
        {"fieldname": "company", "fieldtype": "Link", "options": "Company", "label": "Company",
         "ignore_user_permissions": 1}],
        "permissions": [{"role": "All", "read": 1}]}"#,
    r#"{"name": "Project Update", "module": "Projects", "fields": [
        {"fieldname": "project", "fieldtype": "Link", "options": "Project", "label": "Project"}],
        "permissions": [{"role": "All", "read": 1, "write": 1}]}"#,
];

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?.load_json(DOCTYPES)?;
    linked_company_permission::register(&mut reg);
    Ok(reg)
}

fn close(ctx: &mut Ctx<'_>, items: Value, closed: i64) -> Result<()> {
    let args = CloseArgs {
        doctype: "Sales Order".into(),
        name: "SO-1".into(),
        item_names: items,
        closed: Value::from(closed),
    };
    update_closed_status(ctx, args)
}

fn order(ctx: &mut Ctx<'_>) -> Result<Row> {
    Ok(store::get(ctx.store, "Sales Order", "SO-1")?.unwrap_or_default())
}

fn percent(row: &Row, key: &str) -> f64 {
    frappe_core::num::flt(row.get(key).unwrap_or(&Value::Null))
        .to_string()
        .parse()
        .unwrap_or(-1.0)
}

#[test]
fn closing_rows_recalculates_and_closes_the_order() -> Result<()> {
    let reg = registry()?;
    let mut db = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *db, &reg, "Administrator");
    ctx.store.insert(
        "Sales Order",
        row(json!({"name": "SO-1", "docstatus": 1, "status": "To Deliver and Bill"})),
    )?;
    for (name, idx, delivered) in [("R1", 1, 5), ("R2", 2, 0)] {
        ctx.store.insert(
            "Sales Order Item",
            row(
                json!({"name": name, "parent": "SO-1", "parenttype": "Sales Order", "parentfield": "items",
                "idx": idx, "docstatus": 1, "item_code": "I1", "qty": 10, "delivered_qty": delivered,
                "amount": 100, "billed_amt": 0, "closed": 0}),
            ),
        )?;
    }

    close(&mut ctx, json!(["R2"]), 1)?;
    let so = order(&mut ctx)?;
    assert_eq!(percent(&so, "per_delivered"), 50.0);
    assert_eq!(so["delivery_status"], json!("Partly Delivered"));
    assert_ne!(so["status"], json!("Closed"));

    close(&mut ctx, json!("[\"R1\"]"), 1)?;
    let so = order(&mut ctx)?;
    assert_eq!(so["status"], json!("Closed"));
    // Semua tertutup: diukur terhadap seluruh tabel.
    assert_eq!(percent(&so, "per_delivered"), 25.0);

    close(&mut ctx, json!(["R1"]), 0)?;
    assert_ne!(order(&mut ctx)?["status"], json!("Closed"));
    assert!(close(&mut ctx, json!([]), 1).is_err());
    Ok(())
}

#[test]
fn linked_documents_follow_company_user_permission() -> Result<()> {
    let reg = registry()?;
    let mut db = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *db, &reg, "Administrator");
    users::add_user(&mut ctx, "u@example.com", "U", &[])?;
    for company in ["A", "B"] {
        ctx.store
            .insert("Company", row(json!({"name": company, "company_name": company})))?;
        ctx.store.insert(
            "Project",
            row(json!({"name": format!("P{company}"), "title": format!("P{company}"), "company": company})),
        )?;
    }
    users::add_user_permission(&mut ctx, "Company", "A", "u@example.com", None, false)?;
    let mut ctx = Ctx::new(&mut *db, &reg, "u@example.com");
    for (project, allowed) in [("PA", true), ("PB", false), ("", true)] {
        let doc = row(json!({"doctype": "Project Update", "project": project}));
        assert_eq!(
            has_permission(&mut ctx, "Project Update", Perm::Read, Some(&doc))?,
            allowed,
            "{project}"
        );
    }
    // Link tersimpan ikut dicek saat menulis.
    ctx.store
        .insert("Project Update", row(json!({"name": "U1", "project": "PB"})))?;
    let moved = row(json!({"doctype": "Project Update", "name": "U1", "project": "PA"}));
    assert!(!has_permission(
        &mut ctx,
        "Project Update",
        Perm::Write,
        Some(&moved)
    )?);
    Ok(())
}

#[test]
fn mapped_qty_and_print_columns() {
    let target = json!({"items": [{"so_detail": "a", "qty": 2}, {"so_detail": "a", "qty": 3},
        {"so_detail": "b", "qty": 0}, {"qty": 9}]});
    let mapped = get_qty_already_mapped(&Value::from(target.to_string()), "so_detail", "qty");
    assert_eq!(mapped.get("a"), Some(&5.0));
    assert_eq!(mapped.get("b"), Some(&0.0));
    assert_eq!(mapped.len(), 2);
    let templates = print_settings::item_table(true);
    assert!(templates.child_templates["items"].contains_key("description"));
    let columns = print_settings::format_columns(
        &["item_code", "description", "uom", "image"],
        &templates.compact_item_fields,
    );
    assert_eq!(columns, ["uom"]);
}
