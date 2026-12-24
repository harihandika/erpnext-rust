//! Subkontrak masuk: validasi Stock Entry dan pembaruan qty order.

use erp_transactions::subcontracting_inward_controller::{
    get_fg_reference_names, update_order_quantities, update_received_items, validate,
};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, test_store};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Item", "module": "Stock", "fields": [
        {"fieldname": "is_customer_provided_item", "fieldtype": "Check"}]}"#,
    r#"{"name": "Subcontracting Inward Order", "module": "Subcontracting", "fields": [
        {"fieldname": "customer_warehouse", "fieldtype": "Data"}]}"#,
    r#"{"name": "Subcontracting Inward Order Item", "module": "Subcontracting", "istable": 1, "fields": [
        {"fieldname": "item_code", "fieldtype": "Data"}, {"fieldname": "delivery_warehouse", "fieldtype": "Data"},
        {"fieldname": "stock_uom", "fieldtype": "Data"}, {"fieldname": "qty", "fieldtype": "Float"},
        {"fieldname": "produced_qty", "fieldtype": "Float"}, {"fieldname": "delivered_qty", "fieldtype": "Float"},
        {"fieldname": "returned_qty", "fieldtype": "Float"}]}"#,
    r#"{"name": "Subcontracting Inward Order Received Item", "module": "Subcontracting", "istable": 1, "fields": [
        {"fieldname": "rm_item_code", "fieldtype": "Data"}, {"fieldname": "reference_name", "fieldtype": "Data"},
        {"fieldname": "received_qty", "fieldtype": "Float"}, {"fieldname": "returned_qty", "fieldtype": "Float"},
        {"fieldname": "consumed_qty", "fieldtype": "Float"}, {"fieldname": "work_order_qty", "fieldtype": "Float"},
        {"fieldname": "rate", "fieldtype": "Currency"}]}"#,
];

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn num(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => s.parse().unwrap_or(f64::NAN),
        _ => f64::NAN,
    }
}

fn setup(ctx: &mut Ctx<'_>) -> Result<()> {
    ctx.store
        .insert("Item", row(json!({"name": "RM", "is_customer_provided_item": 1})))?;
    ctx.store.insert(
        "Subcontracting Inward Order",
        row(json!({"name": "SCIO-1", "customer_warehouse": "CW"})),
    )?;
    ctx.store.insert(
        "Subcontracting Inward Order Received Item",
        row(
            json!({"name": "rm1", "parent": "SCIO-1", "parenttype": "Subcontracting Inward Order",
            "parentfield": "received_items", "idx": 1, "docstatus": 1, "rm_item_code": "RM",
            "reference_name": "fg1", "received_qty": 10.0, "returned_qty": 0.0, "consumed_qty": 4.0,
            "work_order_qty": 6.0, "rate": 10.0}),
        ),
    )?;
    ctx.store.insert(
        "Subcontracting Inward Order Item",
        row(
            json!({"name": "fg1", "parent": "SCIO-1", "parenttype": "Subcontracting Inward Order",
            "parentfield": "items", "idx": 1, "docstatus": 1, "item_code": "FG", "delivery_warehouse": "DW",
            "qty": 10.0, "produced_qty": 8.0, "delivered_qty": 5.0, "returned_qty": 0.0, "stock_uom": "Nos"}),
        ),
    )
}

#[test]
fn receipts_and_deliveries_update_order_rows() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?.load_json(DOCTYPES)?;
    let mut db = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *db, &reg, "Administrator");
    setup(&mut ctx)?;

    let mut receipt = json!({"purpose": "Receive from Customer", "subcontracting_inward_order": "SCIO-1",
        "items": [{"idx": 1, "item_code": "RM", "against_fg": "fg1", "t_warehouse": "CW", "transfer_qty": 4.0,
            "basic_rate": 20.0}]});
    validate(&mut ctx, &mut receipt)?;
    assert_eq!(receipt["items"][0]["scio_detail"], Value::from("rm1"));
    assert_eq!(num(&receipt["items"][0]["customer_provided_item_cost"]), 20.0);
    update_received_items(&mut ctx, &receipt, true)?;
    let stored = ctx.store.find(
        "Subcontracting Inward Order Received Item",
        &[("name", Value::from("rm1"))],
    )?;
    assert_eq!(num(&stored[0]["received_qty"]), 14.0);
    // Saldo 6 @10 ditambah 4 @20 = 14.
    assert_eq!(num(&stored[0]["rate"]), 14.0);

    receipt["items"][0]["t_warehouse"] = Value::from("Lain");
    assert!(validate(&mut ctx, &mut receipt).is_err());

    let returned = json!({"purpose": "Return Raw Material to Customer", "subcontracting_inward_order": "SCIO-1",
        "items": [{"idx": 1, "item_code": "RM", "scio_detail": "rm1", "s_warehouse": "CW",
            "transfer_qty": 9.0}]});
    assert!(validate(&mut ctx, &mut returned.clone()).is_err());

    let mut delivery = json!({"purpose": "Subcontracting Delivery", "subcontracting_inward_order": "SCIO-1",
        "items": [{"idx": 1, "item_code": "FG", "scio_detail": "fg1", "transfer_qty": 3.0}]});
    validate(&mut ctx, &mut delivery)?;
    update_order_quantities(&mut ctx, &delivery, true)?;
    let fg = ctx.store.find(
        "Subcontracting Inward Order Item",
        &[("name", Value::from("fg1"))],
    )?;
    assert_eq!(num(&fg[0]["delivered_qty"]), 8.0);
    assert!(validate(&mut ctx, &mut delivery).is_err());

    let names = get_fg_reference_names(&mut ctx, "FG", 0, 10, "SCIO-1")?;
    assert_eq!(names, vec![json!(["fg1", "FG", "DW"])]);
    Ok(())
}
