//! Stock Reconciliation: stok awal, penyesuaian kuantitas dan rate, GL, dan cancel.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use erp_stock::StockReconciliation;
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, test_store};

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
        ("Modal Awal", "", "Balance Sheet"),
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
            json!({"name": "A", "item_code": "A", "is_stock_item": 1, "stock_uom": "Nos",
            "valuation_method": "FIFO", "docstatus": 0}),
        )?,
    )?;
    Ok(())
}

fn reco(purpose: &str, account: Option<&str>, qty: i64, rate: i64) -> Result<StockReconciliation> {
    Ok(serde_json::from_value(
        json!({"purpose": purpose, "company": "_C", "expense_account": account,
        "naming_series": "MAT-RECO-.YYYY.-",
        "items": [{"item_code": "A", "warehouse": "Gudang - C", "qty": qty, "valuation_rate": rate}]}),
    )?)
}

fn number(row: &Row, key: &str) -> Decimal {
    row.get(key)
        .map_or(Decimal::ZERO, frappe_core::num::flt)
        .normalize()
}

fn balance(ctx: &mut Ctx<'_>, account: &str) -> Result<Decimal> {
    Ok(ctx
        .store
        .find("GL Entry", &[("account", Value::from(account))])?
        .iter()
        .map(|r| number(r, "debit") - number(r, "credit"))
        .sum::<Decimal>()
        .normalize())
}

fn bin(ctx: &mut Ctx<'_>) -> Result<(Decimal, Decimal)> {
    let rows = ctx
        .store
        .find("Bin", &[("warehouse", Value::from("Gudang - C"))])?;
    Ok((number(&rows[0], "actual_qty"), number(&rows[0], "stock_value")))
}

fn dec(v: i64) -> Decimal {
    Decimal::from(v)
}

#[test]
fn opening_adjustment_and_cancel() -> Result<()> {
    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    fixtures(&mut ctx)?;
    ctx.flags.ignore_links = true;

    let mut wrong = reco("Opening Stock", None, 10, 100)?;
    let error = document::insert(&mut ctx, &mut wrong).expect_err("akun laba rugi");
    assert!(
        error
            .to_string()
            .starts_with("Difference Account must be an Asset/Liability")
    );

    let mut opening = reco("Opening Stock", Some("Modal Awal - C"), 10, 100)?;
    document::insert(&mut ctx, &mut opening)?;
    assert_eq!(opening.difference_amount, dec(1000));
    document::submit(&mut ctx, &mut opening)?;
    assert_eq!(bin(&mut ctx)?, (dec(10), dec(1000)));
    assert_eq!(balance(&mut ctx, "Persediaan - C")?, dec(1000));
    assert_eq!(balance(&mut ctx, "Modal Awal - C")?, dec(-1000));

    let mut same = reco("Stock Reconciliation", None, 10, 100)?;
    let error = document::insert(&mut ctx, &mut same).expect_err("tanpa perubahan");
    assert_eq!(
        error.to_string(),
        "None of the items have any change in quantity or value."
    );

    // rate kosong: pakai rate yang ada
    let mut adjust = reco("Stock Reconciliation", None, 4, 0)?;
    document::insert(&mut ctx, &mut adjust)?;
    assert_eq!(adjust.items[0].valuation_rate, dec(100));
    assert_eq!(adjust.items[0].current_qty, dec(10));
    assert_eq!(adjust.difference_amount, dec(-600));
    document::submit(&mut ctx, &mut adjust)?;
    assert_eq!(bin(&mut ctx)?, (dec(4), dec(400)));
    assert_eq!(balance(&mut ctx, "Persediaan - C")?, dec(400));
    assert_eq!(balance(&mut ctx, "Selisih - C")?, dec(600));

    document::cancel(&mut ctx, &mut adjust)?;
    assert_eq!(bin(&mut ctx)?, (dec(10), dec(1000)));
    assert_eq!(balance(&mut ctx, "Persediaan - C")?, dec(1000));
    assert_eq!(balance(&mut ctx, "Selisih - C")?, dec(0));
    Ok(())
}

#[test]
fn stock_ledger_report() -> Result<()> {
    use frappe_core::report;

    let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    fixtures(&mut ctx)?;
    ctx.flags.ignore_links = true;
    let mut opening = reco("Opening Stock", Some("Modal Awal - C"), 10, 100)?;
    document::insert(&mut ctx, &mut opening)?;
    document::submit(&mut ctx, &mut opening)?;
    let mut adjust = reco("Stock Reconciliation", None, 4, 0)?;
    document::insert(&mut ctx, &mut adjust)?;
    document::submit(&mut ctx, &mut adjust)?;

    let filters = row(json!({"company": "_C", "from_date": "2026-01-01", "to_date": "2026-12-31"}))?;
    let out = report::run(&mut ctx, "Stock Ledger", &filters)?;
    assert!(!out.add_total_row);
    assert_eq!(out.result.len(), 2, "{:?}", out.result);
    let (first, second) = (&out.result[0], &out.result[1]);
    assert_eq!(first["voucher_no"], Value::from(opening.base.name.as_str()));
    assert_eq!(
        (number(first, "in_qty"), number(first, "out_qty")),
        (dec(10), dec(0))
    );
    assert_eq!(number(first, "qty_after_transaction"), dec(10));
    assert_eq!(
        (number(second, "in_qty"), number(second, "out_qty")),
        (dec(0), dec(-6))
    );
    assert_eq!(number(second, "stock_value"), dec(400));

    // saldo awal: Opening Stock pada tanggal awal masuk baris 'Opening'
    let filters = row(
        json!({"from_date": "2026-12-22", "to_date": "2026-12-22", "item_code": ["A"],
        "warehouse": "Gudang - C", "include_uom": "Box"}),
    )?;
    let out = report::run(&mut ctx, "Stock Ledger", &filters)?;
    assert_eq!(out.result.len(), 2, "{:?}", out.result);
    let opening_row = &out.result[0];
    assert_eq!(opening_row["item_code"], "'Opening'");
    assert_eq!(
        (
            number(opening_row, "qty_after_transaction"),
            number(opening_row, "stock_value")
        ),
        (dec(10), dec(1000))
    );
    assert_eq!(number(opening_row, "valuation_rate"), dec(100));
    assert_eq!(
        out.result[1]["voucher_no"],
        Value::from(adjust.base.name.as_str())
    );
    // tanpa UOM Conversion Detail untuk Box: kolom konversi kosong
    assert_eq!(out.result[1]["out_qty_box"], Value::Null);
    assert!(out.columns.iter().any(|c| c.fieldname == "out_qty_box"));

    let filters = row(json!({"from_date": "2026-12-23", "to_date": "2026-12-22"}))?;
    let error = report::run(&mut ctx, "Stock Ledger", &filters).expect_err("rentang terbalik");
    assert_eq!(error.to_string(), "From Date must be before To Date");
    let filters = row(json!({"warehouse": "Tidak Ada"}))?;
    let error = report::run(&mut ctx, "Stock Ledger", &filters).expect_err("gudang tidak dikenal");
    assert_eq!(error.to_string(), "Invalid warehouse filter");
    Ok(())
}
