//! Stock Reservation Entry: cadangkan baris Sales Order, jaga stok tercadang di ledger, potong oleh Delivery
//! Note, dan kembalikan saat dibatalkan.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use erp_stock::stock_reservation::{self, available_qty_to_reserve};
use erp_stock::{DeliveryNote, PurchaseReceipt, StockReservationEntry};
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{
    CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, report, single, store, test_store,
};

/// Tes dijalankan bergantian: skema PostgreSQL yang dibuat paralel menghabiskan lock server.
static SCHEMA: Mutex<()> = Mutex::new(());

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    reg.load_json(erp_party::DOCTYPE_JSON)?;
    erp_stock_core::register(&mut reg)?;
    erp_stock::register(&mut reg)?;
    reg.load_json(&[
        include_str!("../../erp_accounts/doctypes/purchase_taxes_and_charges.json"),
        include_str!("../../erp_accounts/doctypes/purchase_receipt_item_supplied.json"),
        include_str!("../../erp_selling/doctypes/sales_order.json"),
        include_str!("../../erp_selling/doctypes/sales_order_item.json"),
    ])?;
    Ok(reg)
}

fn clock() -> NaiveDateTime {
    static TICK: AtomicU32 = AtomicU32::new(0);
    let base = NaiveDate::from_ymd_opt(2026, 12, 22)
        .and_then(|d| d.and_hms_opt(8, 0, 0))
        .expect("jam");
    base + Duration::milliseconds(i64::from(TICK.fetch_add(1, Ordering::Relaxed)))
}

fn insert(ctx: &mut Ctx<'_>, doctype: &str, value: Value) -> Result<()> {
    let mut row: Row = serde_json::from_value(value)?;
    row.entry("docstatus").or_insert(Value::from(0));
    ctx.store.insert(doctype, row)
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    insert(
        ctx,
        "Company",
        json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR",
            "enable_perpetual_inventory": 1, "default_expense_account": "HPP - C",
            "stock_received_but_not_billed": "Belum Ditagih - C", "stock_adjustment_account": "Selisih - C",
            "cost_center": "Utama - C"}),
    )?;
    insert(
        ctx,
        "Fiscal Year",
        json!({"name": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31", "disabled": 0}),
    )?;
    for (name, kind, report) in [
        ("Persediaan", "Stock", "Balance Sheet"),
        ("Belum Ditagih", "Stock Received But Not Billed", "Balance Sheet"),
        ("HPP", "Cost of Goods Sold", "Profit and Loss"),
        ("Selisih", "Stock Adjustment", "Profit and Loss"),
    ] {
        insert(
            ctx,
            "Account",
            json!({"name": format!("{name} - C"), "account_name": name, "company": "_C", "is_group": 0,
                "report_type": report, "account_type": kind, "account_currency": "IDR", "lft": 0, "rgt": 0}),
        )?;
    }
    insert(
        ctx,
        "Cost Center",
        json!({"name": "Utama - C", "company": "_C", "is_group": 0}),
    )?;
    insert(
        ctx,
        "Warehouse",
        json!({"name": "Gudang - C", "company": "_C", "is_group": 0, "account": "Persediaan - C"}),
    )?;
    for (code, batched) in [("A", 0), ("C", 1)] {
        insert(
            ctx,
            "Item",
            json!({"name": code, "item_code": code, "item_name": code, "is_stock_item": 1, "stock_uom": "Nos",
                "valuation_method": "Moving Average", "has_batch_no": batched}),
        )?;
    }
    insert(
        ctx,
        "Batch",
        json!({"name": "BT-1", "batch_id": "BT-1", "item": "C"}),
    )?;
    single::set_value(
        ctx,
        "Stock Settings",
        &[
            ("enable_stock_reservation", Value::from(1)),
            ("enable_serial_and_batch_no_for_item", Value::from(1)),
        ],
    )
}

macro_rules! setup {
    ($ctx:ident) => {
        let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
        let reg = registry()?;
        let mut store = test_store(&reg)?;
        let mut $ctx = Ctx::new(&mut *store, &reg, "Administrator");
        $ctx.clock = clock;
        $ctx.flags.ignore_links = true; // pihak, UOM, dan mata uang tidak dibuat
        fixtures(&mut $ctx)?;
    };
}

fn receive(ctx: &mut Ctx<'_>, item: Value) -> Result<()> {
    let mut pr: PurchaseReceipt = serde_json::from_value(
        json!({"company": "_C", "supplier": "PT Sumber", "naming_series": "MAT-PRE-.YYYY.-",
            "set_warehouse": "Gudang - C", "items": [item]}),
    )?;
    document::insert(ctx, &mut pr)?;
    document::submit(ctx, &mut pr)
}

fn order(ctx: &mut Ctx<'_>, name: &str, item: &str, qty: i64) -> Result<()> {
    insert(
        ctx,
        "Sales Order",
        json!({"name": name, "company": "_C", "customer": "Budi", "currency": "IDR",
            "status": "To Deliver and Bill", "docstatus": 1}),
    )?;
    insert(
        ctx,
        "Sales Order Item",
        json!({"name": format!("{name}-1"), "parent": name, "parenttype": "Sales Order", "parentfield": "items",
            "idx": 1, "item_code": item, "warehouse": "Gudang - C", "qty": qty, "stock_qty": qty,
            "conversion_factor": 1, "delivered_qty": 0, "reserve_stock": 1, "stock_uom": "Nos", "uom": "Nos",
            "docstatus": 1}),
    )
}

fn delivery(item: &str, qty: i64, order: Option<&str>) -> Result<DeliveryNote> {
    let mut line = json!({"item_code": item, "qty": qty, "rate": 1500});
    if let Some(order) = order {
        line["against_sales_order"] = json!(order);
        line["so_detail"] = json!(format!("{order}-1"));
    }
    Ok(serde_json::from_value(
        json!({"company": "_C", "customer": "Budi", "currency": "IDR", "naming_series": "MAT-DN-.YYYY.-",
            "set_warehouse": "Gudang - C", "selling_price_list": "Standard Selling", "items": [line]}),
    )?)
}

fn value(ctx: &mut Ctx<'_>, doctype: &str, name: &str, field: &str) -> Result<Value> {
    Ok(store::get(ctx.store, doctype, name)?
        .and_then(|r| r.get(field).cloned())
        .unwrap_or(Value::Null))
}

fn number(ctx: &mut Ctx<'_>, doctype: &str, name: &str, field: &str) -> Result<Decimal> {
    Ok(frappe_core::num::flt(&value(ctx, doctype, name, field)?).normalize())
}

fn reserved_stock(ctx: &mut Ctx<'_>, item: &str) -> Result<Decimal> {
    let rows = ctx.store.find("Bin", &[("item_code", Value::from(item))])?;
    Ok(rows[0]
        .get("reserved_stock")
        .map_or(Decimal::ZERO, frappe_core::num::flt)
        .normalize())
}

/// (status, delivered_qty, reserved_stock Bin, stock_reserved_qty baris order)
fn state(
    ctx: &mut Ctx<'_>,
    entry: &str,
    item: &str,
    order: &str,
) -> Result<(String, Decimal, Decimal, Decimal)> {
    let status = value(ctx, "Stock Reservation Entry", entry, "status")?;
    Ok((
        status.as_str().unwrap_or("").to_string(),
        number(ctx, "Stock Reservation Entry", entry, "delivered_qty")?,
        reserved_stock(ctx, item)?,
        number(
            ctx,
            "Sales Order Item",
            &format!("{order}-1"),
            "stock_reserved_qty",
        )?,
    ))
}

fn dec(v: i64) -> Decimal {
    Decimal::from(v)
}

#[test]
fn qty_reservation_guards_stock_and_follows_delivery() -> Result<()> {
    setup!(ctx);
    receive(&mut ctx, json!({"item_code": "A", "qty": 10, "rate": 1000}))?;
    order(&mut ctx, "SO-1", "A", 6)?;
    order(&mut ctx, "SO-2", "A", 8)?;

    let created = stock_reservation::reserve_for_sales_order(&mut ctx, "SO-1", &[])?;
    assert_eq!(created.len(), 1);
    let entry = created[0].clone();
    assert_eq!(
        state(&mut ctx, &entry, "A", "SO-1")?,
        ("Reserved".to_string(), dec(0), dec(6), dec(6))
    );
    assert_eq!(
        available_qty_to_reserve(&mut ctx, "A", "Gudang - C", None, "")?,
        4.0
    );
    // sudah tercadang penuh
    assert!(stock_reservation::reserve_for_sales_order(&mut ctx, "SO-1", &[])?.is_empty());

    let mut over: StockReservationEntry = serde_json::from_value(json!({
        "item_code": "A", "warehouse": "Gudang - C", "voucher_type": "Sales Order", "voucher_no": "SO-2",
        "voucher_detail_no": "SO-2-1", "available_qty": 4, "voucher_qty": 8, "reserved_qty": 5,
        "stock_uom": "Nos", "company": "_C", "reservation_based_on": "Qty"}))?;
    document::insert(&mut ctx, &mut over)?;
    let error = document::submit(&mut ctx, &mut over).expect_err("melebihi yang boleh dicadangkan");
    assert!(
        error
            .to_string()
            .starts_with("Cannot reserve more than Allowed Qty"),
        "{error}"
    );

    // pengiriman tanpa order tidak boleh mengambil stok tercadang
    let mut free = delivery("A", 5, None)?;
    document::insert(&mut ctx, &mut free)?;
    let error = document::submit(&mut ctx, &mut free).expect_err("stok tercadang");
    assert!(
        error.to_string().starts_with("1 units of Item A needed"),
        "{error}"
    );

    let mut dn = delivery("A", 2, Some("SO-1"))?;
    document::insert(&mut ctx, &mut dn)?;
    document::submit(&mut ctx, &mut dn)?;
    assert_eq!(
        state(&mut ctx, &entry, "A", "SO-1")?,
        ("Partially Delivered".to_string(), dec(2), dec(4), dec(4))
    );

    document::cancel(&mut ctx, &mut dn)?;
    assert_eq!(
        state(&mut ctx, &entry, "A", "SO-1")?,
        ("Reserved".to_string(), dec(0), dec(6), dec(6))
    );

    let filters: Row =
        serde_json::from_value(json!({"company": "_C", "from_date": "2026-01-01", "to_date": "2026-12-31"}))?;
    let found = report::run(&mut ctx, "Reserved Stock", &filters)?;
    assert_eq!(found.result.len(), 1);
    assert_eq!(frappe_core::num::flt(&found.result[0]["available_qty"]), dec(4));
    assert_eq!(
        found.result[0]["stock_reservation_entry"],
        Value::from(entry.as_str())
    );

    stock_reservation::cancel_reservations(&mut ctx, "Sales Order", "SO-1", None)?;
    assert_eq!(
        state(&mut ctx, &entry, "A", "SO-1")?,
        ("Cancelled".to_string(), dec(0), dec(0), dec(0))
    );
    Ok(())
}

#[test]
fn batch_reservation_is_picked_and_delivered() -> Result<()> {
    setup!(ctx);
    receive(
        &mut ctx,
        json!({"item_code": "C", "qty": 5, "rate": 100, "batch_no": "BT-1"}),
    )?;
    order(&mut ctx, "SO-3", "C", 3)?;
    let created = stock_reservation::reserve_for_sales_order(&mut ctx, "SO-3", &[])?;
    let entry = created[0].clone();
    let lines = |ctx: &mut Ctx<'_>| -> Result<Vec<(String, Decimal, Decimal)>> {
        Ok(ctx
            .store
            .find(
                "Serial and Batch Entry",
                &[("parent", Value::from(entry.as_str()))],
            )?
            .iter()
            .map(|r| {
                let number = |key: &str| {
                    r.get(key)
                        .map_or(Decimal::ZERO, frappe_core::num::flt)
                        .normalize()
                };
                (
                    r.get("batch_no")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    number("qty"),
                    number("delivered_qty"),
                )
            })
            .collect())
    };
    assert_eq!(lines(&mut ctx)?, [("BT-1".to_string(), dec(3), dec(0))]);
    assert_eq!(
        available_qty_to_reserve(&mut ctx, "C", "Gudang - C", Some("BT-1"), "")?,
        2.0
    );

    let mut dn = delivery("C", 2, Some("SO-3"))?;
    document::insert(&mut ctx, &mut dn)?;
    document::submit(&mut ctx, &mut dn)?;
    assert_eq!(lines(&mut ctx)?, [("BT-1".to_string(), dec(3), dec(2))]);
    assert_eq!(
        state(&mut ctx, &entry, "C", "SO-3")?,
        ("Partially Delivered".to_string(), dec(2), dec(1), dec(1))
    );

    // baris memuat bundle yang dibuat saat submit; cancel memakai dokumen tersimpan
    let mut dn: DeliveryNote = document::get(&mut ctx, &dn.base.name)?;
    document::cancel(&mut ctx, &mut dn)?;
    assert_eq!(lines(&mut ctx)?, [("BT-1".to_string(), dec(3), dec(0))]);
    assert_eq!(
        state(&mut ctx, &entry, "C", "SO-3")?,
        ("Reserved".to_string(), dec(0), dec(3), dec(3))
    );
    Ok(())
}
