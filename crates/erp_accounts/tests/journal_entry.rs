//! Journal Entry: submit memposting GL dan Payment Ledger, cancel membalikkannya, amend.

use erp_accounts::JournalEntry;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, store, test_store};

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
    ctx.store.insert(
        "Fiscal Year",
        row(
            json!({"name": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31",
            "disabled": 0, "docstatus": 0}),
        )?,
    )?;
    for (name, root, kind, currency) in [
        ("Kas", "Asset", "Cash", "IDR"),
        ("Kas USD", "Asset", "Cash", "USD"),
        ("Piutang", "Asset", "Receivable", "IDR"),
        ("Modal", "Equity", "", "IDR"),
    ] {
        ctx.store.insert(
            "Account",
            row(
                json!({"name": format!("{name} - C"), "account_name": name, "company": "_C", "is_group": 0,
                "root_type": root, "report_type": "Balance Sheet", "account_type": kind,
                "account_currency": currency, "docstatus": 0, "lft": 0, "rgt": 0}),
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
        $ctx.flags.ignore_links = true; // Customer dan Currency belum dibuat
    };
}

fn entry(voucher_type: &str, accounts: Value) -> Result<JournalEntry> {
    Ok(serde_json::from_value(
        json!({"voucher_type": voucher_type, "company": "_C",
        "naming_series": "ACC-JV-.YYYY.-", "posting_date": "2026-06-15", "accounts": accounts}),
    )?)
}

fn debit(account: &str, amount: f64) -> Value {
    json!({"account": account, "debit_in_account_currency": amount})
}

fn credit(account: &str, amount: f64) -> Value {
    json!({"account": account, "credit_in_account_currency": amount})
}

fn gl(ctx: &mut Ctx<'_>, doctype: &str, voucher: &str) -> Result<Vec<Row>> {
    ctx.store.find(doctype, &[("voucher_no", Value::from(voucher))])
}

fn sum(rows: &[Row], key: &str) -> Decimal {
    rows.iter()
        .filter_map(|r| r.get(key).map(frappe_core::num::flt))
        .sum::<Decimal>()
        .normalize()
}

fn message<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(e) => e.to_string(),
        Ok(v) => panic!("expected error, got {v:?}"),
    }
}

#[test]
fn submit_cancel_amend() -> Result<()> {
    setup!(ctx);
    let receivable = json!({"account": "Piutang - C", "party_type": "Customer", "party": "Budi",
        "debit_in_account_currency": 1_250_000});
    let mut je = entry(
        "Journal Entry",
        json!([receivable, credit("Modal - C", 1_250_000.0)]),
    )?;
    document::insert(&mut ctx, &mut je)?;
    assert_eq!(je.base.name, "ACC-JV-2026-00001");
    assert_eq!(je.total_debit, Decimal::from(1_250_000));
    assert_eq!(je.accounts[0].against_account.as_deref(), Some("Modal - C"));
    assert_eq!(je.accounts[1].against_account.as_deref(), Some("Budi"));
    assert_eq!(je.title.as_deref(), Some("Budi"));
    assert!(gl(&mut ctx, "GL Entry", &je.base.name)?.is_empty());

    document::submit(&mut ctx, &mut je)?;
    let rows = gl(&mut ctx, "GL Entry", &je.base.name)?;
    assert_eq!(rows.len(), 2);
    assert_eq!(sum(&rows, "debit"), Decimal::from(1_250_000));
    assert_eq!(sum(&rows, "credit"), Decimal::from(1_250_000));
    let ple = gl(&mut ctx, "Payment Ledger Entry", &je.base.name)?;
    assert_eq!((ple.len(), sum(&ple, "amount")), (1, Decimal::from(1_250_000)));

    document::cancel(&mut ctx, &mut je)?;
    let rows = gl(&mut ctx, "GL Entry", &je.base.name)?;
    assert_eq!(rows.len(), 4);
    assert_eq!(sum(&rows, "debit"), sum(&rows, "credit"));
    assert!(rows.iter().all(|r| {
        r.get("is_cancelled")
            .is_some_and(|v| frappe_core::num::cint(v, 0) == 1)
    }));
    assert_eq!(
        sum(&gl(&mut ctx, "Payment Ledger Entry", &je.base.name)?, "amount"),
        Decimal::ZERO
    );

    let mut amended = document::amend(&ctx, &je)?;
    document::insert(&mut ctx, &mut amended)?;
    assert_eq!(amended.base.name, "ACC-JV-2026-00001-1");
    Ok(())
}

#[test]
fn validation_and_multi_currency() -> Result<()> {
    setup!(ctx);
    let mut unbalanced = entry(
        "Journal Entry",
        json!([debit("Kas - C", 100.0), credit("Modal - C", 90.0)]),
    )?;
    document::insert(&mut ctx, &mut unbalanced)?;
    assert_eq!(
        message(document::submit(&mut ctx, &mut unbalanced)),
        "Total Debit must be equal to Total Credit. The difference is 10"
    );
    for (accounts, expected) in [
        (json!([]), "Accounts table cannot be blank."),
        (
            json!([debit("Piutang - C", 1.0), credit("Modal - C", 1.0)]),
            "Row 1: Party Type and Party is required for Receivable / Payable account Piutang - C",
        ),
        (
            json!([debit("Kas - C", 0.0), credit("Modal - C", 1.0)]),
            "Row 1: Both Debit and Credit values cannot be zero",
        ),
        (
            json!([debit("Kas USD - C", 1.0), credit("Modal - C", 1.0)]),
            "Please check Multi Currency option to allow accounts with other currency",
        ),
    ] {
        let mut je = entry("Journal Entry", accounts)?;
        assert_eq!(message(document::insert(&mut ctx, &mut je)), expected);
    }
    let mut bank = entry(
        "Bank Entry",
        json!([debit("Kas - C", 1.0), credit("Modal - C", 1.0)]),
    )?;
    document::insert(&mut ctx, &mut bank)?;
    assert!(message(document::submit(&mut ctx, &mut bank)).starts_with("Reference No & Reference Date"));

    // valuta asing: nilai company = nilai akun x kurs
    let usd = json!({"account": "Kas USD - C", "debit_in_account_currency": 10.5, "exchange_rate": 15750.25});
    let mut foreign = entry("Journal Entry", json!([usd, credit("Modal - C", 165_377.63)]))?;
    foreign.multi_currency = true;
    document::insert(&mut ctx, &mut foreign)?;
    assert_eq!(
        foreign.accounts[0].debit,
        "165377.63".parse::<Decimal>().expect("angka")
    );
    document::submit(&mut ctx, &mut foreign)?;
    let rows = gl(&mut ctx, "GL Entry", &foreign.base.name)?;
    assert_eq!(
        sum(&rows, "debit_in_account_currency"),
        "10.5".parse::<Decimal>().expect("angka")
    );
    assert_eq!(sum(&rows, "debit"), sum(&rows, "credit"));
    // akun dengan GL tidak bisa dihapus
    store::get(ctx.store, "Account", "Kas USD - C")?;
    let gone: Result<()> = document::delete::<erp_accounts_core::Account>(&mut ctx, "Kas USD - C");
    assert!(gone.is_err());
    Ok(())
}

#[test]
fn reverse_journal_swaps_sides() -> Result<()> {
    setup!(ctx);
    let mut je = entry(
        "Journal Entry",
        json!([debit("Kas - C", 500.0), credit("Modal - C", 500.0)]),
    )?;
    document::insert(&mut ctx, &mut je)?;
    let draft = erp_accounts::journal_entry::map_reverse_journal_entry(&mut ctx, &je.base.name);
    assert!(message(draft).contains("docstatus=1"));
    document::submit(&mut ctx, &mut je)?;

    let mut reversal = erp_accounts::journal_entry::map_reverse_journal_entry(&mut ctx, &je.base.name)?;
    assert_eq!(reversal.reversal_of.as_deref(), Some(je.base.name.as_str()));
    assert_eq!(
        reversal.accounts[0].credit_in_account_currency,
        Decimal::from(500)
    );
    assert_eq!(reversal.accounts[1].debit_in_account_currency, Decimal::from(500));
    document::insert(&mut ctx, &mut reversal)?;
    document::submit(&mut ctx, &mut reversal)?;

    let again = erp_accounts::journal_entry::map_reverse_journal_entry(&mut ctx, &je.base.name);
    assert!(message(again).contains("already exists"));
    let twice = erp_accounts::journal_entry::map_reverse_journal_entry(&mut ctx, &reversal.base.name);
    assert!(message(twice).contains("is already a Reverse Journal Entry"));
    Ok(())
}
