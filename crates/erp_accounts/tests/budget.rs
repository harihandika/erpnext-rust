//! Budget dan Cost Center Allocation: port `test_budget.py` (validasi dan distribusi) dan
//! `test_cost_center_allocation.py` (pemecahan GL per cost center).

use erp_accounts::{Budget, CostCenterAllocation, JournalEntry};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::num::flt;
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
    ctx.store.insert(
        "Fiscal Year",
        row(
            json!({"name": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31",
            "disabled": 0, "docstatus": 0}),
        )?,
    )?;
    for (name, group, lft, rgt) in [
        ("Root", 1, 1, 10),
        ("Main", 0, 2, 3),
        ("Sub1", 0, 4, 5),
        ("Sub2", 0, 6, 7),
        ("Sub3", 0, 8, 9),
    ] {
        ctx.store.insert(
            "Cost Center",
            row(
                json!({"name": format!("{name} - C"), "cost_center_name": name, "company": "_C",
                "is_group": group, "docstatus": 0, "lft": lft, "rgt": rgt}),
            )?,
        )?;
    }
    for (name, root, report, group) in [
        ("Kas", "Asset", "Balance Sheet", 0),
        ("Beban", "Expense", "Profit and Loss", 1),
        ("HPP", "Expense", "Profit and Loss", 0),
    ] {
        ctx.store.insert(
            "Account",
            row(
                json!({"name": format!("{name} - C"), "account_name": name, "company": "_C",
                "is_group": group, "root_type": root, "report_type": report, "account_currency": "IDR",
                "docstatus": 0, "lft": 0, "rgt": 0}),
            )?,
        )?;
    }
    Ok(())
}

macro_rules! setup {
    ($ctx:ident) => {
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

fn expense(ctx: &mut Ctx<'_>, date: &str, amount: f64, cc: &str) -> Result<String> {
    let mut je: JournalEntry = serde_json::from_value(json!({
    "voucher_type": "Journal Entry", "company": "_C", "naming_series": "ACC-JV-.YYYY.-",
    "posting_date": date, "accounts": [
        {"account": "HPP - C", "debit_in_account_currency": amount, "cost_center": cc},
        {"account": "Kas - C", "credit_in_account_currency": amount, "cost_center": cc},
    ]}))?;
    document::insert(ctx, &mut je)?;
    document::submit(ctx, &mut je)?;
    Ok(je.base.name)
}

fn message<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(e) => e.to_string(),
        Ok(v) => panic!("expected error, got {v:?}"),
    }
}

fn dec(v: &str) -> Decimal {
    v.parse::<Decimal>().unwrap_or_default()
}

fn allocation(valid_from: &str, main: &str, rows: &[(&str, f64)]) -> Result<CostCenterAllocation> {
    let rows: Vec<Value> = rows
        .iter()
        .map(|(cc, p)| json!({"cost_center": cc, "percentage": p}))
        .collect();
    Ok(serde_json::from_value(json!({
        "company": "_C", "main_cost_center": main, "valid_from": valid_from,
        "allocation_percentages": rows,
    }))?)
}

#[test]
fn cost_center_allocation_splits_gl() -> Result<()> {
    setup!(ctx);
    let mut cca = allocation(
        "2026-03-01",
        "Main - C",
        &[("Sub1 - C", 60.0), ("Sub2 - C", 40.0)],
    )?;
    document::insert(&mut ctx, &mut cca)?;
    document::submit(&mut ctx, &mut cca)?;

    let voucher = expense(&mut ctx, "2026-03-10", 1000.0, "Main - C")?;
    let mut rows: Vec<(String, String, Decimal, Decimal)> = ctx
        .store
        .find("GL Entry", &[("voucher_no", Value::from(voucher.as_str()))])?
        .iter()
        .map(|r| {
            let t = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let n = |k: &str| flt(r.get(k).unwrap_or(&Value::Null)).normalize();
            (t("account"), t("cost_center"), n("debit"), n("credit"))
        })
        .collect();
    rows.sort();
    assert_eq!(
        rows,
        vec![
            ("HPP - C".into(), "Sub1 - C".into(), dec("600"), dec("0")),
            ("HPP - C".into(), "Sub2 - C".into(), dec("400"), dec("0")),
            ("Kas - C".into(), "Sub1 - C".into(), dec("0"), dec("600")),
            ("Kas - C".into(), "Sub2 - C".into(), dec("0"), dec("400")),
        ]
    );
    // Sebelum valid_from tidak dipecah.
    let mut early = allocation("2026-06-01", "Sub3 - C", &[("Sub1 - C", 100.0)])?;
    document::insert(&mut ctx, &mut early)?;

    // Validasi.
    for (doc, expected) in [
        (
            allocation("2026-04-01", "Main - C", &[("Sub1 - C", 60.0), ("Sub2 - C", 30.0)])?,
            "Total percentage against cost centers should be 100".to_string(),
        ),
        (
            allocation("2026-04-01", "Sub3 - C", &[("Sub1 - C", 0.0), ("Sub2 - C", 100.0)])?,
            "Row #1: Percentage (%) for Cost Center <strong>Sub1 - C</strong> must be greater than 0".to_string(),
        ),
        (
            allocation("2026-03-01", "Main - C", &[("Sub3 - C", 100.0)])?,
            "Cost Center Allocation CC-ALLOC-00001 for <strong>Main - C</strong> is already valid from <strong>01-03-2026</strong>".to_string(),
        ),
        (
            allocation("2026-03-01", "Sub2 - C", &[("Sub3 - C", 100.0)])?,
            "Valid From must be after 2026-03-10 as last GL Entry against the cost center Sub2 - C posted on this date".to_string(),
        ),
        (
            allocation("2026-04-01", "Sub3 - C", &[("Sub3 - C", 100.0)])?,
            "Main Cost Center Sub3 - C cannot be entered in the child table".to_string(),
        ),
        (
            allocation("2026-04-01", "Sub1 - C", &[("Sub3 - C", 100.0)])?,
            "Sub1 - C cannot be used as a Main Cost Center because it has been used as child in Cost Center Allocation CC-ALLOC-00001".to_string(),
        ),
        (
            allocation("2026-04-01", "Sub3 - C", &[("Main - C", 100.0)])?,
            "Cost Center Main - C cannot be used for allocation as it is used as main cost center in other allocation record.".to_string(),
        ),
        (
            allocation("2026-04-01", "Sub3 - C", &[("Root - C", 100.0)])?,
            "Cost Center <strong>Root - C</strong> is a group cost center and cannot be used in an allocation"
                .to_string(),
        ),
    ] {
        let mut doc = doc;
        assert_eq!(message(document::insert(&mut ctx, &mut doc)), expected);
    }
    Ok(())
}

fn budget(amount: f64, frequency: &str, account: &str, cc: &str) -> Result<Budget> {
    Ok(serde_json::from_value(json!({
        "naming_series": "BUDGET-.########", "budget_against": "Cost Center", "company": "_C",
        "cost_center": cc, "account": account, "budget_amount": amount, "from_fiscal_year": "2026",
        "to_fiscal_year": "2026", "distribution_frequency": frequency, "distribute_equally": 1,
    }))?)
}

#[test]
fn budget_validation_and_distribution() -> Result<()> {
    setup!(ctx);
    let mut monthly = budget(1200.0, "Monthly", "HPP - C", "Main - C")?;
    document::insert(&mut ctx, &mut monthly)?;
    assert_eq!(monthly.base.name, "BUDGET-00000001");
    assert_eq!(monthly.budget_start_date, NaiveDate::from_ymd_opt(2026, 1, 1));
    assert!(monthly.applicable_on_booking_actual_expenses);
    assert_eq!(monthly.budget_distribution.len(), 12);
    let feb = &monthly.budget_distribution[1];
    assert_eq!(
        (feb.start_date, feb.end_date),
        (
            NaiveDate::from_ymd_opt(2026, 2, 1),
            NaiveDate::from_ymd_opt(2026, 2, 28)
        )
    );
    assert_eq!((feb.amount, feb.percent), (dec("100"), dec("8.333")));
    assert_eq!(monthly.budget_distribution_total, dec("1200"));

    // Frekuensi diubah: distribusi dibangkitkan ulang.
    monthly.distribution_frequency = Some("Quarterly".into());
    monthly.budget_amount = dec("1000");
    document::save(&mut ctx, &mut monthly)?;
    let amounts: Vec<(Decimal, Decimal)> = monthly
        .budget_distribution
        .iter()
        .map(|r| (r.amount, r.percent))
        .collect();
    assert_eq!(amounts, vec![(dec("250"), dec("25")); 4]);
    assert_eq!(
        monthly.budget_distribution[3].end_date,
        NaiveDate::from_ymd_opt(2026, 12, 31)
    );

    // Distribusi manual: hanya jumlah berubah, persen tetap.
    monthly.distribute_equally = false;
    monthly.budget_distribution[0].percent = dec("40");
    monthly.budget_distribution[1].percent = dec("10");
    document::save(&mut ctx, &mut monthly)?;
    monthly.budget_amount = dec("2000");
    document::save(&mut ctx, &mut monthly)?;
    let amounts: Vec<Decimal> = monthly.budget_distribution.iter().map(|r| r.amount).collect();
    assert_eq!(amounts, vec![dec("800"), dec("200"), dec("500"), dec("500")]);
    monthly.budget_distribution[0].amount = dec("900");
    assert_eq!(
        message(document::save(&mut ctx, &mut monthly)),
        "Total distributed amount 2100.0 must be equal to Budget Amount 2000.0"
    );

    for (doc, expected) in [
        (
            budget(1000.0, "Monthly", "HPP - C", "Main - C")?,
            format!(
                "Another Budget record '{}' already exists against Cost Center 'Main - C' and account 'HPP - C' with overlapping fiscal years.",
                monthly.base.name
            ),
        ),
        (
            budget(0.0, "Monthly", "HPP - C", "Sub1 - C")?,
            "Budget Amount can not be 0.0.".to_string(),
        ),
        (
            budget(100.0, "Monthly", "Beban - C", "Sub1 - C")?,
            "Budget cannot be assigned against Group Account Beban - C".to_string(),
        ),
        (
            budget(100.0, "Monthly", "Kas - C", "Sub1 - C")?,
            "Budget cannot be assigned against Kas - C, as its Root Type is not of Income or Expense"
                .to_string(),
        ),
        (
            budget(100.0, "Monthly", "HPP - C", "")?,
            "Cost Center is mandatory".to_string(),
        ),
    ] {
        let mut doc = doc;
        assert_eq!(message(document::insert(&mut ctx, &mut doc)), expected);
    }
    let mut po_only = budget(100.0, "Monthly", "HPP - C", "Sub1 - C")?;
    po_only.applicable_on_purchase_order = true;
    assert_eq!(
        message(document::insert(&mut ctx, &mut po_only)),
        "Please enable Applicable on Booking Actual Expenses"
    );

    // Pengeluaran yang sudah ada melebihi anggaran (cost center grup menghitung turunannya).
    expense(&mut ctx, "2026-02-01", 5000.0, "Sub2 - C")?;
    let mut tight = budget(1000.0, "Monthly", "HPP - C", "Sub2 - C")?;
    assert_eq!(
        message(document::insert(&mut ctx, &mut tight)),
        "Spending for Account <strong>HPP - C</strong> (<strong>_C</strong>) between <strong>2026-01-01</strong> and <strong>2026-12-31</strong> has already exceeded the new allocated budget. Spent: <strong>5,000.00</strong>, Budget: <strong>1,000.00</strong>"
    );
    let spent = erp_accounts::budget::get_actual_expense(
        &mut ctx,
        "_C",
        "HPP - C",
        "cost_center",
        "Root - C",
        (
            NaiveDate::from_ymd_opt(2026, 1, 1),
            NaiveDate::from_ymd_opt(2026, 12, 31),
        ),
    )?;
    assert!((spent - 5000.0).abs() < 1e-9);

    // Submit dan cancel.
    let mut sub1 = budget(100.0, "Yearly", "HPP - C", "Sub1 - C")?;
    document::insert(&mut ctx, &mut sub1)?;
    assert_eq!(sub1.budget_distribution.len(), 1);
    document::submit(&mut ctx, &mut sub1)?;
    document::cancel(&mut ctx, &mut sub1)?;
    assert_eq!(sub1.commitment_version, 0);
    Ok(())
}

/// Anggaran tahunan dengan aksi Stop menolak Journal Entry yang melewatinya, baik oleh `BudgetValidation`
/// (bawaan) maupun pengendali anggaran lama (`use_legacy_budget_controller`); yang masih muat lolos.
#[test]
fn posting_over_annual_budget_is_stopped() -> Result<()> {
    setup!(ctx);
    let mut capped = budget(1000.0, "Yearly", "HPP - C", "Root - C")?;
    capped.action_if_annual_budget_exceeded = Some("Stop".into());
    capped.action_if_accumulated_monthly_budget_exceeded = Some("Ignore".into());
    document::insert(&mut ctx, &mut capped)?;
    document::submit(&mut ctx, &mut capped)?;
    let spend = |amount: i64| -> Result<JournalEntry> {
        Ok(serde_json::from_value(
            json!({"voucher_type": "Journal Entry", "company": "_C",
            "naming_series": "ACC-JV-.YYYY.-", "posting_date": "2026-06-15", "accounts": [
                {"account": "HPP - C", "cost_center": "Sub1 - C", "debit_in_account_currency": amount},
                {"account": "Kas - C", "credit_in_account_currency": amount}]}),
        )?)
    };
    let mut within = spend(900)?;
    document::insert(&mut ctx, &mut within)?;
    document::submit(&mut ctx, &mut within)?;
    // voucher yang ditolak tidak meninggalkan GL
    let rejected = |ctx: &mut Ctx<'_>| -> Result<String> {
        let mut over = spend(200)?;
        document::insert(ctx, &mut over)?;
        let error = message(document::submit(ctx, &mut over));
        let posted = ctx.store.find(
            "GL Entry",
            &[("voucher_no", Value::from(over.base.name.as_str()))],
        )?;
        assert!(posted.is_empty());
        Ok(error)
    };
    let error = rejected(&mut ctx)?;
    assert!(
        error.starts_with("Annual Budget for Account HPP - C against Cost Center: Sub1 - C is ")
            && error.contains("It will be exceeded by "),
        "{error}"
    );
    let legacy = [("use_legacy_budget_controller", Value::from(1))];
    frappe_core::single::set_value(&mut ctx, "Accounts Settings", &legacy)?;
    assert_eq!(
        rejected(&mut ctx)?,
        "Annual Budget for Account <strong>HPP - C</strong> against Cost Center <strong>Root - C</strong> is <strong>1,000.00</strong>. It is already exceeded by <strong>100.00</strong>."
    );
    let mut fits = spend(50)?;
    document::insert(&mut ctx, &mut fits)?;
    document::submit(&mut ctx, &mut fits)?;
    Ok(())
}

/// Budget Variance: anggaran tahunan dibandingkan realisasi GL.
#[test]
fn budget_variance_report() -> Result<()> {
    setup!(ctx);
    let mut plan = budget(1200.0, "Monthly", "HPP - C", "Main - C")?;
    document::insert(&mut ctx, &mut plan)?;
    document::submit(&mut ctx, &mut plan)?;
    expense(&mut ctx, "2026-03-10", 100.0, "Main - C")?;
    let filters = row(
        json!({"company": "_C", "budget_against": "Cost Center", "period": "Yearly",
        "from_fiscal_year": "2026", "to_fiscal_year": "2026"}),
    )?;
    let out = frappe_core::report::run(&mut ctx, "Budget Variance Report", &filters)?;
    assert_eq!(out.result.len(), 1);
    let number = |key: &str| {
        out.result[0]
            .get(key)
            .and_then(Value::as_f64)
            .map(|v| v.round() as i64)
    };
    assert_eq!(number("budget_2026"), Some(1200));
    assert_eq!(number("actual_2026"), Some(100));
    assert_eq!(number("variance_2026"), Some(1100));
    Ok(())
}
