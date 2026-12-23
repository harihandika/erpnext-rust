//! Period Closing Voucher: port `test_period_closing_voucher.py` (jalur legacy) dan saldo Account Closing Balance.

use erp_accounts::period_closing::get_period_start_end_date;
use erp_accounts::{JournalEntry, PeriodClosingVoucher};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::num::{cint, flt};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_accounts::register(&mut reg)?;
    Ok(reg)
}

fn row(v: Value) -> Result<Row> {
    Ok(serde_json::from_value(v)?)
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    let company =
        json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR", "docstatus": 0});
    ctx.store.insert("Company", row(company)?)?;
    for year in ["2025", "2026"] {
        ctx.store.insert(
            "Fiscal Year",
            row(json!({"name": year, "year_start_date": format!("{year}-01-01"),
                "year_end_date": format!("{year}-12-31"), "disabled": 0, "docstatus": 0}))?,
        )?;
    }
    for name in ["Main", "Western"] {
        ctx.store.insert(
            "Cost Center",
            row(
                json!({"name": format!("{name} - C"), "cost_center_name": name, "company": "_C",
                "is_group": 0, "docstatus": 0, "lft": 0, "rgt": 0}),
            )?,
        )?;
    }
    for (name, root, report) in [
        ("Kas", "Asset", "Balance Sheet"),
        ("Surplus", "Equity", "Balance Sheet"),
        ("Aset Tetap", "Asset", "Balance Sheet"),
        ("Penjualan", "Income", "Profit and Loss"),
        ("HPP", "Expense", "Profit and Loss"),
    ] {
        ctx.store.insert(
            "Account",
            row(
                json!({"name": format!("{name} - C"), "account_name": name, "company": "_C", "is_group": 0,
                "root_type": root, "report_type": report, "account_currency": "IDR", "docstatus": 0,
                "lft": 0, "rgt": 0}),
            )?,
        )?;
    }
    Ok(())
}

// PostgreSQL di CI kehabisan lock bila banyak skema tes dibuat sekaligus; sementara sampai `frappe_core`
// membuat skema secara bertahap, tes di file ini berjalan satu per satu.
static DB: std::sync::Mutex<()> = std::sync::Mutex::new(());

macro_rules! setup {
    ($ctx:ident) => {
        let _db = DB.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let reg = registry()?;
        let mut store = test_store(&reg)?;
        let mut $ctx = Ctx::new(&mut *store, &reg, "Administrator");
        $ctx.clock = || {
            NaiveDate::from_ymd_opt(2026, 12, 22)
                .and_then(|d| d.and_hms_opt(8, 0, 0))
                .unwrap_or_default()
        };
        fixtures(&mut $ctx)?;
        $ctx.flags.ignore_links = true;
    };
}

fn journal(ctx: &mut Ctx<'_>, date: &str, debit: &str, credit: &str, amount: f64, cc: &str) -> Result<()> {
    let mut je: JournalEntry = serde_json::from_value(json!({
    "voucher_type": "Journal Entry", "company": "_C", "naming_series": "ACC-JV-.YYYY.-",
    "posting_date": date, "accounts": [
        {"account": debit, "debit_in_account_currency": amount, "cost_center": cc},
        {"account": credit, "credit_in_account_currency": amount, "cost_center": cc},
    ]}))?;
    document::insert(ctx, &mut je)?;
    document::submit(ctx, &mut je)
}

fn pcv(start: &str, end: &str, year: &str) -> Result<PeriodClosingVoucher> {
    Ok(serde_json::from_value(json!({
        "company": "_C", "fiscal_year": year, "period_start_date": start, "period_end_date": end,
        "closing_account_head": "Surplus - C", "remarks": "tutup buku", "transaction_date": end,
    }))?)
}

fn message<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(e) => e.to_string(),
        Ok(v) => panic!("expected error, got {v:?}"),
    }
}

fn text(r: &Row, k: &str) -> String {
    r.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn n(r: &Row, k: &str) -> Decimal {
    flt(r.get(k).unwrap_or(&Value::Null)).normalize()
}

fn d(v: i64) -> Decimal {
    Decimal::from(v)
}

/// (account, debit, credit, cost_center) GL Entry voucher, urut account lalu cost center.
type GlRow = (String, Decimal, Decimal, String);

fn gl(ctx: &mut Ctx<'_>, voucher: &str, cancelled: bool) -> Result<Vec<GlRow>> {
    let mut rows: Vec<_> = ctx
        .store
        .find("GL Entry", &[("voucher_no", Value::from(voucher))])?
        .into_iter()
        .filter(|r| (cint(r.get("is_cancelled").unwrap_or(&Value::Null), 0) != 0) == cancelled)
        .map(|r| {
            (
                text(&r, "account"),
                n(&r, "debit"),
                n(&r, "credit"),
                text(&r, "cost_center"),
            )
        })
        .collect();
    rows.sort();
    Ok(rows)
}

/// (account, is_pcv_entry, debit, credit, cost_center).
type ClosingRow = (String, i64, Decimal, Decimal, String);

/// Account Closing Balance satu PCV.
fn closing(ctx: &mut Ctx<'_>, voucher: &str) -> Result<Vec<ClosingRow>> {
    let mut rows: Vec<_> = ctx
        .store
        .find(
            "Account Closing Balance",
            &[("period_closing_voucher", Value::from(voucher))],
        )?
        .into_iter()
        .map(|r| {
            (
                text(&r, "account"),
                cint(
                    r.get("is_period_closing_voucher_entry").unwrap_or(&Value::Null),
                    0,
                ),
                n(&r, "debit"),
                n(&r, "credit"),
                text(&r, "cost_center"),
            )
        })
        .collect();
    rows.sort();
    Ok(rows)
}

#[test]
fn closing_entry_and_balances() -> Result<()> {
    setup!(ctx);
    journal(
        &mut ctx,
        "2026-03-15",
        "Kas - C",
        "Penjualan - C",
        400.0,
        "Main - C",
    )?;
    journal(&mut ctx, "2026-03-15", "HPP - C", "Kas - C", 600.0, "Main - C")?;

    let mut v = pcv("2026-01-01", "2026-03-31", "2026")?;
    document::insert(&mut ctx, &mut v)?;
    assert_eq!(v.base.name, "ACC-PCV-2026-00001");
    document::submit(&mut ctx, &mut v)?;
    assert_eq!(v.gle_processing_status.as_deref(), Some("Completed"));
    let main = "Main - C".to_string();
    assert_eq!(
        gl(&mut ctx, &v.base.name, false)?,
        vec![
            ("HPP - C".into(), d(0), d(600), main.clone()),
            ("Penjualan - C".into(), d(400), d(0), main.clone()),
            ("Surplus - C".into(), d(200), d(0), main.clone()),
        ]
    );
    assert_eq!(
        closing(&mut ctx, &v.base.name)?,
        vec![
            ("HPP - C".into(), 0, d(600), d(0), main.clone()),
            ("HPP - C".into(), 1, d(0), d(600), main.clone()),
            ("Kas - C".into(), 0, d(400), d(600), main.clone()),
            ("Penjualan - C".into(), 0, d(0), d(400), main.clone()),
            ("Penjualan - C".into(), 1, d(400), d(0), main.clone()),
            ("Surplus - C".into(), 1, d(200), d(0), main.clone()),
        ]
    );

    // test_gl_entries_restrictions: posting ke periode tertutup ditolak.
    let err = message(journal(
        &mut ctx,
        "2026-03-20",
        "Kas - C",
        "Penjualan - C",
        10.0,
        "Main - C",
    ));
    assert_eq!(
        err,
        "Books have been closed until the period ending on 31-03-2026. You cannot create/amend any accounting entries until this date."
    );

    // Periode berikutnya harus mulai sehari setelah PCV terakhir.
    let mut wrong = pcv("2026-04-02", "2026-06-30", "2026")?;
    assert_eq!(
        message(document::insert(&mut ctx, &mut wrong)),
        "Period Start Date must be 01-04-2026"
    );
    let (start, end) = get_period_start_end_date(&mut ctx, "2026", "_C")?;
    assert_eq!(
        (start, end),
        (
            NaiveDate::from_ymd_opt(2026, 4, 1),
            NaiveDate::from_ymd_opt(2026, 12, 31)
        )
    );

    // PCV kedua: saldo penutupan ditambah saldo PCV sebelumnya.
    journal(
        &mut ctx,
        "2026-05-10",
        "Kas - C",
        "Penjualan - C",
        250.0,
        "Western - C",
    )?;
    let mut q2 = pcv("2026-04-01", "2026-06-30", "2026")?;
    document::insert(&mut ctx, &mut q2)?;
    document::submit(&mut ctx, &mut q2)?;
    let west = "Western - C".to_string();
    assert_eq!(
        gl(&mut ctx, &q2.base.name, false)?,
        vec![
            ("Penjualan - C".into(), d(250), d(0), west.clone()),
            ("Surplus - C".into(), d(0), d(250), west.clone()),
        ]
    );
    let balances = closing(&mut ctx, &q2.base.name)?;
    assert!(balances.contains(&("Kas - C".into(), 0, d(400), d(600), main.clone())));
    assert!(balances.contains(&("Kas - C".into(), 0, d(250), d(0), west.clone())));
    assert!(balances.contains(&("Surplus - C".into(), 1, d(200), d(0), main.clone())));
    assert!(balances.contains(&("Surplus - C".into(), 1, d(0), d(250), west.clone())));
    assert_eq!(balances.len(), 10);

    // PCV lama tidak bisa dibatalkan selama ada PCV sesudahnya.
    let mut first: PeriodClosingVoucher = document::get(&mut ctx, &v.base.name)?;
    assert_eq!(
        message(document::cancel(&mut ctx, &mut first)),
        format!(
            "You cannot cancel this document because another Period Closing Entry {} exists after 2026-03-31",
            q2.base.name
        )
    );

    // Cancel: GL dibalik, saldo penutupan dihapus.
    document::cancel(&mut ctx, &mut q2)?;
    assert!(gl(&mut ctx, &q2.base.name, false)?.is_empty());
    assert_eq!(gl(&mut ctx, &q2.base.name, true)?.len(), 4);
    assert!(closing(&mut ctx, &q2.base.name)?.is_empty());
    assert_eq!(q2.gle_processing_status.as_deref(), Some("Completed"));
    Ok(())
}

#[test]
fn cost_center_wise_posting() -> Result<()> {
    setup!(ctx);
    journal(
        &mut ctx,
        "2026-02-01",
        "Kas - C",
        "Penjualan - C",
        400.0,
        "Main - C",
    )?;
    journal(
        &mut ctx,
        "2026-02-01",
        "Kas - C",
        "Penjualan - C",
        200.0,
        "Western - C",
    )?;
    let mut v = pcv("2026-01-01", "2026-03-31", "2026")?;
    document::insert(&mut ctx, &mut v)?;
    document::submit(&mut ctx, &mut v)?;
    let (main, west) = ("Main - C".to_string(), "Western - C".to_string());
    assert_eq!(
        gl(&mut ctx, &v.base.name, false)?,
        vec![
            ("Penjualan - C".into(), d(200), d(0), west.clone()),
            ("Penjualan - C".into(), d(400), d(0), main.clone()),
            ("Surplus - C".into(), d(0), d(200), west.clone()),
            ("Surplus - C".into(), d(0), d(400), main.clone()),
        ]
    );
    document::cancel(&mut ctx, &mut v)?;
    assert!(gl(&mut ctx, &v.base.name, false)?.is_empty());
    Ok(())
}

#[test]
fn validations() -> Result<()> {
    setup!(ctx);
    // test_unclosed_earlier_year_blocks_closing
    journal(
        &mut ctx,
        "2025-06-15",
        "Kas - C",
        "Penjualan - C",
        100.0,
        "Main - C",
    )?;
    let mut v = pcv("2026-01-01", "2026-12-31", "2026")?;
    assert_eq!(
        message(document::insert(&mut ctx, &mut v)),
        "Previous period is not closed. Close the period from <strong>15-06-2025</strong> first."
    );
    let mut past = pcv("2025-01-01", "2025-12-31", "2025")?;
    document::insert(&mut ctx, &mut past)?;
    document::submit(&mut ctx, &mut past)?;
    document::insert(&mut ctx, &mut v)?;

    for (patch, expected) in [
        (
            json!({"period_end_date": "2027-01-31"}),
            "Period End Date cannot be greater than Fiscal Year End Date",
        ),
        (
            json!({"closing_account_head": "Kas - C"}),
            "Closing Account Kas - C must be of type Liability / Equity",
        ),
    ] {
        let mut bad = pcv("2026-01-01", "2026-12-31", "2026")?;
        let mut value = serde_json::to_value(&bad)?;
        if let (Some(target), Some(patch)) = (value.as_object_mut(), patch.as_object()) {
            for (k, val) in patch {
                target.insert(k.clone(), val.clone());
            }
        }
        bad = serde_json::from_value(value)?;
        assert_eq!(message(document::insert(&mut ctx, &mut bad)), expected);
    }
    ctx.store.insert(
        "Account",
        row(
            json!({"name": "Laba USD - C", "account_name": "Laba USD", "company": "_C", "is_group": 0,
            "root_type": "Equity", "report_type": "Balance Sheet", "account_currency": "USD",
            "docstatus": 0, "lft": 0, "rgt": 0}),
        )?,
    )?;
    let mut usd = pcv("2026-01-01", "2026-12-31", "2026")?;
    usd.closing_account_head = Some("Laba USD - C".into());
    assert_eq!(
        message(document::insert(&mut ctx, &mut usd)),
        "Currency of the Closing Account must be IDR"
    );
    Ok(())
}
