//! Stock Closing Entry: saldo per akhir periode dibangun dari penutupan sebelumnya dan Stock Ledger Entry
//! sesudahnya.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use erp_stock::StockEntry;
use erp_stock_core::StockClosingEntry;
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, store, test_store};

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
        "enable_perpetual_inventory": 1, "stock_adjustment_account": "Selisih - C",
        "cost_center": "Utama - C", "docstatus": 0});
    ctx.store.insert("Company", row(company)?)?;
    ctx.store.insert(
        "Fiscal Year",
        row(
            json!({"name": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31",
            "disabled": 0, "docstatus": 0}),
        )?,
    )?;
    for (name, kind, report) in [
        ("Persediaan", "Stock", "Balance Sheet"),
        ("Persediaan Cabang", "Stock", "Balance Sheet"),
        ("Selisih", "Stock Adjustment", "Profit and Loss"),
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
    for (name, account) in [
        ("Gudang - C", "Persediaan - C"),
        ("Cabang - C", "Persediaan Cabang - C"),
    ] {
        ctx.store.insert(
            "Warehouse",
            row(json!({"name": name, "company": "_C", "is_group": 0, "account": account, "docstatus": 0}))?,
        )?;
    }
    ctx.store.insert(
        "Item",
        row(
            json!({"name": "A", "item_code": "A", "item_name": "Barang A", "is_stock_item": 1,
            "stock_uom": "Nos", "valuation_method": "FIFO", "docstatus": 0}),
        )?,
    )?;
    Ok(())
}

/// Di PostgreSQL setiap tes membuat skema besar; bergantian agar tabel lock server tidak habis. Dideklarasikan
/// sebelum store sehingga dilepas sesudah skema dihapus.
static SCHEMA: Mutex<()> = Mutex::new(());

macro_rules! setup {
    ($ctx:ident) => {
        let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
        let reg = registry()?;
        let mut store = test_store(&reg)?;
        let mut $ctx = Ctx::new(&mut *store, &reg, "Administrator");
        $ctx.clock = clock;
        fixtures(&mut $ctx)?;
        $ctx.flags.ignore_links = true; // UOM dan Stock Entry Type tidak dibuat
    };
}

fn submit(ctx: &mut Ctx<'_>, purpose: &str, date: &str, item: Value) -> Result<()> {
    let mut doc: StockEntry = serde_json::from_value(
        json!({"purpose": purpose, "stock_entry_type": purpose, "company": "_C",
        "naming_series": "MAT-STE-.YYYY.-", "set_posting_time": 1, "posting_date": date,
        "posting_time": "10:00:00", "items": [item]}),
    )?;
    document::insert(ctx, &mut doc)?;
    document::submit(ctx, &mut doc)
}

fn close(ctx: &mut Ctx<'_>, to: &str) -> Result<StockClosingEntry> {
    let mut doc: StockClosingEntry =
        serde_json::from_value(json!({"company": "_C", "naming_series": "CBAL-.#####", "to_date": to}))?;
    document::insert(ctx, &mut doc)?;
    document::submit(ctx, &mut doc)?;
    Ok(doc)
}

fn number(row: &Row, key: &str) -> Decimal {
    row.get(key)
        .map_or(Decimal::ZERO, frappe_core::num::flt)
        .normalize()
}

/// (qty, nilai) saldo item-gudang milik sebuah entry.
fn balances(ctx: &mut Ctx<'_>, entry: &str) -> Result<Vec<(Decimal, Decimal)>> {
    Ok(ctx
        .store
        .find(
            "Stock Closing Balance",
            &[("stock_closing_entry", Value::from(entry))],
        )?
        .iter()
        .map(|r| (number(r, "actual_qty"), number(r, "stock_value")))
        .collect())
}

fn status(ctx: &mut Ctx<'_>, name: &str) -> Result<String> {
    Ok(store::get(ctx.store, "Stock Closing Entry", name)?
        .and_then(|r| r.get("status").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default())
}

#[test]
fn closing_builds_on_previous_and_goes_outdated() -> Result<()> {
    setup!(ctx);
    let receipt = |qty: i64, rate: i64| json!({"item_code": "A", "qty": qty, "basic_rate": rate, "t_warehouse": "Gudang - C"});
    submit(&mut ctx, "Material Receipt", "2026-12-19", receipt(10, 100))?;
    submit(
        &mut ctx,
        "Material Issue",
        "2026-12-20",
        json!({"item_code": "A", "qty": 4, "s_warehouse": "Gudang - C"}),
    )?;

    let mut first = close(&mut ctx, "2026-12-20")?;
    assert_eq!(first.from_date, NaiveDate::from_ymd_opt(2026, 12, 19));
    assert_eq!(status(&mut ctx, &first.base.name)?, "Completed");
    assert_eq!(
        balances(&mut ctx, &first.base.name)?,
        [(Decimal::from(6), Decimal::from(600))]
    );

    submit(&mut ctx, "Material Receipt", "2026-12-21", receipt(5, 200))?;
    let mut second = close(&mut ctx, "2026-12-22")?;
    assert_eq!(second.from_date, NaiveDate::from_ymd_opt(2026, 12, 21));
    assert_eq!(
        balances(&mut ctx, &second.base.name)?,
        [(Decimal::from(11), Decimal::from(1600))]
    );
    let queue = ctx
        .store
        .find(
            "Stock Closing Balance",
            &[("stock_closing_entry", Value::from(second.base.name.as_str()))],
        )?
        .remove(0);
    let queue: Value = serde_json::from_str(queue["fifo_queue"].as_str().unwrap_or(""))?;
    assert_eq!(queue["fifo_queue"].as_array().map(Vec::len), Some(2));

    let error = close(&mut ctx, "2026-12-22").expect_err("periode ganda");
    assert!(error.to_string().starts_with("To Date must be after"), "{error}");
    let error = document::cancel(&mut ctx, &mut first).expect_err("ada penutupan sesudahnya");
    assert!(
        error.to_string().starts_with("Cannot cancel Stock Closing Entry"),
        "{error}"
    );

    // entri mundur membuat penutupan yang mencakup tanggalnya usang
    submit(&mut ctx, "Material Receipt", "2026-12-21", receipt(1, 200))?;
    assert_eq!(status(&mut ctx, &second.base.name)?, "Outdated");
    assert_eq!(status(&mut ctx, &first.base.name)?, "Completed");

    second = document::get(&mut ctx, &second.base.name)?;
    document::cancel(&mut ctx, &mut second)?;
    assert_eq!(status(&mut ctx, &second.base.name)?, "Cancelled");
    assert!(balances(&mut ctx, &second.base.name)?.is_empty());
    Ok(())
}
