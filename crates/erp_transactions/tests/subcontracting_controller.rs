//! Bahan baku subkontrak (`erpnext/controllers/subcontracting_controller.py`).

use erp_transactions::subcontracting_controller::{
    before_validate, calculate_additional_costs, get_available_materials, get_materials_from_supplier,
    make_rm_stock_entry, set_supplied_items_from_bom, subcontract_data, update_consumed_qty_in_order,
    validate_items,
};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, test_store};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Item", "module": "Stock", "fields": [
        {"fieldname": "item_name", "fieldtype": "Data"}, {"fieldname": "description", "fieldtype": "Data"},
        {"fieldname": "variant_of", "fieldtype": "Data"}, {"fieldname": "is_stock_item", "fieldtype": "Check"},
        {"fieldname": "is_sub_contracted_item", "fieldtype": "Check"},
        {"fieldname": "is_customer_provided_item", "fieldtype": "Check"},
        {"fieldname": "allow_alternative_item", "fieldtype": "Check"}]}"#,
    r#"{"name": "BOM", "module": "Manufacturing", "is_submittable": 1, "fields": [
        {"fieldname": "item", "fieldtype": "Data"}, {"fieldname": "quantity", "fieldtype": "Float"},
        {"fieldname": "is_active", "fieldtype": "Check"}]}"#,
    r#"{"name": "BOM Item", "module": "Manufacturing", "istable": 1, "fields": [
        {"fieldname": "item_code", "fieldtype": "Data"}, {"fieldname": "item_name", "fieldtype": "Data"},
        {"fieldname": "description", "fieldtype": "Data"}, {"fieldname": "stock_uom", "fieldtype": "Data"},
        {"fieldname": "source_warehouse", "fieldtype": "Data"}, {"fieldname": "stock_qty", "fieldtype": "Float"},
        {"fieldname": "base_rate", "fieldtype": "Currency"},
        {"fieldname": "conversion_factor", "fieldtype": "Float"},
        {"fieldname": "is_phantom_item", "fieldtype": "Check"}, {"fieldname": "bom_no", "fieldtype": "Data"},
        {"fieldname": "sourced_by_supplier", "fieldtype": "Check"}]}"#,
    r#"{"name": "Purchase Order Item", "module": "Buying", "istable": 1, "fields": [
        {"fieldname": "qty", "fieldtype": "Float"}, {"fieldname": "subcontracted_qty", "fieldtype": "Float"}]}"#,
    r#"{"name": "Subcontracting Order", "module": "Subcontracting", "is_submittable": 1, "fields": [
        {"fieldname": "company", "fieldtype": "Data"}, {"fieldname": "supplier", "fieldtype": "Data"},
        {"fieldname": "supplier_warehouse", "fieldtype": "Data"},
        {"fieldname": "supplied_items", "fieldtype": "Table", "options": "Subcontracting Order Supplied Item"}]}"#,
    r#"{"name": "Subcontracting Order Supplied Item", "module": "Subcontracting", "istable": 1, "fields": [
        {"fieldname": "main_item_code", "fieldtype": "Data"}, {"fieldname": "rm_item_code", "fieldtype": "Data"},
        {"fieldname": "stock_uom", "fieldtype": "Data"}, {"fieldname": "reserve_warehouse", "fieldtype": "Data"},
        {"fieldname": "required_qty", "fieldtype": "Float"},
        {"fieldname": "total_supplied_qty", "fieldtype": "Float"},
        {"fieldname": "consumed_qty", "fieldtype": "Float"}]}"#,
    r#"{"name": "Stock Entry", "module": "Stock", "is_submittable": 1, "fields": [
        {"fieldname": "company", "fieldtype": "Data"}, {"fieldname": "purpose", "fieldtype": "Data"},
        {"fieldname": "posting_date", "fieldtype": "Date"}, {"fieldname": "posting_time", "fieldtype": "Data"},
        {"fieldname": "is_return", "fieldtype": "Check"}, {"fieldname": "to_warehouse", "fieldtype": "Data"},
        {"fieldname": "purchase_order", "fieldtype": "Data"},
        {"fieldname": "subcontracting_order", "fieldtype": "Data"},
        {"fieldname": "items", "fieldtype": "Table", "options": "Stock Entry Detail"}]}"#,
    r#"{"name": "Stock Entry Detail", "module": "Stock", "istable": 1, "fields": [
        {"fieldname": "item_code", "fieldtype": "Data"}, {"fieldname": "subcontracted_item", "fieldtype": "Data"},
        {"fieldname": "sco_rm_detail", "fieldtype": "Data"}, {"fieldname": "transfer_qty", "fieldtype": "Float"},
        {"fieldname": "s_warehouse", "fieldtype": "Data"}, {"fieldname": "t_warehouse", "fieldtype": "Data"}]}"#,
    r#"{"name": "Subcontracting Receipt Item", "module": "Subcontracting", "istable": 1, "fields": [
        {"fieldname": "subcontracting_order", "fieldtype": "Data"}]}"#,
    r#"{"name": "Subcontracting Receipt Supplied Item", "module": "Subcontracting", "istable": 1, "fields": [
        {"fieldname": "rm_item_code", "fieldtype": "Data"}, {"fieldname": "main_item_code", "fieldtype": "Data"},
        {"fieldname": "reference_name", "fieldtype": "Data"},
        {"fieldname": "consumed_qty", "fieldtype": "Float"}]}"#,
];

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn insert(ctx: &mut Ctx<'_>, doctype: &str, value: Value) -> Result<()> {
    ctx.store.insert(doctype, row(value))
}

fn num(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => s.parse().unwrap_or(f64::NAN),
        _ => f64::NAN,
    }
}

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?.load_json(DOCTYPES)?;
    Ok(reg)
}

fn setup(ctx: &mut Ctx<'_>) -> Result<()> {
    for (name, sub) in [("FG", 1), ("RM", 0)] {
        insert(
            ctx,
            "Item",
            json!({"name": name, "item_name": name, "is_stock_item": 1, "is_sub_contracted_item": sub}),
        )?;
    }
    insert(
        ctx,
        "BOM",
        json!({"name": "BOM-FG", "item": "FG", "quantity": 2.0, "is_active": 1, "docstatus": 1}),
    )?;
    insert(
        ctx,
        "BOM Item",
        json!({"name": "bi1", "parent": "BOM-FG", "parenttype": "BOM", "parentfield": "items", "idx": 1,
            "docstatus": 1, "item_code": "RM", "item_name": "RM", "stock_uom": "Nos", "stock_qty": 6.0,
            "base_rate": 5.0, "conversion_factor": 1.0, "sourced_by_supplier": 0, "is_phantom_item": 0}),
    )?;
    insert(
        ctx,
        "Purchase Order Item",
        json!({"name": "poi1", "parent": "PO-1", "parenttype": "Purchase Order", "parentfield": "items",
            "idx": 1, "qty": 10.0, "subcontracted_qty": 0.0}),
    )?;
    insert(
        ctx,
        "Subcontracting Order",
        json!({"name": "SCO-1", "docstatus": 1, "company": "Co", "supplier": "S", "supplier_warehouse": "SW"}),
    )?;
    insert(
        ctx,
        "Subcontracting Order Supplied Item",
        json!({"name": "sup1", "parent": "SCO-1", "parenttype": "Subcontracting Order",
            "parentfield": "supplied_items", "idx": 1, "docstatus": 1, "main_item_code": "FG",
            "rm_item_code": "RM", "stock_uom": "Nos", "reserve_warehouse": "Stores",
            "required_qty": 12.0, "total_supplied_qty": 0.0, "consumed_qty": 0.0}),
    )
}

#[test]
fn order_materials_come_from_bom() -> Result<()> {
    let reg = registry()?;
    let mut db = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *db, &reg, "Administrator");
    setup(&mut ctx)?;
    let mut doc = json!({"company": "Co", "purchase_order": "PO-1", "set_reserve_warehouse": "Stores",
        "items": [{"name": "r1", "idx": 1, "item_code": "FG", "item_name": "FG", "qty": 4.0, "rate": 2.0,
            "bom": "BOM-FG", "purchase_order_item": "poi1"}, {"idx": 2}]});
    before_validate(&mut doc);
    assert_eq!(doc["items"].as_array().map(Vec::len), Some(1));
    validate_items(&mut ctx, "Subcontracting Order", &mut doc)?;
    assert_eq!(num(&doc["items"][0]["amount"]), 8.0);
    set_supplied_items_from_bom(&mut ctx, "Subcontracting Order", &mut doc)?;
    let supplied = &doc["supplied_items"][0];
    assert_eq!(supplied["rm_item_code"], Value::from("RM"));
    assert_eq!(num(&supplied["required_qty"]), 12.0);
    assert_eq!(num(&supplied["amount"]), 60.0);
    assert_eq!(supplied["reserve_warehouse"], Value::from("Stores"));

    doc["items"][0]["qty"] = Value::from(20.0);
    assert!(validate_items(&mut ctx, "Subcontracting Order", &mut doc).is_err());
    Ok(())
}

#[test]
fn transfers_minus_receipts_remain_at_supplier() -> Result<()> {
    let reg = registry()?;
    let mut db = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *db, &reg, "Administrator");
    setup(&mut ctx)?;

    let entry = make_rm_stock_entry(&mut ctx, "Subcontracting Order", "SCO-1", &[], None)?;
    assert_eq!(entry["purpose"], Value::from("Send to Subcontractor"));
    assert_eq!(entry["to_warehouse"], Value::from("SW"));
    assert_eq!(entry["subcontracting_order"], Value::from("SCO-1"));
    assert_eq!(num(&entry["items"][0]["qty"]), 12.0);
    assert_eq!(entry["items"][0]["sco_rm_detail"], Value::from("sup1"));
    assert_eq!(entry["items"][0]["s_warehouse"], Value::from("Stores"));

    insert(
        &mut ctx,
        "Stock Entry",
        json!({"name": "STE-1", "docstatus": 1, "company": "Co", "purpose": "Send to Subcontractor",
            "posting_date": "2026-01-01", "posting_time": "10:00:00", "is_return": 0,
            "subcontracting_order": "SCO-1"}),
    )?;
    insert(
        &mut ctx,
        "Stock Entry Detail",
        json!({"name": "std1", "parent": "STE-1", "parenttype": "Stock Entry", "parentfield": "items", "idx": 1,
            "docstatus": 1, "item_code": "RM", "subcontracted_item": "FG", "sco_rm_detail": "sup1",
            "transfer_qty": 12.0, "s_warehouse": "Stores", "t_warehouse": "SW"}),
    )?;
    insert(
        &mut ctx,
        "Subcontracting Receipt Item",
        json!({"name": "scri1", "parent": "SCR-1", "parenttype": "Subcontracting Receipt", "parentfield": "items",
            "idx": 1, "docstatus": 1, "subcontracting_order": "SCO-1"}),
    )?;
    insert(
        &mut ctx,
        "Subcontracting Receipt Supplied Item",
        json!({"name": "scrs1", "parent": "SCR-1", "parenttype": "Subcontracting Receipt",
            "parentfield": "supplied_items", "idx": 1, "docstatus": 1, "rm_item_code": "RM",
            "main_item_code": "FG", "reference_name": "scri1", "consumed_qty": 9.0}),
    )?;
    let orders = vec!["SCO-1".to_string()];
    let materials = get_available_materials(&mut ctx, subcontract_data("Subcontracting Order"), &orders)?;
    assert_eq!(materials.len(), 1);
    assert_eq!(materials[0].qty, 3.0);
    assert_eq!(materials[0].order_rows, vec![("sup1".to_string(), 3.0)]);

    update_consumed_qty_in_order(&mut ctx, &orders)?;
    let supplied = ctx.store.find(
        "Subcontracting Order Supplied Item",
        &[("name", Value::from("sup1"))],
    )?;
    assert_eq!(num(&supplied[0]["consumed_qty"]), 9.0);

    let back = get_materials_from_supplier(&mut ctx, "Subcontracting Order", "SCO-1", &["sup1".into()])?;
    assert_eq!(back["purpose"], Value::from("Material Transfer"));
    assert_eq!(num(&back["is_return"]), 1.0);
    assert_eq!(num(&back["items"][0]["qty"]), 3.0);
    assert_eq!(back["items"][0]["s_warehouse"], Value::from("SW"));
    assert_eq!(back["items"][0]["t_warehouse"], Value::from("Stores"));
    Ok(())
}

#[test]
fn additional_costs_are_spread_by_qty() -> Result<()> {
    let reg = registry()?;
    let mut db = test_store(&reg)?;
    let ctx = Ctx::new(&mut *db, &reg, "Administrator");
    let mut doc = json!({"distribute_additional_costs_based_on": "Qty",
        "additional_costs": [{"idx": 1, "amount": 30.0}, {"idx": 2, "amount": 6.0, "item_row": "b"}],
        "items": [{"name": "a", "qty": 1.0}, {"name": "b", "qty": 2.0}]});
    calculate_additional_costs(&ctx, "Subcontracting Receipt", &mut doc)?;
    assert_eq!(num(&doc["total_additional_costs"]), 36.0);
    assert_eq!(num(&doc["items"][0]["additional_cost_per_qty"]), 10.0);
    assert_eq!(num(&doc["items"][1]["additional_cost_per_qty"]), 13.0);
    Ok(())
}
