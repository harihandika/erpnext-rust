//! Laporan stok ringkas (harga, kebutuhan ulang, pergerakan) atas baris data yang ditanam langsung.

use frappe_core::meta::chrono::{NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, report, test_store};
use std::sync::{Mutex, PoisonError};

/// Tes dijalankan bergantian: skema PostgreSQL yang dibuat paralel menghabiskan lock server.
static SCHEMA: Mutex<()> = Mutex::new(());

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

fn row(v: Value) -> Result<Row> {
    Ok(serde_json::from_value(v)?)
}

fn insert(ctx: &mut Ctx<'_>, doctype: &str, mut value: Value) -> Result<()> {
    if value.get("docstatus").is_none() {
        value["docstatus"] = json!(0);
    }
    ctx.store.insert(doctype, row(value)?)
}

fn run(ctx: &mut Ctx<'_>, name: &str, filters: Value) -> Result<Vec<Row>> {
    Ok(report::run(ctx, name, &row(filters)?)?.result)
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn number(row: &Row, key: &str) -> Decimal {
    frappe_core::num::flt(row.get(key).unwrap_or(&Value::Null))
}

fn ledger(name: &str, kind: &str, qty: i64, value: i64, date: &str, batch: &str) -> Value {
    json!({"name": name, "item_code": "A", "warehouse": "Gudang - C", "company": "_C",
        "voucher_type": kind, "voucher_no": format!("V-{name}"), "voucher_detail_no": format!("D-{name}"),
        "actual_qty": qty, "stock_value_difference": value, "posting_date": date,
        "posting_datetime": format!("{date} 10:00:00"), "creation": format!("{date} 10:00:00"),
        "is_cancelled": 0, "batch_no": batch, "docstatus": 1})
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
        json!({"name": "Gudang - C", "company": "_C", "is_group": 0, "lft": 1, "rgt": 2}),
    )?;
    for (name, stock) in [("A", 1), ("J", 0)] {
        insert(
            ctx,
            "Item",
            json!({"name": name, "item_code": name, "item_name": name, "stock_uom": "Nos",
                "is_stock_item": stock, "lead_time_days": 5, "safety_stock": 2}),
        )?;
    }
    insert(
        ctx,
        "Bin",
        json!({"name": "BIN-A", "item_code": "A", "warehouse": "Gudang - C", "actual_qty": 4,
            "projected_qty": -3, "valuation_rate": 100}),
    )?;
    insert(
        ctx,
        "Currency",
        json!({"name": "IDR", "currency_name": "IDR", "symbol": "Rp"}),
    )?;
    for (name, buying) in [("Beli", 1), ("Jual", 0)] {
        insert(
            ctx,
            "Price List",
            json!({"name": name, "price_list_name": name, "currency": "IDR", "enabled": 1}),
        )?;
        insert(
            ctx,
            "Item Price",
            json!({"name": format!("IP-{name}"), "item_code": "A", "price_list": name,
                "price_list_rate": 150, "currency": "IDR", "buying": buying, "selling": 1 - buying}),
        )?;
    }
    insert(
        ctx,
        "Batch",
        json!({"name": "LOT-1", "batch_id": "LOT-1", "item": "A", "expiry_date": "2027-01-01"}),
    )?;
    insert(
        ctx,
        "Stock Ledger Entry",
        ledger("S1", "Stock Entry", 10, 1000, "2026-12-01", ""),
    )?;
    insert(
        ctx,
        "Stock Ledger Entry",
        ledger("S2", "Stock Entry", -4, -400, "2026-12-02", ""),
    )?;
    insert(
        ctx,
        "Stock Ledger Entry",
        ledger("S3", "Delivery Note", -2, -200, "2026-12-03", ""),
    )?;
    insert(
        ctx,
        "Stock Ledger Entry",
        ledger("S4", "Stock Entry", 3, 300, "2026-12-04", "LOT-1"),
    )?;
    insert(
        ctx,
        "Stock Ledger Entry",
        ledger("S5", "Delivery Note", -5, -500, "2026-12-05", "LOT-1"),
    )?;
    for (name, kind, ordered) in [("MR-1", "Purchase", 0), ("MR-2", "Material Transfer", 1)] {
        insert(
            ctx,
            "Material Request",
            json!({"name": name, "material_request_type": kind, "status": "Pending", "company": "_C",
                "transaction_date": "2026-12-10", "docstatus": 1}),
        )?;
        insert(
            ctx,
            "Material Request Item",
            json!({"name": format!("{name}-1"), "parent": name, "parenttype": "Material Request",
                "parentfield": "items", "idx": 1, "item_code": "A", "qty": 6, "stock_qty": 6,
                "stock_uom": "Nos", "ordered_qty": ordered, "docstatus": 1}),
        )?;
    }
    insert(
        ctx,
        "Landed Cost Voucher",
        json!({"name": "LCV-1", "company": "_C", "posting_date": "2026-12-11", "docstatus": 1}),
    )?;
    insert(
        ctx,
        "Landed Cost Purchase Receipt",
        json!({"name": "LCPR-1", "parent": "LCV-1", "parenttype": "Landed Cost Voucher",
            "parentfield": "purchase_receipts", "idx": 1, "receipt_document_type": "Purchase Receipt",
            "receipt_document": "PR-1", "docstatus": 1}),
    )?;
    insert(
        ctx,
        "Landed Cost Item",
        json!({"name": "LCI-1", "parent": "LCV-1", "parenttype": "Landed Cost Voucher",
            "parentfield": "items", "idx": 1, "receipt_document_type": "Purchase Receipt",
            "receipt_document": "PR-1", "applicable_charges": 25, "docstatus": 1}),
    )?;
    Ok(())
}

#[test]
fn structure_order_and_accounting_reports() -> Result<()> {
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    fixtures(&mut ctx)?;
    insert(
        &mut ctx,
        "Item",
        json!({"name": "T", "item_code": "T", "item_name": "T", "stock_uom": "Nos", "has_variants": 1,
            "item_group": "Barang"}),
    )?;
    insert(
        &mut ctx,
        "Item",
        json!({"name": "T-M", "item_code": "T-M", "item_name": "T-M", "stock_uom": "Nos",
            "variant_of": "T", "item_group": "Barang"}),
    )?;

    let used = run(&mut ctx, "Item Where Used", json!({"item": "T"}))?;
    assert_eq!(used.len(), 1);
    assert_eq!(text(&used[0], "reference_type"), "Item Variant");

    let variants = run(&mut ctx, "Item Variant Details", json!({"item": ["T"]}))?;
    assert_eq!(variants.len(), 2);
    assert_eq!(text(&variants[1], "variant_name"), "T-M");

    let range = json!({"from_date": "2026-12-01", "to_date": "2026-12-23"});
    assert!(run(&mut ctx, "Delayed Item Report", range.clone())?.is_empty());
    assert!(run(&mut ctx, "Delayed Order Report", range.clone())?.is_empty());
    assert!(run(&mut ctx, "BOM Search", json!({"item1": "A"}))?.is_empty());
    assert!(run(&mut ctx, "Product Bundle Balance", json!({}))?.is_empty());
    let cogs = json!({"company": "_C", "from_date": "2026-12-01", "to_date": "2026-12-23"});
    assert!(run(&mut ctx, "COGS By Item Group", cogs)?.is_empty());
    let queue = run(
        &mut ctx,
        "FIFO Queue vs Qty After Transaction Comparison",
        json!({"item_code": "A"}),
    )?;
    // baris tertanam tanpa saldo dan antrean: keduanya nol, tidak ada yang dilaporkan
    assert!(queue.is_empty());
    Ok(())
}

#[test]
fn price_replenishment_and_movement_reports() -> Result<()> {
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    fixtures(&mut ctx)?;

    let prices = run(&mut ctx, "Item Price Stock", json!({"item_code": "A"}))?;
    assert_eq!(prices.len(), 2);
    let buying = prices.iter().find(|r| text(r, "buying_price_list") == "Beli");
    assert_eq!(
        buying.map(|r| number(r, "stock_available")),
        Some(Decimal::from(4))
    );

    let all = run(&mut ctx, "Item Prices", json!({}))?;
    assert_eq!(all.len(), 2);
    assert_eq!(text(&all[0], "purchase_price_list"), "Rp 150.0 - Beli");
    assert_eq!(text(&all[0], "sales_price_list"), "Rp 150.0 - Jual");
    assert_eq!(number(&all[0], "valuation_rate"), Decimal::from(100));

    let balance = run(&mut ctx, "Item Balance (Simple)", json!({}))?;
    assert_eq!(balance.len(), 2);

    let needed = run(&mut ctx, "Items To Be Requested", json!({}))?;
    assert_eq!(needed.len(), 1);

    let range = json!({"from_date": "2026-12-01", "to_date": "2026-12-10"});
    let level = run(&mut ctx, "Itemwise Recommended Reorder Level", range.clone())?;
    assert_eq!(level.len(), 1);
    // konsumsi 4, kirim 7 selama 10 hari: 1,1 per hari x 5 hari + 2
    assert_eq!(number(&level[0], "consumed"), Decimal::from(4));
    assert_eq!(number(&level[0], "delivered"), Decimal::from(7));
    assert_eq!(number(&level[0], "reorder_level"), Decimal::new(75, 1));

    let quotes = run(
        &mut ctx,
        "Material Requests for which Supplier Quotations are not created",
        json!({}),
    )?;
    assert_eq!(quotes.len(), 1);
    assert_eq!(text(&quotes[0], "material_request"), "MR-1");

    // baris kedua adalah baris total
    let transfer = run(&mut ctx, "Requested Items To Be Transferred", json!({}))?;
    assert_eq!(transfer.len(), 2);
    assert_eq!(number(&transfer[0], "qty_to_transfer"), Decimal::from(5));

    let used = run(&mut ctx, "Item Wise Consumption", range.clone())?;
    assert_eq!(number(&used[0], "consumed_qty"), Decimal::from(4));
    assert_eq!(number(&used[0], "delivered_qty"), Decimal::from(7));
    assert_eq!(number(&used[0], "total_amount"), Decimal::from(1100));

    let landed = run(&mut ctx, "Landed Cost Report", json!({"company": "_C"}))?;
    assert_eq!(landed.len(), 1);
    assert_eq!(number(&landed[0], "landed_cost"), Decimal::from(25));

    let negative = run(&mut ctx, "Negative Batch Report", json!({"company": "_C"}))?;
    assert_eq!(negative.len(), 1);
    assert_eq!(number(&negative[0], "previous_qty"), Decimal::from(3));
    assert_eq!(number(&negative[0], "qty_after_transaction"), Decimal::from(-2));

    let available = run(
        &mut ctx,
        "Available Batch Report",
        json!({"to_date": "2026-12-23"}),
    )?;
    assert_eq!(number(&available[0], "balance_qty"), Decimal::from(-2));

    let ageing = run(
        &mut ctx,
        "Stock Ageing",
        json!({"company": "_C", "to_date": "2026-12-23", "show_warehouse_wise_stock": 1}),
    )?;
    assert!(ageing.iter().all(|r| text(r, "item_code") == "A"));
    Ok(())
}
