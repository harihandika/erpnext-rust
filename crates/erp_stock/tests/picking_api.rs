//! Endpoint pemetaan Pick List, sampel retensi, batch kedaluwarsa, dan pemetaan barang jadi.

use frappe_core::meta::chrono::{NaiveDate, NaiveDateTime};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, store, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_party::register(&mut reg)?;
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

fn call(ctx: &mut Ctx<'_>, method: &str, args: Value) -> Result<Value> {
    let args: Row = serde_json::from_value(args)?;
    frappe_core::method::execute(ctx, &format!("erpnext.stock.doctype.{method}"), "POST", args)
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    insert(
        ctx,
        "Company",
        json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR",
            "sample_retention_warehouse": "Sampel - C"}),
    )?;
    for name in ["Gudang - C", "Sampel - C"] {
        insert(
            ctx,
            "Warehouse",
            json!({"name": name, "warehouse_name": name, "company": "_C", "is_group": 0, "lft": 1, "rgt": 2}),
        )?;
    }
    insert(
        ctx,
        "Item",
        json!({"name": "B", "item_code": "B", "item_name": "B", "stock_uom": "Nos", "is_stock_item": 1,
            "has_batch_no": 1, "sample_quantity": 3, "has_variants": 0, "disabled": 0}),
    )?;
    insert(
        ctx,
        "Batch",
        json!({"name": "LAMA", "batch_id": "LAMA", "item": "B", "disabled": 0, "expiry_date": "2026-01-01",
            "stock_uom": "Nos"}),
    )?;
    insert(
        ctx,
        "Serial and Batch Entry",
        json!({"name": "E0", "parent": "SBB-0", "item_code": "B", "warehouse": "Gudang - C",
            "batch_no": "LAMA", "qty": 8, "is_cancelled": 0, "posting_datetime": "2026-12-01 10:00:00",
            "docstatus": 1}),
    )?;
    insert(
        ctx,
        "Pick List",
        json!({"name": "PL-1", "company": "_C", "purpose": "Material Transfer", "docstatus": 1,
            "status": "Open"}),
    )?;
    insert(
        ctx,
        "Pick List Item",
        json!({"name": "PLI-1", "parent": "PL-1", "parenttype": "Pick List", "parentfield": "locations",
            "idx": 1, "item_code": "B", "item_name": "B", "warehouse": "Gudang - C", "qty": 5,
            "stock_qty": 5, "picked_qty": 5, "transferred_qty": 2, "conversion_factor": 1, "uom": "Nos",
            "stock_uom": "Nos", "batch_no": "LAMA", "docstatus": 1}),
    )?;
    insert(
        ctx,
        "Stock Entry",
        json!({"name": "STE-1", "company": "_C", "purpose": "Repack", "docstatus": 0}),
    )?;
    for (name, idx, finished, source, target, bundle) in [
        ("SED-1", 1, 0, "Gudang - C", "", "SBB-RM"),
        ("SED-2", 2, 1, "", "Gudang - C", "SBB-FG"),
    ] {
        insert(
            ctx,
            "Stock Entry Detail",
            json!({"name": name, "parent": "STE-1", "parenttype": "Stock Entry", "parentfield": "items",
                "idx": idx, "item_code": "B", "item_name": "B", "is_finished_item": finished,
                "s_warehouse": source, "t_warehouse": target, "serial_and_batch_bundle": bundle}),
        )?;
    }
    for (name, parent, batch) in [("E1", "SBB-RM", "LAMA"), ("E2", "SBB-FG", "JADI")] {
        insert(
            ctx,
            "Serial and Batch Entry",
            json!({"name": name, "parent": parent, "batch_no": batch, "qty": 1, "idx": 1, "docstatus": 0,
                "is_cancelled": 0}),
        )?;
    }
    Ok(())
}

#[test]
fn picking_endpoints() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    fixtures(&mut ctx)?;

    let entry = call(
        &mut ctx,
        "pick_list.mapper.create_stock_entry",
        json!({"pick_list": {"name": "PL-1"}}),
    )?;
    assert_eq!(entry["purpose"], "Material Transfer");
    assert_eq!(entry["items"][0]["qty"].as_f64(), Some(3.0));
    assert_eq!(entry["items"][0]["s_warehouse"], "Gudang - C");
    let notes = call(
        &mut ctx,
        "pick_list.mapper.create_delivery_note",
        json!({"source_name": "PL-1"}),
    )?;
    assert_eq!(notes[0]["items"][0]["pick_list_item"], "PLI-1");
    assert_eq!(notes[0]["items"][0]["qty"].as_f64(), Some(5.0));
    let one = call(
        &mut ctx,
        "pick_list.mapper.create_dn_for_pick_lists",
        json!({"source_name": "PL-1"}),
    )?;
    assert_eq!(one["items"].as_array().map(Vec::len), Some(1));

    let manufacturing = "stock_entry.services.manufacturing";
    let allowed = call(
        &mut ctx,
        &format!("{manufacturing}.validate_sample_quantity"),
        json!({"item_code": "B", "sample_quantity": 5, "qty": 10, "company": "_C"}),
    )?;
    assert_eq!(allowed, json!(3));
    let sample = call(
        &mut ctx,
        &format!("{manufacturing}.move_sample_to_retention_warehouse"),
        json!({"company": "_C", "items": [{"item_code": "B", "sample_quantity": 1, "t_warehouse": "Gudang - C",
            "serial_and_batch_bundle": "SBB-0", "stock_uom": "Nos"}]}),
    )?;
    assert_eq!(sample["items"][0]["t_warehouse"], "Sampel - C");
    assert_eq!(sample["items"][0]["batch_no"], "LAMA");

    let serial_batch = "stock_entry.services.serial_batch";
    let expired = call(
        &mut ctx,
        &format!("{serial_batch}.get_expired_batch_items"),
        json!({}),
    )?;
    assert_eq!(
        (expired[0]["batch_no"].as_str(), expired[0]["qty"].as_f64()),
        (Some("LAMA"), Some(8.0))
    );
    call(
        &mut ctx,
        &format!("{serial_batch}.set_fg_mapping"),
        json!({"stock_entry": "STE-1", "mapping": {"E1": "JADI"}}),
    )?;
    let linked = store::get(ctx.store, "Serial and Batch Entry", "E1")?.expect("entri");
    assert_eq!(linked["fg_batch_no"], "JADI");
    let mapping = call(
        &mut ctx,
        &format!("{serial_batch}.get_fg_mapping"),
        json!({"stock_entry": "STE-1"}),
    )?;
    assert_eq!(mapping["fg_values"][0]["value"], "JADI");
    assert_eq!(mapping["raw_materials"][0]["fg_batch_no"], "JADI");
    Ok(())
}
