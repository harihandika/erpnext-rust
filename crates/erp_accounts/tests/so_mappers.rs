//! Mapper Sales Order (SEL-06-010, SEL-06-016) lewat fungsi whitelist: Sales Order -> Delivery Note dan Sales
//! Invoice, sisa qty sesudah pengiriman/penagihan sebagian, dan masukan yang belum didukung.

use std::sync::atomic::{AtomicU32, Ordering};

use erp_accounts::SalesInvoice;
use erp_selling::SalesOrder;
use erp_stock::{DeliveryNote, PurchaseReceipt};
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{
    CORE_DOCTYPE_JSON, Controller, Ctx, Registry, Result, Row, builtin, document, method, test_store,
};

const MAKE_DN: &str = "erpnext.selling.doctype.sales_order.mapper.make_delivery_note";
const MAKE_SI: &str = "erpnext.selling.doctype.sales_order.mapper.make_sales_invoice";

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_stock::register(&mut reg)?;
    erp_accounts::register(&mut reg)?;
    erp_selling::register(&mut reg)?;
    erp_buying::register(&mut reg)?;
    reg.load_json(erp_party::DOCTYPE_JSON)?;
    Ok(reg)
}

fn clock() -> NaiveDateTime {
    static TICK: AtomicU32 = AtomicU32::new(0);
    let base = NaiveDate::from_ymd_opt(2026, 12, 22)
        .and_then(|d| d.and_hms_opt(8, 0, 0))
        .expect("jam");
    base + Duration::milliseconds(i64::from(TICK.fetch_add(1, Ordering::Relaxed)))
}

fn row(v: Value) -> Result<Row> {
    Ok(serde_json::from_value(v)?)
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    let company = json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR",
        "enable_perpetual_inventory": 1, "default_receivable_account": "Piutang - C",
        "default_income_account": "Penjualan - C", "default_payable_account": "Hutang - C",
        "default_expense_account": "HPP - C", "stock_received_but_not_billed": "Belum Ditagih - C",
        "stock_adjustment_account": "Selisih - C", "cost_center": "Utama - C", "docstatus": 0});
    ctx.store.insert("Company", row(company)?)?;
    ctx.store.insert(
        "Fiscal Year",
        row(
            json!({"name": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31",
            "disabled": 0, "docstatus": 0}),
        )?,
    )?;
    for (name, kind, report) in [
        ("Kas", "Cash", "Balance Sheet"),
        ("Piutang", "Receivable", "Balance Sheet"),
        ("Hutang", "Payable", "Balance Sheet"),
        ("Persediaan", "Stock", "Balance Sheet"),
        ("Belum Ditagih", "Stock Received But Not Billed", "Balance Sheet"),
        ("Selisih", "Stock Adjustment", "Profit and Loss"),
        ("HPP", "Cost of Goods Sold", "Profit and Loss"),
        ("Penjualan", "Income Account", "Profit and Loss"),
    ] {
        ctx.store.insert(
            "Account",
            row(
                json!({"name": format!("{name} - C"), "account_name": name, "company": "_C", "is_group": 0,
                "report_type": report, "account_type": kind, "account_currency": "IDR", "docstatus": 0,
                "lft": 0, "rgt": 0}),
            )?,
        )?;
    }
    ctx.store.insert(
        "Cost Center",
        row(json!({"name": "Utama - C", "company": "_C", "is_group": 0, "docstatus": 0}))?,
    )?;
    ctx.store.insert(
        "Warehouse",
        row(
            json!({"name": "Gudang - C", "company": "_C", "is_group": 0, "account": "Persediaan - C",
            "docstatus": 0}),
        )?,
    )?;
    ctx.store.insert(
        "Item",
        row(
            json!({"name": "A", "item_code": "A", "item_name": "Barang A", "item_group": "Produk",
            "is_stock_item": 1,
            "stock_uom": "Nos", "valuation_method": "Moving Average", "docstatus": 0}),
        )?,
    )?;
    for (name, side) in [("Standard Selling", "selling"), ("Standard Buying", "buying")] {
        ctx.store.insert(
            "Price List",
            row(
                json!({"name": name, "price_list_name": name, "enabled": 1, side: 1, "currency": "IDR",
                "docstatus": 0}),
            )?,
        )?;
    }
    ctx.store.insert(
        "Customer",
        row(json!({"name": "Budi", "customer_name": "Budi", "docstatus": 0}))?,
    )?;
    ctx.store.insert(
        "Supplier",
        row(json!({"name": "PT Sumber", "supplier_name": "PT Sumber", "docstatus": 0}))?,
    )?;
    Ok(())
}

fn submit<T: Controller>(ctx: &mut Ctx<'_>, value: Value) -> Result<T> {
    let mut doc: T = serde_json::from_value(value)?;
    document::insert(ctx, &mut doc)?;
    document::submit(ctx, &mut doc)?;
    Ok(doc)
}

fn number(v: &Value) -> Decimal {
    frappe_core::num::flt(v).normalize()
}

/// Panggil fungsi whitelist seperti `/api/method`.
fn call(ctx: &mut Ctx<'_>, path: &str, args: Value) -> Result<Value> {
    method::execute(ctx, path, "POST", row(args)?)
}

/// Draf hasil mapper sebagai struct; nilai null dibuang seperti saat dibaca dari database.
fn draft<T: Controller>(value: Value) -> Result<T> {
    document::from_row(row(value)?)
}

fn items(v: &Value) -> &[Value] {
    v["items"].as_array().map_or(&[], Vec::as_slice)
}

fn message(result: Result<Value>) -> String {
    result.err().map(|e| e.to_string()).unwrap_or_default()
}

/// Siapkan registri, fixture, dan stok 20 unit A di gudang supaya Delivery Note bisa disubmit.
fn setup(ctx: &mut Ctx<'_>) -> Result<()> {
    ctx.clock = clock;
    fixtures(ctx)?;
    ctx.flags.ignore_links = true; // pihak, UOM, mata uang tidak dibuat
    submit::<PurchaseReceipt>(
        ctx,
        json!({"company": "_C", "supplier": "PT Sumber", "naming_series": "MAT-PRE-.YYYY.-",
            "set_warehouse": "Gudang - C", "items": [{"item_code": "A", "qty": 20, "rate": 1000}]}),
    )?;
    Ok(())
}

fn order_value(qty: i64) -> Value {
    json!({"company": "_C", "customer": "Budi", "naming_series": "SAL-ORD-.YYYY.-", "po_no": "PO-77",
        "delivery_date": "2026-12-31", "selling_price_list": "Standard Selling",
        "items": [{"item_code": "A", "qty": qty, "rate": 1500, "warehouse": "Gudang - C"}]})
}

/// `(status, per_delivered, per_billed)` Sales Order.
fn progress(ctx: &mut Ctx<'_>, name: &str) -> Result<(String, Decimal, Decimal)> {
    let rows = ctx.store.find("Sales Order", &[("name", Value::from(name))])?;
    let status = rows[0]
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let percent = |key: &str| {
        rows[0]
            .get(key)
            .map_or(Decimal::ZERO, frappe_core::num::flt)
            .normalize()
    };
    Ok((status, percent("per_delivered"), percent("per_billed")))
}

fn state(status: &str, delivered: i64, billed: i64) -> (String, Decimal, Decimal) {
    (
        status.to_string(),
        Decimal::from(delivered),
        Decimal::from(billed),
    )
}

#[test]
fn sales_order_to_delivery_note() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    let so: SalesOrder = submit(&mut ctx, order_value(10))?;
    let line = so.items[0].base.name.clone();

    let mapped = call(&mut ctx, MAKE_DN, json!({"source_name": so.base.name}))?;
    assert_eq!(mapped["doctype"], json!("Delivery Note"));
    assert_eq!(
        (mapped["customer"].as_str(), mapped["company"].as_str()),
        (Some("Budi"), Some("_C"))
    );
    assert_eq!(mapped["po_no"].as_str(), Some("PO-77"), "set_po_nos");
    let rows = items(&mapped);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (number(&rows[0]["qty"]), number(&rows[0]["rate"])),
        (Decimal::from(10), Decimal::from(1500))
    );
    assert_eq!(
        rows[0]["against_sales_order"].as_str(),
        Some(so.base.name.as_str())
    );
    assert_eq!(rows[0]["so_detail"].as_str(), Some(line.as_str()));
    assert_eq!(number(&mapped["grand_total"]), Decimal::from(15_000));

    // kirim sebagian: 4 dari 10
    let mut first: DeliveryNote = draft(mapped)?;
    first.items[0].qty = Decimal::from(4);
    document::insert(&mut ctx, &mut first)?;
    document::submit(&mut ctx, &mut first)?;
    assert_eq!(
        progress(&mut ctx, &so.base.name)?,
        state("To Deliver and Bill", 40, 0)
    );

    // mapper berikutnya hanya membawa sisa 6
    let rest = call(&mut ctx, MAKE_DN, json!({"source_name": so.base.name}))?;
    assert_eq!(items(&rest).len(), 1);
    assert_eq!(number(&items(&rest)[0]["qty"]), Decimal::from(6));
    assert_eq!(number(&rest["grand_total"]), Decimal::from(9000));
    let mut second: DeliveryNote = draft(rest)?;
    assert_eq!(
        second.items[0].against_sales_order.as_deref(),
        Some(so.base.name.as_str())
    );
    assert_eq!(second.items[0].so_detail.as_deref(), Some(line.as_str()));
    document::insert(&mut ctx, &mut second)?;
    document::submit(&mut ctx, &mut second)?;
    assert_eq!(progress(&mut ctx, &so.base.name)?, state("To Bill", 100, 0));
    let saved: DeliveryNote = document::get(&mut ctx, &second.base.name)?;
    assert_eq!(saved.items[0].qty, Decimal::from(6));

    // sudah terkirim penuh: draf tanpa baris, seperti Python
    let done = call(&mut ctx, MAKE_DN, json!({"source_name": so.base.name}))?;
    assert!(items(&done).is_empty(), "{done}");

    // `skip_item_mapping` (teks JSON seperti dari form): kepala saja
    let header = call(
        &mut ctx,
        MAKE_DN,
        json!({"source_name": so.base.name, "kwargs": "{\"skip_item_mapping\": 1}"}),
    )?;
    assert!(items(&header).is_empty());
    assert_eq!(header["customer"].as_str(), Some("Budi"));
    Ok(())
}

#[test]
fn sales_order_to_sales_invoice() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    let so: SalesOrder = submit(&mut ctx, order_value(5))?;
    let line = so.items[0].base.name.clone();

    let mapped = call(&mut ctx, MAKE_SI, json!({"source_name": so.base.name}))?;
    assert_eq!(mapped["doctype"], json!("Sales Invoice"));
    assert_eq!(mapped["debit_to"].as_str(), Some("Piutang - C"));
    assert_eq!(mapped["po_no"].as_str(), Some("PO-77"));
    let rows = items(&mapped);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (number(&rows[0]["qty"]), number(&rows[0]["rate"])),
        (Decimal::from(5), Decimal::from(1500))
    );
    assert_eq!(rows[0]["sales_order"].as_str(), Some(so.base.name.as_str()));
    assert_eq!(rows[0]["so_detail"].as_str(), Some(line.as_str()));
    assert_eq!(number(&mapped["grand_total"]), Decimal::from(7500));

    // tagih sebagian: 2 dari 5
    let mut first: SalesInvoice = draft(mapped)?;
    first.items[0].qty = Decimal::from(2);
    document::insert(&mut ctx, &mut first)?;
    document::submit(&mut ctx, &mut first)?;
    assert_eq!(first.grand_total.normalize(), Decimal::from(3000));
    assert_eq!(
        progress(&mut ctx, &so.base.name)?,
        state("To Deliver and Bill", 0, 40)
    );

    // sisa tagihan 3
    let rest = call(&mut ctx, MAKE_SI, json!({"source_name": so.base.name}))?;
    assert_eq!(items(&rest).len(), 1);
    assert_eq!(number(&items(&rest)[0]["qty"]), Decimal::from(3));
    let mut second: SalesInvoice = draft(rest)?;
    assert_eq!(
        second.items[0].sales_order.as_deref(),
        Some(so.base.name.as_str())
    );
    assert_eq!(second.items[0].so_detail.as_deref(), Some(line.as_str()));
    document::insert(&mut ctx, &mut second)?;
    document::submit(&mut ctx, &mut second)?;
    assert_eq!(second.grand_total.normalize(), Decimal::from(4500));
    assert_eq!(progress(&mut ctx, &so.base.name)?, state("To Deliver", 0, 100));

    // tertagih penuh: draf tanpa baris
    let done = call(&mut ctx, MAKE_SI, json!({"source_name": so.base.name}))?;
    assert!(items(&done).is_empty(), "{done}");
    Ok(())
}

#[test]
fn mapper_options_and_rejections() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    let so: SalesOrder = submit(&mut ctx, order_value(3))?;
    let line = so.items[0].base.name.clone();

    // `filtered_children`
    let other = call(
        &mut ctx,
        MAKE_SI,
        json!({"source_name": so.base.name, "args": {"filtered_children": ["baris-lain"]}}),
    )?;
    assert!(items(&other).is_empty());
    let picked = call(
        &mut ctx,
        MAKE_SI,
        json!({"source_name": so.base.name, "args": json!({"filtered_children": [line]}).to_string()}),
    )?;
    assert_eq!(items(&picked).len(), 1);

    // `target_doc` (Get Items From ke dokumen yang sedang diisi) belum didukung
    let target = json!({"doctype": "Delivery Note", "customer": "Budi",
        "items": [{"item_code": "A", "qty": 1, "so_detail": line}]});
    for path in [MAKE_DN, MAKE_SI] {
        let args = json!({"source_name": so.base.name, "target_doc": target.to_string()});
        let error = message(call(&mut ctx, path, args));
        assert!(error.contains("not supported yet"), "{path}: {error}");
    }

    // reservasi stok terbuka dengan `for_reserved_stock` belum didukung; tanpa itu dipetakan biasa
    ctx.store.insert(
        "Stock Reservation Entry",
        row(
            json!({"name": "SRE-1", "docstatus": 1, "voucher_type": "Sales Order",
            "voucher_no": so.base.name, "voucher_detail_no": line, "item_code": "A",
            "warehouse": "Gudang - C", "company": "_C", "reserved_qty": 2, "delivered_qty": 0}),
        )?,
    )?;
    let reserved = json!({"source_name": so.base.name, "kwargs": {"for_reserved_stock": 1}});
    let error = message(call(&mut ctx, MAKE_DN, reserved));
    assert!(error.contains("not supported yet"), "{error}");
    let plain = call(&mut ctx, MAKE_DN, json!({"source_name": so.base.name}))?;
    assert_eq!(number(&items(&plain)[0]["qty"]), Decimal::from(3));

    // Sales Order draft tidak bisa dipetakan
    let mut open: SalesOrder = serde_json::from_value(order_value(1))?;
    document::insert(&mut ctx, &mut open)?;
    for path in [MAKE_DN, MAKE_SI] {
        let error = message(call(&mut ctx, path, json!({"source_name": open.base.name})));
        assert!(
            error.contains("Cannot map because following condition fails: docstatus=1"),
            "{path}: {error}"
        );
    }
    Ok(())
}
