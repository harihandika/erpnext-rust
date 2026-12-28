//! Posting Stock Ledger: FIFO, Moving Average, entri mundur, pembatalan, stok negatif, dan Bin.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use erp_stock_core::StockLedgerEntry;
use erp_stock_core::ledger::{balance_at, make_sl_entries, posting_datetime};
use frappe_core::meta::chrono::{Duration, NaiveDate};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, store, test_store};

/// Tes dijalankan bergantian: skema PostgreSQL yang dibuat paralel menghabiskan lock server.
static SCHEMA: Mutex<()> = Mutex::new(());

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    Ok(reg)
}

fn date(day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 6, day).expect("tanggal")
}

/// Jam yang selalu maju, agar `creation` tiap entri berbeda.
fn clock() -> frappe_core::meta::chrono::NaiveDateTime {
    static TICK: AtomicU32 = AtomicU32::new(0);
    let base = date(30).and_hms_opt(8, 0, 0).expect("jam");
    base + Duration::milliseconds(i64::from(TICK.fetch_add(1, Ordering::Relaxed)))
}

fn row(v: Value) -> Result<Row> {
    Ok(serde_json::from_value(v)?)
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    let company =
        json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR", "docstatus": 0});
    ctx.store.insert("Company", row(company)?)?;
    for (name, method) in [("FIFO-1", "FIFO"), ("AVG-1", "Moving Average")] {
        ctx.store.insert(
            "Item",
            row(
                json!({"name": name, "item_code": name, "is_stock_item": 1, "stock_uom": "Nos",
                "valuation_method": method, "docstatus": 0}),
            )?,
        )?;
    }
    ctx.store.insert(
        "Fiscal Year",
        row(
            json!({"name": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31",
            "disabled": 0, "docstatus": 0}),
        )?,
    )?;
    ctx.flags.ignore_mandatory = true;
    let mut root: erp_stock_core::Warehouse =
        serde_json::from_value(json!({"warehouse_name": "Semua", "company": "_C", "is_group": 1}))?;
    document::insert(ctx, &mut root)?;
    ctx.flags.ignore_mandatory = false;
    let mut main: erp_stock_core::Warehouse = serde_json::from_value(
        json!({"warehouse_name": "Utama", "company": "_C", "parent_warehouse": "Semua - C"}),
    )?;
    document::insert(ctx, &mut main)?;
    assert_eq!(main.base.name, "Utama - C");
    Ok(())
}

macro_rules! setup {
    ($ctx:ident) => {
        let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
        let reg = registry()?;
        let mut store = test_store(&reg)?;
        let mut $ctx = Ctx::new(&mut *store, &reg, "Administrator");
        $ctx.clock = clock;
        fixtures(&mut $ctx)?;
    };
}

fn sle(item: &str, voucher: &str, day: u32, qty: i64, rate: i64) -> StockLedgerEntry {
    StockLedgerEntry {
        item_code: Some(item.into()),
        warehouse: Some("Utama - C".into()),
        company: Some("_C".into()),
        posting_date: Some(date(day)),
        voucher_type: Some("Stock Entry".into()),
        voucher_no: Some(voucher.into()),
        actual_qty: Decimal::from(qty),
        incoming_rate: Decimal::from(if qty > 0 { rate } else { 0 }),
        ..StockLedgerEntry::default()
    }
}

fn post(ctx: &mut Ctx<'_>, entry: StockLedgerEntry) -> Result<()> {
    ctx.flags.ignore_links = true; // voucher contoh tidak benar-benar ada
    make_sl_entries(ctx, vec![entry], false).map(drop)
}

fn number(row: &Row, key: &str) -> f64 {
    let value = row.get(key).map_or(Decimal::ZERO, frappe_core::num::flt);
    value.to_string().parse().expect("angka")
}

/// `(qty_after_transaction, stock_value, stock_value_difference)` entri aktif voucher.
fn result(ctx: &mut Ctx<'_>, voucher: &str) -> Result<(f64, f64, f64)> {
    let filters = [
        ("voucher_no", Value::from(voucher)),
        ("is_cancelled", Value::from(0)),
    ];
    let rows = ctx.store.find("Stock Ledger Entry", &filters)?;
    let r = &rows[0];
    Ok((
        number(r, "qty_after_transaction"),
        number(r, "stock_value"),
        number(r, "stock_value_difference"),
    ))
}

fn bin(ctx: &mut Ctx<'_>, item: &str) -> Result<(f64, f64, f64)> {
    let rows = ctx.store.find("Bin", &[("item_code", Value::from(item))])?;
    assert_eq!(rows.len(), 1);
    Ok((
        number(&rows[0], "actual_qty"),
        number(&rows[0], "stock_value"),
        number(&rows[0], "valuation_rate"),
    ))
}

#[test]
fn fifo_backdated_and_cancel() -> Result<()> {
    setup!(ctx);
    post(&mut ctx, sle("FIFO-1", "IN-1", 1, 10, 100))?;
    post(&mut ctx, sle("FIFO-1", "IN-2", 10, 10, 200))?;
    post(&mut ctx, sle("FIFO-1", "OUT-1", 20, -15, 0))?;
    assert_eq!(result(&mut ctx, "OUT-1")?, (5.0, 1000.0, -2000.0));
    assert_eq!(bin(&mut ctx, "FIFO-1")?, (5.0, 1000.0, 200.0));

    // entri mundur di tengah mengubah harga pokok pengeluaran sesudahnya
    post(&mut ctx, sle("FIFO-1", "IN-0", 5, 10, 150))?;
    assert_eq!(result(&mut ctx, "IN-0")?, (20.0, 2500.0, 1500.0));
    assert_eq!(result(&mut ctx, "OUT-1")?, (15.0, 2750.0, -1750.0));
    assert_eq!(bin(&mut ctx, "FIFO-1")?.0, 15.0);
    let at = posting_datetime(date(7), None);
    let balance = balance_at(&mut ctx, "FIFO-1", "Utama - C", at)?;
    assert_eq!(
        (balance.qty, balance.queue),
        (20.0, vec![[10.0, 100.0], [10.0, 150.0]])
    );

    // pembatalan mengembalikan saldo
    let mut reversal = sle("FIFO-1", "IN-0", 5, 10, 150);
    reversal.is_cancelled = true;
    post(&mut ctx, reversal)?;
    assert_eq!(result(&mut ctx, "OUT-1")?, (5.0, 1000.0, -2000.0));
    let all = ctx
        .store
        .find("Stock Ledger Entry", &[("voucher_no", Value::from("IN-0"))])?;
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|r| number(r, "is_cancelled") == 1.0));
    Ok(())
}

#[test]
fn negative_stock_and_moving_average() -> Result<()> {
    setup!(ctx);
    post(&mut ctx, sle("AVG-1", "IN-1", 1, 10, 100))?;
    post(&mut ctx, sle("AVG-1", "IN-2", 2, 10, 200))?;
    post(&mut ctx, sle("AVG-1", "OUT-1", 3, -5, 0))?;
    assert_eq!(result(&mut ctx, "OUT-1")?, (15.0, 2250.0, -750.0));

    let error = post(&mut ctx, sle("AVG-1", "OUT-2", 4, -20, 0)).expect_err("stok kurang");
    assert!(
        error.to_string().starts_with("5 units of Item AVG-1 needed"),
        "{error}"
    );
    // entri mundur yang membuat masa depan negatif juga ditolak, dan tidak ada yang tersisa
    let error = post(&mut ctx, sle("AVG-1", "OUT-0", 1, -12, 0)).expect_err("stok masa depan kurang");
    assert!(
        error.to_string().contains("units of Item AVG-1 needed"),
        "{error}"
    );
    assert_eq!(ctx.store.find("Stock Ledger Entry", &[])?.len(), 3);
    assert_eq!(bin(&mut ctx, "AVG-1")?, (15.0, 2250.0, 150.0));

    // Stock Reconciliation menetapkan saldo
    let mut reco = sle("AVG-1", "RECO-1", 10, 0, 0);
    reco.voucher_type = Some("Stock Reconciliation".into());
    reco.qty_after_transaction = Decimal::from(3);
    reco.valuation_rate = Decimal::from(300);
    post(&mut ctx, reco)?;
    assert_eq!(result(&mut ctx, "RECO-1")?, (3.0, 900.0, -1350.0));
    assert_eq!(bin(&mut ctx, "AVG-1")?, (3.0, 900.0, 300.0));

    let gone: Result<()> = document::delete::<erp_stock_core::Warehouse>(&mut ctx, "Utama - C");
    assert!(
        gone.expect_err("masih ada stok")
            .to_string()
            .contains("quantity exists")
    );
    store::set_value(ctx.store, "Warehouse", "Utama - C", &[("disabled", json!(1))])?;
    let error = post(&mut ctx, sle("AVG-1", "IN-3", 11, 1, 1)).expect_err("gudang nonaktif");
    assert!(error.to_string().starts_with("Disabled Warehouse"), "{error}");
    Ok(())
}

/// Rate cadangan entri mundur hanya boleh datang dari entri sebelum voucher itu (`get_prior_ledger_condition`),
/// bukan dari penerimaan yang terjadi sesudahnya.
#[test]
fn fallback_rate_ignores_later_entries() -> Result<()> {
    setup!(ctx);
    for item in ["NEG-1", "NEG-2"] {
        ctx.store.insert(
            "Item",
            row(
                json!({"name": item, "item_code": item, "is_stock_item": 1, "stock_uom": "Nos",
                "valuation_method": "FIFO", "valuation_rate": 50, "docstatus": 0}),
            )?,
        )?;
    }
    post(&mut ctx, sle("NEG-1", "IN-1", 20, 10, 200))?;
    // pengeluaran mundur sebelum ada stok: Python memakai rate master Item (50), bukan rate IN-1
    make_sl_entries(&mut ctx, vec![sle("NEG-1", "OUT-1", 10, -5, 0)], true)?;
    assert_eq!(result(&mut ctx, "OUT-1")?, (-5.0, -250.0, -250.0));
    assert_eq!(result(&mut ctx, "IN-1")?, (5.0, 1000.0, 1250.0));
    // waktu posting sama: entri yang dibuat sesudahnya juga bukan "lebih dulu"
    make_sl_entries(&mut ctx, vec![sle("NEG-2", "OUT-2", 10, -5, 0)], true)?;
    make_sl_entries(&mut ctx, vec![sle("NEG-2", "IN-2", 10, 10, 300)], true)?;
    assert_eq!(result(&mut ctx, "OUT-2")?, (-5.0, -250.0, -250.0));
    Ok(())
}

#[test]
fn stock_settings_validation() -> Result<()> {
    setup!(ctx);
    ctx.flags.ignore_links = true;
    let mut settings: erp_stock_core::StockSettings = frappe_core::single::get_doc(&mut ctx)?;
    settings.valuation_method = Some("FIFO".into());
    document::save(&mut ctx, &mut settings)?;
    // item tanpa metode valuasi sendiri yang sudah punya transaksi mengunci metode bawaan
    ctx.store.insert(
        "Item",
        row(json!({"name": "X", "item_code": "X", "is_stock_item": 1, "stock_uom": "Nos", "docstatus": 0}))?,
    )?;
    post(&mut ctx, sle("X", "IN-X", 1, 1, 1))?;
    let mut settings: erp_stock_core::StockSettings = frappe_core::single::get_doc(&mut ctx)?;
    settings.valuation_method = Some("Moving Average".into());
    let error = document::save(&mut ctx, &mut settings).expect_err("terkunci");
    assert!(
        error.to_string().starts_with("Can't change the valuation method"),
        "{error}"
    );
    let mut settings: erp_stock_core::StockSettings = frappe_core::single::get_doc(&mut ctx)?;
    settings.allow_negative_stock = true;
    settings.enable_stock_reservation = true;
    let error = document::save(&mut ctx, &mut settings).expect_err("konflik");
    assert!(
        error
            .to_string()
            .contains("<strong>Stock Reservation</strong> is enabled"),
        "{error}"
    );
    Ok(())
}
