//! Endpoint dokumen transaksi: Material Request per supplier, tutup/buka Delivery Note, isian Stock
//! Reconciliation, detail baris Stock Entry, dan pencarian Quality Inspection.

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

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    insert(
        ctx,
        "Company",
        json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR",
            "stock_adjustment_account": "Selisih - C"}),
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
        json!({"name": "A", "item_code": "A", "item_name": "Barang A", "stock_uom": "Nos",
            "is_stock_item": 1, "item_group": "Semua", "has_variants": 0, "disabled": 0, "valuation_method": "FIFO"}),
    )?;
    insert(
        ctx,
        "Item Group",
        json!({"name": "Semua", "item_group_name": "Semua", "is_group": 1, "lft": 1, "rgt": 2}),
    )?;
    insert(
        ctx,
        "Item Default",
        json!({"name": "ID-1", "parent": "A", "parenttype": "Item", "parentfield": "item_defaults", "idx": 1,
            "company": "_C", "default_supplier": "PT Sumber", "default_warehouse": "Gudang - C"}),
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
            "qty_after_transaction": 7, "valuation_rate": 100, "stock_value": 700,
            "stock_queue": "[[7.0, 100.0]]", "posting_date": "2026-12-01",
            "posting_datetime": "2026-12-01 10:00:00", "creation": "2026-12-01 10:00:00",
            "is_cancelled": 0, "docstatus": 1}),
    )?;
    insert(
        ctx,
        "Material Request",
        json!({"name": "MR-1", "material_request_type": "Purchase", "company": "_C", "status": "Pending",
            "transaction_date": "2026-12-01", "per_ordered": 40, "docstatus": 1}),
    )?;
    insert(
        ctx,
        "Material Request Item",
        json!({"name": "MRI-1", "parent": "MR-1", "parenttype": "Material Request", "parentfield": "items",
            "idx": 1, "item_code": "A", "item_name": "Barang A", "qty": 10, "stock_qty": 10,
            "conversion_factor": 1, "uom": "Nos", "ordered_qty": 4, "docstatus": 1}),
    )?;
    insert(
        ctx,
        "Delivery Note",
        json!({"name": "DN-1", "company": "_C", "status": "To Bill", "per_billed": 0, "docstatus": 1}),
    )?;
    insert(
        ctx,
        "Delivery Note Item",
        json!({"name": "DNI-1", "parent": "DN-1", "parenttype": "Delivery Note", "parentfield": "items",
            "idx": 1, "item_code": "A", "item_name": "Barang A", "docstatus": 1}),
    )?;
    Ok(())
}

fn call(ctx: &mut Ctx<'_>, method: &str, args: Value) -> Result<Value> {
    let args: Row = serde_json::from_value(args)?;
    frappe_core::method::execute(ctx, &format!("erpnext.stock.{method}"), "POST", args)
}

#[test]
fn transaction_endpoints() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    fixtures(&mut ctx)?;

    let mapper = "doctype.material_request.mapper";
    let pending = call(
        &mut ctx,
        &format!("{mapper}.get_item_default_suppliers"),
        json!({"source_name": "MR-1"}),
    )?;
    assert_eq!(pending[0]["pending_qty"].as_f64(), Some(6.0));
    assert_eq!(pending[0]["supplier"], "PT Sumber");
    let too_many = call(
        &mut ctx,
        &format!("{mapper}.make_purchase_orders_by_supplier"),
        json!({"source_name": "MR-1", "item_suppliers": [{"material_request_item": "MRI-1", "item_code": "A",
            "supplier": "PT Sumber", "qty": 9}]}),
    );
    assert!(too_many.is_err_and(|e| e.to_string().contains("cannot exceed 6")));
    let items = call(
        &mut ctx,
        &format!("{mapper}.get_items_based_on_default_supplier"),
        json!({"supplier": "PT Sumber"}),
    )?;
    assert_eq!(items, json!(["A"]));
    let requests = call(
        &mut ctx,
        "doctype.material_request.material_request.get_material_requests_based_on_supplier",
        json!({"filters": {"supplier": "PT Sumber", "company": "_C"}}),
    )?;
    assert_eq!(requests, json!([["MR-1", "2026-12-01", "_C"]]));

    let close = "doctype.delivery_note.delivery_note.update_delivery_note_status";
    for (wanted, stored) in [("Closed", "Closed"), ("Submitted", "To Bill")] {
        call(&mut ctx, close, json!({"docname": "DN-1", "status": wanted}))?;
        let note = store::get(ctx.store, "Delivery Note", "DN-1")?.expect("DN-1");
        assert_eq!(note["status"], stored);
    }

    let reco = "doctype.stock_reconciliation.stock_reconciliation";
    let rows = call(
        &mut ctx,
        &format!("{reco}.get_items"),
        json!({"warehouse": "Semua - C", "company": "_C", "posting_date": "2026-12-20",
            "posting_time": "00:00:00"}),
    )?;
    assert_eq!(rows.as_array().map(Vec::len), Some(1));
    assert_eq!(
        (rows[0]["qty"].as_f64(), rows[0]["valuation_rate"].as_f64()),
        (Some(7.0), Some(100.0))
    );
    let balance = call(
        &mut ctx,
        &format!("{reco}.get_stock_balance_for"),
        json!({"item_code": "A", "warehouse": "Gudang - C"}),
    )?;
    assert_eq!(balance["qty"].as_f64(), Some(7.0));
    let account = call(
        &mut ctx,
        &format!("{reco}.get_difference_account"),
        json!({"purpose": "Stock Reconciliation", "company": "_C"}),
    )?;
    assert_eq!(account, "Selisih - C");

    let uom = call(
        &mut ctx,
        "doctype.stock_entry.stock_entry.get_uom_details",
        json!({"item_code": "A", "uom": "Nos", "qty": 3}),
    )?;
    assert_eq!(uom["transfer_qty"].as_f64(), Some(3.0));
    let details = call(
        &mut ctx,
        "doctype.stock_entry.stock_entry.get_warehouse_details",
        json!({"args": {"item_code": "A", "warehouse": "Gudang - C", "company": "_C", "qty": -1}}),
    )?;
    assert_eq!(details["actual_qty"].as_f64(), Some(7.0));

    let inspected = call(
        &mut ctx,
        "doctype.quality_inspection.quality_inspection.item_query",
        json!({"filters": {"reference_doctype": "Delivery Note", "reference_name": "DN-1",
            "inspection_type": "In Process"}}),
    )?;
    assert_eq!(inspected, json!([["A", "Barang A"]]));
    let companies = call(
        &mut ctx,
        "doctype.company_restriction.company_restriction.company_query",
        json!({"txt": "_"}),
    )?;
    assert_eq!(companies, json!([["_C"]]));

    let item = call(
        &mut ctx,
        "doctype.item.item.get_item_details",
        json!({"item_code": "A", "company": "_C"}),
    )?;
    assert_eq!(
        (item["name"].as_str(), item["default_supplier"].as_str()),
        (Some("A"), Some("PT Sumber"))
    );
    let picked = call(
        &mut ctx,
        "doctype.pick_list.pick_list.get_item_details",
        json!({"item_code": "A", "warehouse": "Gudang - C", "company": "_C"}),
    )?;
    assert_eq!(picked["company_total_stock"].as_f64(), Some(7.0));
    let availability = call(
        &mut ctx,
        "doctype.pick_list.pick_list.get_stock_availability",
        json!({"items": [{"item_code": "A", "warehouse": "Gudang - C"}]}),
    )?;
    assert_eq!(availability[0]["free_qty"].as_f64(), Some(7.0));
    let lists = call(
        &mut ctx,
        "doctype.pick_list.pick_list.get_pick_list_query",
        json!({"filters": {"company": "_C", "customer": "Budi"}}),
    )?;
    assert_eq!(lists, json!([]));
    let opening = call(
        &mut ctx,
        "doctype.item.item.make_opening_stock_entry",
        json!({"item_code": "A", "company": "_C", "qty": 1, "valuation_rate": 100}),
    );
    assert!(opening.is_err_and(|e| e.to_string().contains("already exist")));

    let api = "get_item_details";
    let factor = call(
        &mut ctx,
        &format!("{api}.get_conversion_factor"),
        json!({"item_code": "A", "uom": "Nos"}),
    )?;
    assert_eq!(factor["conversion_factor"].as_f64(), Some(1.0));
    let bins = call(
        &mut ctx,
        &format!("{api}.get_bin_details"),
        json!({"item_code": "A", "warehouse": "Gudang - C", "company": "_C"}),
    )?;
    assert_eq!(bins["actual_qty"].as_f64(), Some(7.0));
    let details = call(
        &mut ctx,
        &format!("{api}.get_item_details"),
        json!({"ctx": {"item_code": "A", "company": "_C", "doctype": "Delivery Note", "qty": 2, "currency": "IDR",
            "conversion_rate": 1}}),
    )?;
    assert_eq!(
        (details["item_name"].as_str(), details["stock_qty"].as_f64()),
        (Some("Barang A"), Some(2.0))
    );
    assert_eq!(
        call(&mut ctx, &format!("{api}.get_serial_no"), json!({}))?,
        json!([])
    );
    Ok(())
}
