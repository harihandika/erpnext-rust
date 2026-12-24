//! Endpoint Serial and Batch Bundle: buat dan ubah bundle draf, baca, pindai, CSV, dan pilih otomatis.

use frappe_core::meta::chrono::{NaiveDate, NaiveDateTime};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, single, test_store};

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
    let path = format!("erpnext.stock.doctype.serial_and_batch_bundle.{method}");
    frappe_core::method::execute(ctx, &path, "POST", args)
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    single::set_value(
        ctx,
        "Stock Settings",
        &[("enable_serial_and_batch_no_for_item", Value::from(1))],
    )?;
    insert(
        ctx,
        "Company",
        json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR"}),
    )?;
    insert(
        ctx,
        "Warehouse",
        json!({"name": "Gudang - C", "warehouse_name": "Gudang", "company": "_C", "is_group": 0,
            "lft": 1, "rgt": 2}),
    )?;
    insert(
        ctx,
        "Item Group",
        json!({"name": "Semua", "item_group_name": "Semua", "is_group": 1, "lft": 1, "rgt": 2}),
    )?;
    for (code, batch, serial) in [("B", 1, 0), ("S", 0, 1)] {
        insert(
            ctx,
            "Item",
            json!({"name": code, "item_code": code, "item_name": code, "stock_uom": "Nos",
                "item_group": "Semua", "is_stock_item": 1, "has_batch_no": batch, "has_serial_no": serial,
                "has_variants": 0, "disabled": 0}),
        )?;
    }
    insert(
        ctx,
        "Batch",
        json!({"name": "LOT-1", "batch_id": "LOT-1", "item": "B", "disabled": 0}),
    )?;
    insert(
        ctx,
        "Serial and Batch Entry",
        json!({"name": "E0", "parent": "SBB-0", "item_code": "B", "warehouse": "Gudang - C",
            "batch_no": "LOT-1", "qty": 9, "is_cancelled": 0, "posting_datetime": "2026-12-01 10:00:00",
            "docstatus": 1}),
    )?;
    Ok(())
}

#[test]
fn bundle_endpoints() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    fixtures(&mut ctx)?;

    let picked = call(
        &mut ctx,
        "api.get_auto_data",
        json!({"item_code": "B", "warehouse": "Gudang - C", "has_batch_no": 1, "qty": 3}),
    )?;
    assert_eq!(
        (picked[0]["batch_no"].as_str(), picked[0]["qty"].as_f64()),
        (Some("LOT-1"), Some(3.0))
    );

    let parent = json!({"doctype": "Purchase Receipt", "company": "_C", "posting_date": "2026-12-20",
        "posting_time": "09:00:00"});
    let mut row = json!({"doctype": "Purchase Receipt Item", "parenttype": "Purchase Receipt",
        "item_code": "B", "warehouse": "Gudang - C"});
    let made = call(
        &mut ctx,
        "api.add_serial_batch_ledgers",
        json!({"doc": parent, "child_row": row, "entries": [{"batch_no": "LOT-1", "qty": 4}]}),
    )?;
    assert_eq!(made["type_of_transaction"], "Inward");
    let bundle = made["name"].as_str().expect("nama bundle").to_string();
    row["serial_and_batch_bundle"] = json!(bundle);
    let total = call(
        &mut ctx,
        "inline_editor.upsert_bundle_entries",
        json!({"doc": parent, "child_row": row, "batch_numbers": [{"batch_number": "lot-1", "qty": 2}]}),
    )?;
    assert_eq!(
        (total["total_count"].as_u64(), total["total_qty"].as_f64()),
        (Some(1), Some(6.0))
    );
    let page = call(
        &mut ctx,
        "inline_editor.get_bundle_entries",
        json!({"bundle": bundle, "search": "lot"}),
    )?;
    assert_eq!(page["entries"].as_array().map(Vec::len), Some(1));
    let rows = call(&mut ctx, "api.get_serial_batch_ledgers", json!({"name": bundle}))?;
    assert_eq!(rows[0]["qty"].as_f64(), Some(6.0));
    let csv = call(
        &mut ctx,
        "inline_editor.download_bundle_entries_csv",
        json!({"bundle": bundle}),
    )?;
    assert_eq!(csv, "Batch No,Quantity\r\nLOT-1,6\r\n");

    let serial_row = json!({"doctype": "Stock Entry Detail", "parenttype": "Stock Entry", "item_code": "S",
        "t_warehouse": "Gudang - C"});
    let total = call(
        &mut ctx,
        "inline_editor.upsert_bundle_entries",
        json!({"doc": {"doctype": "Stock Entry", "company": "_C"}, "child_row": serial_row,
            "serial_numbers": [{"serial_number": "SN-9"}]}),
    )?;
    assert_eq!(total["total_count"].as_u64(), Some(1));
    let serial_bundle = total["bundle"].as_str().expect("nama bundle").to_string();
    let found = call(
        &mut ctx,
        "api.get_serial_batch_scan",
        json!({"item_code": "S", "number": "sn-9", "doctype": "Serial No"}),
    )?;
    let serial = found["name"].as_str().expect("serial").to_string();
    let numbers = call(
        &mut ctx,
        "api.get_serial_batch_numbers",
        json!({"item_code": "S", "doctype": "Serial No", "names": [serial]}),
    )?;
    assert_eq!(numbers[&serial], "SN-9");
    let twice = call(
        &mut ctx,
        "api.is_duplicate_serial_no",
        json!({"bundle_id": serial_bundle, "serial_no": serial}),
    )?;
    assert_eq!(twice, json!(true));
    assert_eq!(
        call(&mut ctx, "api.item_query", json!({}))?,
        json!([["B", "B"], ["S", "S"]])
    );
    let template = call(
        &mut ctx,
        "csv_import.download_blank_csv_template",
        json!({"content": ["Serial No", "Batch No"]}),
    )?;
    assert_eq!(template, "Serial No,Batch No\r\n\r\n\r\n");
    Ok(())
}
