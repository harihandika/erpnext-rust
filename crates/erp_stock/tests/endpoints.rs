//! Endpoint whitelist modul Stock atas baris data yang ditanam langsung.

use frappe_core::meta::chrono::{NaiveDate, NaiveDateTime};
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
    Ok(reg)
}

fn clock() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 12, 23)
        .and_then(|d| d.and_hms_opt(8, 0, 0))
        .expect("jam")
}

fn insert(ctx: &mut Ctx<'_>, doctype: &str, mut value: Value) -> Result<()> {
    if value.get("docstatus").is_none() {
        value["docstatus"] = json!(0);
    }
    let row: Row = serde_json::from_value(value)?;
    ctx.store.insert(doctype, row)
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    insert(
        ctx,
        "Company",
        json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR"}),
    )?;
    for (name, parent, group, lft, rgt) in [("Semua - C", "", 1, 1, 4), ("Gudang - C", "Semua - C", 0, 2, 3)]
    {
        insert(
            ctx,
            "Warehouse",
            json!({"name": name, "warehouse_name": name, "company": "_C", "is_group": group,
                "parent_warehouse": parent, "lft": lft, "rgt": rgt}),
        )?;
    }
    insert(
        ctx,
        "Item",
        json!({"name": "A", "item_code": "A", "item_name": "A", "stock_uom": "Nos", "is_stock_item": 1,
            "valuation_method": "FIFO", "has_batch_no": 1}),
    )?;
    insert(
        ctx,
        "Item Barcode",
        json!({"name": "BC-1", "parent": "A", "parenttype": "Item", "parentfield": "barcodes", "idx": 1,
            "barcode": "899", "uom": "Nos"}),
    )?;
    insert(
        ctx,
        "Batch",
        json!({"name": "LOT-1", "batch_id": "LOT-1", "item": "A"}),
    )?;
    insert(
        ctx,
        "Bin",
        json!({"name": "BIN-A", "item_code": "A", "warehouse": "Gudang - C", "actual_qty": 7,
            "stock_value": 700}),
    )?;
    insert(
        ctx,
        "Stock Ledger Entry",
        json!({"name": "S1", "item_code": "A", "warehouse": "Gudang - C", "company": "_C", "actual_qty": 7,
            "qty_after_transaction": 7, "valuation_rate": 100, "stock_value": 700, "batch_no": "LOT-1",
            "stock_queue": "[[7.0, 100.0]]", "posting_date": "2026-12-01",
            "posting_datetime": "2026-12-01 10:00:00", "creation": "2026-12-01 10:00:00",
            "is_cancelled": 0, "docstatus": 1}),
    )?;
    Ok(())
}

fn call(ctx: &mut Ctx<'_>, method: &str, args: Value) -> Result<Value> {
    let args: Row = serde_json::from_value(args)?;
    frappe_core::method::execute(ctx, &format!("erpnext.stock.{method}"), "POST", args)
}

#[test]
fn stock_endpoints() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    fixtures(&mut ctx)?;

    let balance = call(
        &mut ctx,
        "utils.get_stock_balance",
        json!({"item_code": "A", "warehouse": "Gudang - C", "with_valuation_rate": 1}),
    )?;
    assert_eq!(balance, json!([7.0, 100.0]));
    let latest = call(
        &mut ctx,
        "utils.get_latest_stock_qty",
        json!({"item_code": "A", "warehouse": "Semua - C"}),
    )?;
    assert_eq!(latest.as_f64(), Some(7.0));
    let rate = call(
        &mut ctx,
        "utils.get_incoming_rate",
        json!({"args": {"item_code": "A", "warehouse": "Gudang - C", "company": "_C", "qty": -2}}),
    )?;
    assert_eq!(rate.as_f64(), Some(100.0));
    let scanned = call(&mut ctx, "utils.scan_barcode", json!({"search_value": "899"}))?;
    assert_eq!(scanned["item_code"], "A");

    let children = call(
        &mut ctx,
        "doctype.warehouse.warehouse.get_children",
        json!({"parent": "Semua - C", "company": "_C"}),
    )?;
    assert_eq!(children, json!([{"value": "Gudang - C", "expandable": 0}]));

    let batch = call(
        &mut ctx,
        "doctype.batch.batch.get_batch_qty",
        json!({"batch_no": "LOT-1", "warehouse": "Gudang - C"}),
    )?;
    assert_eq!(batch.as_f64(), Some(7.0));

    let items = call(&mut ctx, "dashboard.item_dashboard.get_data", json!({}))?;
    assert_eq!(items.as_array().map(Vec::len), Some(1));
    insert(
        &mut ctx,
        "Putaway Rule",
        json!({"name": "PUT-1", "item_code": "A", "warehouse": "Gudang - C", "company": "_C",
            "stock_capacity": 10, "disable": 0}),
    )?;
    let capacity = call(
        &mut ctx,
        "dashboard.warehouse_capacity_dashboard.get_data",
        json!({"parent_warehouse": "Semua - C", "sort_by": "percent_occupied"}),
    )?;
    assert_eq!(capacity[0]["actual_qty"].as_f64(), Some(7.0));
    assert_eq!(capacity[0]["percent_occupied"].as_f64(), Some(70.0));
    let bad = call(
        &mut ctx,
        "dashboard.warehouse_capacity_dashboard.get_data",
        json!({"sort_by": "name"}),
    );
    assert!(bad.is_err());
    let chart = call(
        &mut ctx,
        "dashboard_chart_source.warehouse_wise_stock_value.warehouse_wise_stock_value.get",
        json!({"filters": "{\"company\": \"_C\"}"}),
    )?;
    assert_eq!(chart["labels"], json!(["Gudang - C"]));
    Ok(())
}
