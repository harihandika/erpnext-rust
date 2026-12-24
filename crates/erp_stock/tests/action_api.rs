//! Endpoint aksi: hitung ulang Bin, repost dan perbaikan dari laporan, Landed Cost Voucher, Product Bundle,
//! dan `make_stock_entry`.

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
    // milik modul Selling dan Accounts: hanya metadatanya yang dipakai di sini
    reg.load_json(&[
        include_str!("../../erp_selling/doctypes/product_bundle.json"),
        include_str!("../../erp_selling/doctypes/product_bundle_item.json"),
        include_str!("../../erp_accounts/doctypes/purchase_invoice.json"),
        include_str!("../../erp_accounts/doctypes/purchase_invoice_item.json"),
    ])?;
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
    for (code, stock, batch, serial) in [("A", 1, 0, 0), ("B", 1, 1, 0), ("S", 1, 0, 1), ("JASA", 0, 0, 0)] {
        insert(
            ctx,
            "Item",
            json!({"name": code, "item_code": code, "item_name": code, "stock_uom": "Nos",
                "item_group": "Semua", "is_stock_item": stock, "has_batch_no": batch, "has_serial_no": serial,
                "has_variants": 0, "disabled": 0, "valuation_method": "FIFO"}),
        )?;
    }
    insert(
        ctx,
        "Bin",
        json!({"name": "BIN-A", "item_code": "A", "warehouse": "Gudang - C", "actual_qty": 99,
            "stock_value": 1}),
    )?;
    insert(
        ctx,
        "Stock Ledger Entry",
        json!({"name": "S1", "item_code": "A", "warehouse": "Gudang - C", "company": "_C", "actual_qty": 7,
            "qty_after_transaction": 7, "valuation_rate": 100, "stock_value": 700,
            "stock_queue": "[[7.0, 100.0]]", "posting_date": "2026-12-01", "posting_time": "10:00:00",
            "posting_datetime": "2026-12-01 10:00:00", "creation": "2026-12-01 10:00:00",
            "voucher_type": "Delivery Note", "voucher_no": "DN-9", "is_cancelled": 0, "docstatus": 1}),
    )?;
    insert(
        ctx,
        "Batch",
        json!({"name": "LOT-1", "batch_id": "LOT-1", "item": "B", "batch_qty": 0}),
    )?;
    insert(
        ctx,
        "Serial No",
        json!({"name": "SN-1", "serial_no": "SN-1", "item_code": "S", "company": "_C", "status": "Inactive"}),
    )?;
    for (name, item, batch, serial, qty) in [("E1", "B", "LOT-1", "", 5), ("E2", "S", "", "SN-1", 1)] {
        insert(
            ctx,
            "Serial and Batch Entry",
            json!({"name": name, "parent": "SBB-1", "item_code": item, "warehouse": "Gudang - C",
                "batch_no": batch, "serial_no": serial, "qty": qty, "is_cancelled": 0,
                "posting_datetime": "2026-12-01 10:00:00", "creation": "2026-12-01 10:00:00",
                "docstatus": 1}),
        )?;
    }
    insert(
        ctx,
        "Delivery Note",
        json!({"name": "DN-9", "company": "_C", "status": "Cancelled", "docstatus": 2}),
    )?;
    insert(
        ctx,
        "Purchase Invoice",
        json!({"name": "PI-1", "company": "_C", "base_total": 500, "claimed_landed_cost_amount": 100,
            "update_stock": 0, "is_return": 0, "is_subcontracted": 0, "docstatus": 1}),
    )?;
    insert(
        ctx,
        "Purchase Invoice Item",
        json!({"name": "PII-1", "parent": "PI-1", "parenttype": "Purchase Invoice", "parentfield": "items",
            "idx": 1, "item_code": "JASA", "docstatus": 1}),
    )?;
    insert(
        ctx,
        "Product Bundle",
        json!({"name": "PB-1", "new_item_code": "PAKET", "disabled": 0, "docstatus": 1}),
    )?;
    insert(
        ctx,
        "Product Bundle Item",
        json!({"name": "PBI-1", "parent": "PB-1", "parenttype": "Product Bundle", "parentfield": "items",
            "idx": 1, "item_code": "A", "qty": 2, "uom": "Nos"}),
    )?;
    Ok(())
}

fn call(ctx: &mut Ctx<'_>, method: &str, args: Value) -> Result<Value> {
    let args: Row = serde_json::from_value(args)?;
    frappe_core::method::execute(ctx, &format!("erpnext.stock.{method}"), "POST", args)
}

fn stored(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Row> {
    Ok(store::get(ctx.store, doctype, name)?.expect("baris tersimpan"))
}

fn qty(row: &Row, key: &str) -> f64 {
    row.get(key)
        .map(frappe_core::num::flt)
        .and_then(|v| v.to_string().parse().ok())
        .unwrap_or(0.0)
}

#[test]
fn action_endpoints() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    fixtures(&mut ctx)?;

    call(
        &mut ctx,
        "doctype.bin.bin.recalculate_values",
        json!({"name": "BIN-A"}),
    )?;
    let bin = stored(&mut ctx, "Bin", "BIN-A")?;
    assert_eq!((qty(&bin, "actual_qty"), qty(&bin, "stock_value")), (7.0, 700.0));

    call(
        &mut ctx,
        "report.stock_qty_vs_batch_qty.stock_qty_vs_batch_qty.update_batch_qty",
        json!({"selected_batches": [{"batch": "LOT-1", "item_code": "B"}]}),
    )?;
    assert_eq!(qty(&stored(&mut ctx, "Batch", "LOT-1")?, "batch_qty"), 5.0);

    let synced = call(
        &mut ctx,
        "report.stock_qty_vs_serial_no_count.stock_qty_vs_serial_no_count.sync_serial_no_status",
        json!({"warehouse": "Gudang - C"}),
    )?;
    assert_eq!(synced, json!(1));
    let serial = stored(&mut ctx, "Serial No", "SN-1")?;
    assert_eq!(
        (serial["status"].as_str(), serial["warehouse"].as_str()),
        (Some("Active"), Some("Gudang - C"))
    );

    let cancelled = "report.stock_ledger_entries_of_cancelled_vouchers\
                     .stock_ledger_entries_of_cancelled_vouchers.fix_uncancelled_entries";
    let fixed = call(
        &mut ctx,
        cancelled,
        json!({"selected_rows": [{"voucher_type": "Delivery Note", "voucher_no": "DN-9"}]}),
    )?;
    assert_eq!(fixed, json!(["DN-9"]));
    assert_eq!(
        qty(&stored(&mut ctx, "Stock Ledger Entry", "S1")?, "is_cancelled"),
        1.0
    );

    let invariant =
        "report.stock_ledger_invariant_check.stock_ledger_invariant_check.create_reposting_entries";
    let rows = json!({"rows": [{"item_code": "A", "warehouse": "Gudang - C", "posting_date": "2026-12-01",
        "posting_time": "10:00:00"}]});
    let created = call(&mut ctx, invariant, rows.clone())?;
    assert_eq!(created.as_array().map(Vec::len), Some(1));
    // antrean yang sama tidak dibuat dua kali
    assert_eq!(call(&mut ctx, invariant, rows)?, json!([]));

    let voucher = "doctype.landed_cost_voucher.landed_cost_voucher";
    let amount = call(
        &mut ctx,
        &format!("{voucher}.get_vendor_invoice_amount"),
        json!({"vendor_invoice": "PI-1", "company": "_C"}),
    )?;
    assert_eq!(amount["amount"].as_f64(), Some(400.0));
    let invoices = call(
        &mut ctx,
        &format!("{voucher}.get_vendor_invoices"),
        json!({"filters": {"company": "_C"}}),
    )?;
    assert_eq!(invoices, json!([["PI-1", 400.0]]));
    let details = call(
        &mut ctx,
        &format!("{voucher}.get_receipt_document_details"),
        json!({"receipt_document_type": "Purchase Invoice", "receipt_document": "PI-1"}),
    )?;
    assert!(details.get("grand_total").is_some());

    let components = call(
        &mut ctx,
        "doctype.packed_item.packed_item.get_items_from_product_bundle",
        json!({"row": {"item_code": "PAKET", "quantity": 3, "company": "_C", "doctype": "Delivery Note"}}),
    )?;
    assert_eq!(
        (components[0]["item_code"].as_str(), components[0]["qty"].as_f64()),
        (Some("A"), Some(6.0))
    );

    let made = call(
        &mut ctx,
        "doctype.stock_entry.stock_entry_utils.make_stock_entry",
        json!({"item_code": "A", "qty": 2, "to_warehouse": "Gudang - C", "rate": 100, "do_not_save": 1}),
    )?;
    assert_eq!(
        (made["purpose"].as_str(), made["company"].as_str()),
        (Some("Material Receipt"), Some("_C"))
    );
    Ok(())
}
