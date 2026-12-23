//! Exchange Rate Revaluation atas jurnal valuta asing nyata.

use erp_accounts::exchange_rate_revaluation::{
    check_journal_and_reversal, get_accounts_data, make_jv_entries, make_reverse_journals,
};
use erp_accounts::{ExchangeRateRevaluation, JournalEntry};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{
    CORE_DOCTYPE_JSON, Ctx, Error, Registry, Result, Row, builtin, document, method, test_store,
};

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
    let company = json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR",
        "cost_center": "Utama - C", "unrealized_exchange_gain_loss_account": "Selisih - C",
        "round_off_account": "Selisih - C", "round_off_cost_center": "Utama - C", "docstatus": 0});
    ctx.store.insert("Company", row(company)?)?;
    ctx.store.insert(
        "Fiscal Year",
        row(
            json!({"name": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31",
            "disabled": 0, "docstatus": 0}),
        )?,
    )?;
    for (name, kind, report, root, currency) in [
        ("Kas USD", "Cash", "Balance Sheet", "Asset", "USD"),
        ("Bank USD", "Bank", "Balance Sheet", "Asset", "USD"),
        ("Penjualan", "Income Account", "Profit and Loss", "Income", "IDR"),
        ("Selisih", "", "Profit and Loss", "Expense", "IDR"),
    ] {
        ctx.store.insert(
            "Account",
            row(
                json!({"name": format!("{name} - C"), "account_name": name, "company": "_C", "is_group": 0,
                "report_type": report, "root_type": root, "account_type": kind, "account_currency": currency,
                "docstatus": 0, "lft": 0, "rgt": 0}),
            )?,
        )?;
    }
    ctx.store.insert(
        "Cost Center",
        row(json!({"name": "Utama - C", "company": "_C", "is_group": 0, "docstatus": 0}))?,
    )?;
    ctx.store.insert(
        "Currency Exchange",
        row(
            json!({"name": "2026-12-01-USD-IDR", "date": "2026-12-01", "from_currency": "USD",
            "to_currency": "IDR", "exchange_rate": 16000, "docstatus": 0}),
        )?,
    )
}

/// Jurnal valuta asing: `amount` USD pada kurs `rate`, positif berarti masuk ke `account`.
fn move_usd(ctx: &mut Ctx<'_>, account: &str, amount: i64, rate: i64) -> Result<()> {
    let (debit, credit) = (amount.max(0), (-amount).max(0));
    let base = amount.abs() * rate;
    let (income_debit, income_credit) = if amount > 0 { (0, base) } else { (base, 0) };
    let mut je: JournalEntry = serde_json::from_value(json!({
    "voucher_type": "Journal Entry", "company": "_C", "naming_series": "ACC-JV-.YYYY.-",
    "posting_date": "2026-12-10", "multi_currency": 1,
    "accounts": [
        {"account": account, "debit_in_account_currency": debit, "credit_in_account_currency": credit,
         "exchange_rate": rate},
        {"account": "Penjualan - C", "debit_in_account_currency": income_debit,
         "credit_in_account_currency": income_credit, "cost_center": "Utama - C"},
    ]}))?;
    document::insert(ctx, &mut je)?;
    document::submit(ctx, &mut je)
}

/// (saldo company, saldo mata uang akun) dari GL.
fn balances(ctx: &mut Ctx<'_>, account: &str) -> Result<(i64, i64)> {
    let rows = ctx.store.find(
        "GL Entry",
        &[
            ("account", Value::from(account)),
            ("is_cancelled", Value::from(0)),
        ],
    )?;
    let number = |v: Option<&Value>| match v {
        Some(Value::String(s)) => s.parse::<f64>().unwrap_or(0.0),
        other => other.and_then(Value::as_f64).unwrap_or(0.0),
    };
    let sum = |debit: &str, credit: &str| {
        let total: f64 = rows
            .iter()
            .map(|r| number(r.get(debit)) - number(r.get(credit)))
            .sum();
        #[allow(clippy::cast_possible_truncation)]
        {
            total.round() as i64
        }
    };
    Ok((
        sum("debit", "credit"),
        sum("debit_in_account_currency", "credit_in_account_currency"),
    ))
}

#[test]
fn revaluation_books_unrealized_gain() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = || {
        NaiveDate::from_ymd_opt(2026, 12, 22)
            .and_then(|d| d.and_hms_opt(8, 0, 0))
            .unwrap_or_default()
    };
    fixtures(&mut ctx)?;
    ctx.flags.ignore_links = true; // Currency tidak dibuat
    move_usd(&mut ctx, "Kas USD - C", 100, 15_000)?;
    // bersaldo nol dalam USD tetapi masih bersaldo rupiah
    move_usd(&mut ctx, "Bank USD - C", 50, 15_000)?;
    move_usd(&mut ctx, "Bank USD - C", -50, 15_500)?;
    assert_eq!(balances(&mut ctx, "Bank USD - C")?, (-25_000, 0));

    let mut doc: ExchangeRateRevaluation = serde_json::from_value(json!({
        "company": "_C", "posting_date": "2026-12-22", "rounding_loss_allowance": 0.05}))?;
    doc.accounts = get_accounts_data(&mut ctx, &doc)?;
    let found: Vec<(&str, i64, bool)> = doc
        .accounts
        .iter()
        .map(|a| {
            let gain: i64 = a.gain_loss.normalize().to_string().parse().unwrap_or(0);
            (a.account.as_deref().unwrap_or(""), gain, a.zero_balance)
        })
        .collect();
    assert_eq!(
        found,
        [("Kas USD - C", 100_000, false), ("Bank USD - C", 25_000, true)]
    );
    document::insert(&mut ctx, &mut doc)?;
    document::submit(&mut ctx, &mut doc)?;
    assert_eq!(doc.total_gain_loss.normalize().to_string(), "125000");

    let (revaluation, zero) = make_jv_entries(&mut ctx, &doc.base.name)?;
    for name in [revaluation, zero].into_iter().flatten() {
        let mut je: JournalEntry = document::get(&mut ctx, &name)?;
        document::submit(&mut ctx, &mut je)?;
    }
    assert_eq!(balances(&mut ctx, "Kas USD - C")?, (1_600_000, 100));
    assert_eq!(balances(&mut ctx, "Bank USD - C")?, (0, 0));
    assert_eq!(balances(&mut ctx, "Selisih - C")?.0, -125_000);

    let drafts = make_reverse_journals(&mut ctx, &doc.base.name)?;
    assert_eq!(drafts.len(), 2);
    let posted = check_journal_and_reversal(&mut ctx, &doc.base.name)?;
    assert_eq!(posted, (true, false));
    Ok(())
}

#[test]
fn revaluation_endpoints_and_permissions() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    fixtures(&mut ctx)?;
    ctx.flags.ignore_links = true;
    move_usd(&mut ctx, "Kas USD - C", 100, 15_000)?;
    let path = "erpnext.accounts.doctype.exchange_rate_revaluation.exchange_rate_revaluation";
    let call = |ctx: &mut Ctx<'_>, name: &str, args: Value| {
        method::execute(ctx, &format!("{path}.{name}"), "POST", row(args)?)
    };
    let docs = json!({"docs": {"company": "_C", "posting_date": "2026-12-22"}});
    let accounts = call(&mut ctx, "get_accounts_data", docs.clone())?;
    assert_eq!(accounts[0]["account"], json!("Kas USD - C"));
    let details = json!({"company": "_C", "posting_date": "2026-12-22", "account": "Kas USD - C"});
    call(&mut ctx, "get_account_details", details.clone())?;
    assert!(
        call(&mut ctx, "get_account_details", json!({"account": "Kas USD - C"})).is_err(),
        "company dan tanggal wajib"
    );

    ctx.user = "staf@example.com".into();
    for (name, args) in [
        ("get_accounts_data", docs),
        ("get_account_details", details),
        ("make_jv_entries", json!({"name": "tidak-ada"})),
        ("make_reverse_journal", json!({"name": "tidak-ada"})),
    ] {
        let result = call(&mut ctx, name, args);
        assert!(
            matches!(result, Err(Error::PermissionDenied(_))),
            "{name}: {result:?}"
        );
    }
    Ok(())
}
