//! Audit Stock Ledger membuat Repost Item Valuation; antreannya memperbaiki saldo yang salah.

use frappe_core::meta::chrono::{NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, single, store, test_store};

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

/// Entri dengan `qty_after_transaction` dan `stock_value` yang salah.
fn wrong(name: &str, qty: i64, incoming: i64, difference: i64, after: i64, date: &str) -> Value {
    json!({"name": name, "item_code": "A", "warehouse": "Gudang - C", "company": "_C",
        "voucher_type": "Stock Entry", "voucher_no": format!("V-{name}"),
        "voucher_detail_no": format!("D-{name}"), "actual_qty": qty, "incoming_rate": incoming,
        "outgoing_rate": 0, "valuation_rate": 100, "stock_value_difference": difference,
        "qty_after_transaction": after, "stock_value": after * 100, "stock_queue": "[]",
        "posting_date": date, "posting_time": "10:00:00",
        "posting_datetime": format!("{date} 10:00:00"), "creation": format!("{date} 10:00:00"),
        "is_cancelled": 0, "docstatus": 1})
}

#[test]
fn audit_queues_and_reposts_wrong_balances() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    insert(
        &mut ctx,
        "Company",
        json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR"}),
    )?;
    insert(
        &mut ctx,
        "Fiscal Year",
        json!({"name": "2026", "year": "2026", "year_start_date": "2026-01-01",
            "year_end_date": "2026-12-31", "disabled": 0}),
    )?;
    insert(
        &mut ctx,
        "Warehouse",
        json!({"name": "Gudang - C", "warehouse_name": "Gudang", "company": "_C", "is_group": 0,
            "lft": 1, "rgt": 2}),
    )?;
    insert(
        &mut ctx,
        "Item",
        json!({"name": "A", "item_code": "A", "item_name": "A", "stock_uom": "Nos", "is_stock_item": 1,
            "valuation_method": "Moving Average"}),
    )?;
    insert(
        &mut ctx,
        "Stock Ledger Entry",
        wrong("S1", 5, 100, 500, 9, "2026-12-01"),
    )?;
    insert(
        &mut ctx,
        "Stock Ledger Entry",
        wrong("S2", -2, 0, -200, 7, "2026-12-02"),
    )?;

    erp_stock::reposting::audit(&mut ctx)?;
    assert!(ctx.store.find("Repost Item Valuation", &[])?.is_empty());

    single::set_value(
        &mut ctx,
        "Stock Reposting Settings",
        &[("repost_incorrect_valuation_entries", json!(1))],
    )?;
    erp_stock::reposting::audit(&mut ctx)?;
    let queued = ctx.store.find("Repost Item Valuation", &[])?;
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0]["status"], "Queued");
    assert_eq!(queued[0]["posting_date"], "2026-12-01");
    // audit berikutnya tidak menambah antrean yang sama
    erp_stock::reposting::audit(&mut ctx)?;
    assert_eq!(ctx.store.find("Repost Item Valuation", &[])?.len(), 1);

    assert_eq!(erp_stock::reposting::process_queue(&mut ctx)?, 1);
    let done = ctx.store.find("Repost Item Valuation", &[])?;
    assert_eq!(done[0]["status"], "Completed", "{:?}", done[0].get("error_log"));
    let fixed = store::get(ctx.store, "Stock Ledger Entry", "S2")?.expect("entri");
    assert_eq!(
        frappe_core::num::flt(&fixed["qty_after_transaction"]),
        Decimal::from(3)
    );
    Ok(())
}
