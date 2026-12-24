//! `reserved_qty` dan `ordered_qty` Bin dari Sales Order dan Purchase Order terbuka.

use erp_stock::bin_qty;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_stock::register(&mut reg)?;
    reg.load_json(&[
        include_str!("../../erp_selling/doctypes/sales_order.json"),
        include_str!("../../erp_selling/doctypes/sales_order_item.json"),
        include_str!("../../erp_buying/doctypes/purchase_order.json"),
        include_str!("../../erp_buying/doctypes/purchase_order_item.json"),
    ])?;
    Ok(reg)
}

fn insert(ctx: &mut Ctx<'_>, doctype: &str, value: Value) -> Result<()> {
    let row: Row = serde_json::from_value(value)?;
    ctx.store.insert(doctype, row)
}

#[test]
fn open_orders_drive_reserved_and_ordered_qty() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    ctx.flags.ignore_mandatory = true;
    insert(
        &mut ctx,
        "Item",
        json!({"name": "A", "item_code": "A", "is_stock_item": 1, "stock_uom": "Nos", "docstatus": 0}),
    )?;
    // pesanan terbuka, pesanan ditahan, dan draf
    for (name, status, docstatus) in [
        ("SO-1", "To Deliver and Bill", 1),
        ("SO-2", "On Hold", 1),
        ("SO-3", "Draft", 0),
    ] {
        insert(
            &mut ctx,
            "Sales Order",
            json!({"name": name, "status": status, "docstatus": docstatus}),
        )?;
        insert(
            &mut ctx,
            "Sales Order Item",
            json!({"name": format!("{name}-1"), "parent": name, "parenttype": "Sales Order",
                "parentfield": "items", "item_code": "A", "warehouse": "Gudang - C", "qty": 10,
                "stock_qty": 120, "delivered_qty": 4, "docstatus": docstatus}),
        )?;
    }
    insert(
        &mut ctx,
        "Purchase Order",
        json!({"name": "PO-1", "status": "To Receive and Bill", "docstatus": 1}),
    )?;
    insert(
        &mut ctx,
        "Purchase Order Item",
        json!({"name": "PO-1-1", "parent": "PO-1", "parenttype": "Purchase Order", "parentfield": "items",
            "item_code": "A", "warehouse": "Gudang - C", "qty": 5, "received_qty": 1,
            "conversion_factor": 12, "docstatus": 1}),
    )?;
    bin_qty::update(&mut ctx, "A", "Gudang - C")?;
    let rows = ctx.store.find("Bin", &[("item_code", Value::from("A"))])?;
    let number = |key: &str| {
        rows[0]
            .get(key)
            .map_or(Decimal::ZERO, frappe_core::num::flt)
            .normalize()
    };
    // 120 * (10 - 4) / 10 dan (5 - 1) * 12
    assert_eq!(number("reserved_qty"), Decimal::from(72));
    assert_eq!(number("ordered_qty"), Decimal::from(48));
    assert_eq!(number("projected_qty"), Decimal::from(-24));
    Ok(())
}
