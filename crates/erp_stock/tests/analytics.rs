//! Stock Analytics dan Warehouse wise Item Balance Age and Value dari Stock Ledger yang sama.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use erp_stock::StockEntry;
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, report, test_store};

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

fn run(ctx: &mut Ctx<'_>, name: &str, filters: Value) -> Result<report::ReportResult> {
    let filters: Row = serde_json::from_value(filters)?;
    report::run(ctx, name, &filters)
}

/// Nilai kolom sebagai Decimal; `None` untuk `null`.
fn cell(row: &Row, key: &str) -> Option<Decimal> {
    row.get(key)
        .filter(|v| !v.is_null())
        .map(|v| frappe_core::num::flt(v).normalize())
}

#[test]
fn analytics_and_warehouse_age_follow_the_ledger() -> Result<()> {
    setup!(ctx);
    submit(
        &mut ctx,
        "Material Receipt",
        "2026-11-10",
        json!({"item_code": "A", "qty": 10, "basic_rate": 100, "t_warehouse": "Gudang - C"}),
    )?;
    submit(
        &mut ctx,
        "Material Issue",
        "2026-12-05",
        json!({"item_code": "A", "qty": 4, "s_warehouse": "Gudang - C"}),
    )?;
    let dec = |v: i64| Some(Decimal::from(v));

    let filters = |by: &str, range: &str| {
        json!({"company": "_C", "from_date": "2026-11-15", "to_date": "2027-01-31", "range": range,
            "value_quantity": by})
    };
    let monthly = run(&mut ctx, "Stock Analytics", filters("Quantity", "Monthly"))?;
    let line = &monthly.result[0];
    assert_eq!(line["name"], Value::from("A"));
    // Januari 2027 belum dimulai saat laporan dibuat
    assert_eq!(
        ["nov_2026", "dec_2026", "jan_2027"].map(|k| cell(line, k)),
        [dec(10), dec(6), None]
    );
    let value = run(&mut ctx, "Stock Analytics", filters("Value", "Quarterly"))?;
    assert_eq!(cell(&value.result[0], "quarter_4_2026"), dec(600));
    assert_eq!(value.columns[5].label, "Quarter 4 2026");

    let aged = run(
        &mut ctx,
        "Warehouse wise Item Balance Age and Value",
        json!({"company": "_C", "from_date": "2026-12-01", "to_date": "2026-12-31"}),
    )?;
    assert_eq!(aged.result.len(), 1);
    let line = &aged.result[0];
    assert_eq!(
        ["value", "total_qty", "gudang___c", "cabang___c", "age"].map(|k| cell(line, k)),
        [dec(600), dec(6), dec(6), dec(0), dec(51)]
    );
    Ok(())
}
