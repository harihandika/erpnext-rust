//! Share Transfer, Bank Guarantee, dan Cashier Closing.

use erp_accounts::{BankGuarantee, CashierClosing, ShareTransfer};
use erp_accounts_core::Shareholder;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, document, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_accounts::register(&mut reg)?;
    Ok(reg)
}

fn holder(ctx: &mut Ctx<'_>, title: &str) -> Result<String> {
    let mut doc: Shareholder =
        serde_json::from_value(json!({"title": title, "company": "_C", "naming_series": "ACC-SH-.YYYY.-"}))?;
    document::insert(ctx, &mut doc)?;
    Ok(doc.base.name)
}

/// Rentang saham sebuah Shareholder, urut nomor awal.
fn ranges(ctx: &mut Ctx<'_>, name: &str) -> Result<Vec<(i64, i64)>> {
    let doc: Shareholder = document::get(ctx, name)?;
    let mut out: Vec<(i64, i64)> = doc.share_balance.iter().map(|r| (r.from_no, r.to_no)).collect();
    out.sort_unstable();
    Ok(out)
}

fn transfer(kind: &str, from: &str, to: &str, range: (i64, i64), folio: &str) -> Result<ShareTransfer> {
    Ok(serde_json::from_value(json!({
        "transfer_type": kind, "date": "2026-01-01", "company": "_C", "share_type": "Equity",
        "from_shareholder": from, "to_shareholder": to, "from_folio_no": folio, "rate": 10,
        "from_no": range.0, "to_no": range.1, "no_of_shares": range.1 - range.0 + 1,
        "asset_account": "Kas - C", "equity_or_liability_account": "Modal - C",
    }))?)
}

#[test]
fn share_issue_transfer_and_cancel() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    let (a, b) = (holder(&mut ctx, "A")?, holder(&mut ctx, "B")?);

    let mut issue = transfer("Issue", "", &a, (1, 500), "")?;
    document::insert(&mut ctx, &mut issue)?;
    assert_eq!(issue.amount, Decimal::from(5000));
    document::submit(&mut ctx, &mut issue)?;
    assert_eq!(ranges(&mut ctx, &a)?, [(1, 500)]);

    let mut again = transfer("Issue", "", &b, (400, 600), "")?;
    let error = document::insert(&mut ctx, &mut again).map_err(|e| e.to_string());
    assert_eq!(error.err().as_deref(), Some("The shares already exist"));

    let folio = document::get::<Shareholder>(&mut ctx, &a)?
        .folio_no
        .unwrap_or_default();
    let mut moved = transfer("Transfer", &a, &b, (101, 200), &folio)?;
    document::insert(&mut ctx, &mut moved)?;
    document::submit(&mut ctx, &mut moved)?;
    assert_eq!(ranges(&mut ctx, &a)?, [(1, 100), (201, 500)]);
    assert_eq!(ranges(&mut ctx, &b)?, [(101, 200)]);

    let mut missing = transfer("Transfer", &a, &b, (90, 110), &folio)?;
    let error = document::insert(&mut ctx, &mut missing).map_err(|e| e.to_string());
    assert_eq!(error.err(), Some(format!("The shares don't exist with the {a}")));

    let balance = frappe_core::report::run(
        &mut ctx,
        "Share Balance",
        &serde_json::from_value(json!({"date": "2026-12-31", "shareholder": b}))?,
    )?;
    let held: Vec<(Option<f64>, Option<f64>)> = balance
        .result
        .iter()
        .map(|r| {
            (
                r.get("no_of_shares").and_then(serde_json::Value::as_f64),
                r.get("amount").and_then(serde_json::Value::as_f64),
            )
        })
        .collect();
    assert_eq!(held, [(Some(100.0), Some(1000.0))]);

    document::cancel(&mut ctx, &mut moved)?;
    assert_eq!(ranges(&mut ctx, &a)?, [(1, 100), (101, 200), (201, 500)]);
    assert!(ranges(&mut ctx, &b)?.is_empty());
    Ok(())
}

#[test]
fn bank_guarantee_and_cashier_closing() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;

    let mut guarantee: BankGuarantee =
        serde_json::from_value(json!({"bg_type": "Receiving", "amount": 100, "start_date": "2026-01-01"}))?;
    let error = document::insert(&mut ctx, &mut guarantee).map_err(|e| e.to_string());
    assert_eq!(error.err().as_deref(), Some("Select the customer or supplier."));
    guarantee.customer = Some("Budi".into());
    document::insert(&mut ctx, &mut guarantee)?;
    let error = document::submit(&mut ctx, &mut guarantee).map_err(|e| e.to_string());
    assert_eq!(
        error.err().as_deref(),
        Some("Enter the Bank Guarantee Number before submitting.")
    );

    let mut closing: CashierClosing = serde_json::from_value(json!({
        "naming_series": "POS-CLO-", "user": "Administrator", "date": "2026-12-22",
        "from_time": "08:00:00", "time": "17:00:00", "expense": 10, "custody": 50, "returns": 5,
        "payments": [{"mode_of_payment": "Cash", "amount": 200}, {"mode_of_payment": "Card", "amount": 100}],
    }))?;
    document::insert(&mut ctx, &mut closing)?;
    assert_eq!(closing.net_amount, Decimal::from(265));
    Ok(())
}
