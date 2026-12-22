//! ACC-02 (master akuntansi) dan ACC-04-008 (posting General Ledger).

use erp_accounts_core::controllers::get_fiscal_year;
use erp_accounts_core::general_ledger::{Posting, PostingOptions, make_gl_entries, reverse_gl_entries};
use erp_accounts_core::{
    Account, AccountingDimensionFilter, AccountingPeriod, AccountsSettings, BankAccount, BankAccountBalance,
    BankAccountSubtype, BankAccountType, CostCenter, CouponCode, DunningType, FinanceBook, FiscalYear,
    GlEntry, ItemTaxTemplate, JournalEntryTemplate, LoyaltyProgram, ModeOfPayment, MonthlyDistribution,
    PartyLink, PaymentTerm, PaymentTermsTemplate, SalesTaxesAndChargesTemplate, ShareType, Shareholder,
    ShippingRule, SubscriptionPlan, TaxCategory, TaxRule, TaxWithholdingCategory,
};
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
    Ok(reg)
}

fn insert<T: frappe_core::Controller>(ctx: &mut Ctx<'_>, v: Value) -> Result<T> {
    let mut d: T = serde_json::from_value(v)?;
    document::insert(ctx, &mut d)?;
    Ok(d)
}

fn message<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(e) => e.to_string(),
        Ok(v) => panic!("expected error, got {v:?}"),
    }
}

fn rows(ctx: &mut Ctx<'_>, doctype: &str, voucher: &str) -> Result<Vec<Row>> {
    let mut rows = ctx.store.find(doctype, &[("voucher_no", Value::from(voucher))])?;
    rows.sort_by_key(|r| (number(r, "is_cancelled"), text(r, "account").to_string()));
    Ok(rows)
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn number(row: &Row, key: &str) -> Decimal {
    row.get(key)
        .map_or(Decimal::ZERO, frappe_core::num::flt)
        .normalize()
}

fn dec(v: &str) -> Decimal {
    v.parse().expect("angka")
}

/// Company "_C" dengan bagan akun kecil, satu Cost Center, dan tahun buku 2026.
fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    let company: Row = serde_json::from_value(json!({
        "name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR", "docstatus": 0,
    }))?;
    ctx.store.insert("Company", company)?;
    ctx.flags.ignore_links = true; // Currency dan master lain tidak diperlukan
    for (name, parent, root_type, account_type, group) in [
        ("Aset", "", "Asset", "", 1),
        ("Kas", "Aset - C", "", "Cash", 0),
        ("Piutang", "Aset - C", "", "Receivable", 0),
        ("Pendapatan", "", "Income", "", 1),
        ("Penjualan", "Pendapatan - C", "", "Income Account", 0),
        ("Pembulatan", "Pendapatan - C", "", "Round Off", 0),
    ] {
        ctx.flags.ignore_mandatory = parent.is_empty(); // akun akar tanpa induk
        insert::<Account>(
            ctx,
            json!({"account_name": name, "company": "_C", "parent_account": parent, "root_type": root_type,
                "account_type": account_type, "is_group": group}),
        )?;
    }
    ctx.flags.ignore_mandatory = true;
    insert::<CostCenter>(
        ctx,
        json!({"cost_center_name": "_C", "company": "_C", "is_group": 1}),
    )?;
    ctx.flags.ignore_mandatory = false;
    insert::<CostCenter>(
        ctx,
        json!({"cost_center_name": "Utama", "company": "_C", "parent_cost_center": "_C - C"}),
    )?;
    insert::<FiscalYear>(
        ctx,
        json!({"year": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31"}),
    )?;
    store::set_value(
        ctx.store,
        "Company",
        "_C",
        &[
            ("round_off_account", json!("Pembulatan - C")),
            ("round_off_cost_center", json!("Utama - C")),
        ],
    )?;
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
    };
}

fn line(account: &str, debit: &str, credit: &str) -> Posting {
    GlEntry {
        posting_date: NaiveDate::from_ymd_opt(2026, 6, 15),
        company: Some("_C".into()),
        account: Some(account.into()),
        voucher_type: Some("ToDo".into()),
        voucher_no: Some("V1".into()),
        cost_center: (account == "Penjualan - C").then(|| "Utama - C".into()),
        party_type: (account == "Piutang - C").then(|| "Customer".into()),
        party: (account == "Piutang - C").then(|| "Budi".into()),
        debit: dec(debit),
        debit_in_account_currency: dec(debit),
        credit: dec(credit),
        credit_in_account_currency: dec(credit),
        ..GlEntry::default()
    }
    .into()
}

#[test]
fn account_tree_and_rules() -> Result<()> {
    setup!(ctx);
    let cash: Account = document::get(&mut ctx, "Kas - C")?;
    assert_eq!(
        (
            cash.root_type.as_deref(),
            cash.report_type.as_deref(),
            cash.account_currency.as_deref()
        ),
        (Some("Asset"), Some("Balance Sheet"), Some("IDR"))
    );
    let sales: Account = document::get(&mut ctx, "Penjualan - C")?;
    assert_eq!(sales.report_type.as_deref(), Some("Profit and Loss"));

    ctx.flags.ignore_mandatory = true;
    let bad = insert::<Account>(&mut ctx, json!({"account_name": "X", "company": "_C"}));
    assert_eq!(message(bad), "The root account X - C must be a group");
    let bad = insert::<Account>(
        &mut ctx,
        json!({"account_name": "X", "company": "_C", "parent_account": "Kas - C"}),
    );
    assert_eq!(
        message(bad),
        "Account X - C: Parent account Kas - C can not be a ledger"
    );
    let numbered: Account = insert(
        &mut ctx,
        json!({"account_name": "Bank", "account_number": "1100", "company": "_C", "parent_account": "Aset - C"}),
    )?;
    assert_eq!(numbered.base.name, "1100 - Bank - C");
    let bad = insert::<Account>(
        &mut ctx,
        json!({"account_name": "Bank 2", "account_number": "1100", "company": "_C", "parent_account": "Aset - C"}),
    );
    assert_eq!(
        message(bad),
        "Account Number 1100 already used in account 1100 - Bank - C"
    );

    // Akar tidak bisa diubah; grup berisi anak tidak bisa jadi ledger.
    let mut root: Account = document::get(&mut ctx, "Aset - C")?;
    root.include_in_gross = true;
    assert_eq!(
        message(document::save(&mut ctx, &mut root)),
        "Root cannot be edited."
    );

    let bad = insert::<CostCenter>(&mut ctx, json!({"cost_center_name": "Y", "company": "_C"}));
    assert_eq!(message(bad), "Please enter parent cost center");
    Ok(())
}

#[test]
fn fiscal_year_and_accounting_period() -> Result<()> {
    setup!(ctx);
    let date = NaiveDate::from_ymd_opt(2026, 3, 1).expect("tanggal");
    assert_eq!(get_fiscal_year(&mut ctx, date, Some("_C"))?.0, "2026");
    let early = NaiveDate::from_ymd_opt(2025, 3, 1).expect("tanggal");
    assert_eq!(
        message(get_fiscal_year(&mut ctx, early, Some("_C"))),
        "Date 01-03-2025 is not in any active Fiscal Year for _C"
    );
    let year = |name: &str, from: &str, to: &str| json!({"year": name, "year_start_date": from, "year_end_date": to});
    let short = insert::<FiscalYear>(&mut ctx, year("2027", "2027-01-01", "2027-06-30"));
    assert_eq!(
        message(short),
        "Fiscal Year End Date should be one year after Fiscal Year Start Date"
    );
    let overlap = insert::<FiscalYear>(&mut ctx, year("2026B", "2026-07-01", "2027-06-30"));
    assert!(message(overlap).contains("overlapping with 2026"));

    let period = |name: &str, from: &str, to: &str| {
        json!({"period_name": name, "company": "_C", "start_date": from, "end_date": to,
            "closed_documents": [{"document_type": "ToDo", "closed": 1}]})
    };
    let june: AccountingPeriod = insert(&mut ctx, period("Juni", "2026-06-01", "2026-06-30"))?;
    assert_eq!(june.base.name, "Juni - C");
    let other = insert::<AccountingPeriod>(&mut ctx, period("Juni 2", "2026-06-15", "2026-07-15"));
    assert_eq!(message(other), "Accounting Period overlaps with Juni - C");

    let lines = vec![line("Kas - C", "10", "0"), line("Penjualan - C", "0", "10")];
    let closed = make_gl_entries(&mut ctx, lines, PostingOptions::default());
    assert!(message(closed).contains("closed Accounting Period Juni - C"));
    Ok(())
}

#[test]
fn posting_merges_rounds_and_reverses() -> Result<()> {
    setup!(ctx);
    let lines = vec![
        line("Piutang - C", "60.004", "0"),
        line("Piutang - C", "40", "0"),
        line("Penjualan - C", "0", "100"),
        // nilai negatif dibalik ke sisi lawan
        line("Penjualan - C", "0", "0"),
        line("Kas - C", "-0.004", "0"),
    ];
    make_gl_entries(&mut ctx, lines, PostingOptions::default())?;
    let gl = rows(&mut ctx, "GL Entry", "V1")?;
    let summary: Vec<(&str, Decimal, Decimal)> = gl
        .iter()
        .map(|r| (text(r, "account"), number(r, "debit"), number(r, "credit")))
        .collect();
    assert_eq!(
        summary,
        [
            ("Piutang - C", dec("100"), dec("0")),
            ("Penjualan - C", dec("0"), dec("100")),
        ]
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
    );
    assert!(
        gl.iter()
            .all(|r| number(r, "docstatus") == dec("1") && text(r, "fiscal_year") == "2026")
    );
    let ple = rows(&mut ctx, "Payment Ledger Entry", "V1")?;
    assert_eq!(ple.len(), 1);
    assert_eq!(number(&ple[0], "amount"), dec("100"));
    assert_eq!(text(&ple[0], "account_type"), "Receivable");
    assert_eq!(text(&ple[0], "against_voucher_no"), "V1");

    reverse_gl_entries(&mut ctx, "ToDo", "V1", PostingOptions::default())?;
    let gl = rows(&mut ctx, "GL Entry", "V1")?;
    assert_eq!(gl.len(), 4);
    assert!(gl.iter().all(|r| number(r, "is_cancelled") == dec("1")));
    let balance: Decimal = gl.iter().map(|r| number(r, "debit") - number(r, "credit")).sum();
    assert_eq!(balance, Decimal::ZERO);
    let ple = rows(&mut ctx, "Payment Ledger Entry", "V1")?;
    assert_eq!(ple.len(), 2);
    assert!(ple.iter().all(|r| number(r, "delinked") == dec("1")));
    assert_eq!(
        ple.iter().map(|r| number(r, "amount")).sum::<Decimal>(),
        Decimal::ZERO
    );
    Ok(())
}

#[test]
fn round_off_and_errors() -> Result<()> {
    setup!(ctx);
    let post = |ctx: &mut Ctx<'_>, lines| make_gl_entries(ctx, lines, PostingOptions::default());
    post(
        &mut ctx,
        vec![line("Kas - C", "100.01", "0"), line("Penjualan - C", "0", "100")],
    )?;
    let gl = rows(&mut ctx, "GL Entry", "V1")?;
    let round_off = gl
        .iter()
        .find(|r| text(r, "account") == "Pembulatan - C")
        .expect("baris round off");
    assert_eq!(number(round_off, "credit"), dec("0.01"));
    assert_eq!(text(round_off, "cost_center"), "Utama - C");

    let big = vec![line("Kas - C", "101", "0"), line("Penjualan - C", "0", "100")];
    assert!(message(post(&mut ctx, big)).starts_with("Debit and Credit not equal for ToDo #V1"));
    let single = vec![line("Kas - C", "1", "0")];
    assert!(message(post(&mut ctx, single)).starts_with("Incorrect number of General Ledger Entries"));
    let group = vec![line("Aset - C", "1", "0"), line("Penjualan - C", "0", "1")];
    assert!(message(post(&mut ctx, group)).contains("is a Group Account"));
    let mut no_party = vec![line("Piutang - C", "1", "0"), line("Penjualan - C", "0", "1")];
    no_party[0].entry.party = None;
    assert!(message(post(&mut ctx, no_party)).contains("Customer is required"));
    let mut no_center = vec![line("Kas - C", "1", "0"), line("Penjualan - C", "0", "1")];
    no_center[1].entry.cost_center = None;
    assert!(message(post(&mut ctx, no_center)).contains("Cost Center is required"));
    // Transaksi gagal tidak meninggalkan entri.
    assert_eq!(rows(&mut ctx, "GL Entry", "V1")?.len(), 3);

    store::set_value(
        ctx.store,
        "Company",
        "_C",
        &[("accounts_frozen_till_date", json!("2026-06-30"))],
    )?;
    let frozen = vec![line("Kas - C", "1", "0"), line("Penjualan - C", "0", "1")];
    assert!(message(post(&mut ctx, frozen)).contains("before 30-06-2026"));

    let account: Result<()> = document::delete::<Account>(&mut ctx, "Kas - C");
    assert_eq!(
        message(account),
        "Account with existing transaction can not be deleted"
    );
    Ok(())
}

#[test]
fn simple_masters() -> Result<()> {
    setup!(ctx);
    insert::<FinanceBook>(&mut ctx, json!({"finance_book_name": "Fiskal"}))?;
    insert::<TaxCategory>(&mut ctx, json!({"title": "PPN"}))?;
    insert::<ShareType>(&mut ctx, json!({"title": "Biasa"}))?;
    insert::<BankAccountType>(&mut ctx, json!({"account_type": "Giro"}))?;
    insert::<BankAccountSubtype>(&mut ctx, json!({"account_subtype": "Bisnis"}))?;
    let term: PaymentTerm = insert(&mut ctx, json!({"payment_term_name": "N30", "credit_days": 30}))?;
    assert_eq!(term.base.name, "N30");

    let mode = |name: &str, account: &str| {
        json!({"mode_of_payment": name, "enabled": 1,
            "accounts": [{"company": "_C", "default_account": account}]})
    };
    insert::<ModeOfPayment>(&mut ctx, mode("Tunai", "Kas - C"))?;
    let bad = insert::<ModeOfPayment>(&mut ctx, mode("Jual", "Penjualan - C"));
    assert!(message(bad).contains("must be a ledger account of type Bank, Cash or Receivable"));

    let months = |share: f64| json!({"distribution_id": "D", "percentages": [{"month": "January", "percentage_allocation": share}]});
    assert_eq!(
        message(insert::<MonthlyDistribution>(&mut ctx, months(99.0))),
        "Percentage Allocation should be equal to 100% (99%)"
    );
    insert::<MonthlyDistribution>(&mut ctx, months(100.0))?;

    let row =
        |days: i64, share: f64| json!({"payment_term": "N30", "credit_days": days, "invoice_portion": share});
    let template = |rows: Value| json!({"template_name": "T", "terms": rows});
    assert_eq!(
        message(insert::<PaymentTermsTemplate>(
            &mut ctx,
            template(json!([row(30, 50.0)]))
        )),
        "Combined invoice portion must equal 100%"
    );
    let same = template(json!([row(30, 50.0), row(30, 50.0)]));
    assert!(message(insert::<PaymentTermsTemplate>(&mut ctx, same)).contains("possibly a duplicate"));
    insert::<PaymentTermsTemplate>(&mut ctx, template(json!([row(30, 50.0), row(60, 50.0)])))?;

    ctx.flags.ignore_links = true; // Customer/Supplier belum diport
    let link = |a: &str, b: &str| json!({"primary_role": "Customer", "primary_party": a, "secondary_role": "Supplier", "secondary_party": b});
    let mut first: PartyLink = insert(&mut ctx, link("Budi", "PT Budi"))?;
    document::save(&mut ctx, &mut first)?;
    let twice = insert::<PartyLink>(&mut ctx, link("Budi", "PT Budi"));
    assert!(message(twice).contains("is already linked with"));
    Ok(())
}

#[test]
fn tax_and_shipping_masters() -> Result<()> {
    setup!(ctx);
    for (name, parent, kind, group) in [("PPN", "Aset - C", "Tax", 0), ("Bank BCA", "Aset - C", "Bank", 0)] {
        insert::<Account>(
            &mut ctx,
            json!({"account_name": name, "company": "_C", "parent_account": parent, "account_type": kind,
                "is_group": group}),
        )?;
    }
    let item_tax = |rows: Value| json!({"title": "PPN 11", "company": "_C", "taxes": rows});
    let ppn = json!({"tax_type": "PPN - C", "tax_rate": 11, "not_applicable": 1});
    let template: ItemTaxTemplate = insert(&mut ctx, item_tax(json!([ppn])))?;
    assert_eq!(template.base.name, "PPN 11 - C");
    assert_eq!(template.taxes[0].tax_rate, Decimal::ZERO);
    let twice = insert::<ItemTaxTemplate>(&mut ctx, item_tax(json!([ppn, ppn])));
    assert_eq!(message(twice), "PPN - C entered twice in Item Tax");

    let sales =
        |title: &str, rows: Value| json!({"title": title, "company": "_C", "is_default": 1, "taxes": rows});
    let row = |charge: &str, account: &str| json!({"charge_type": charge, "account_head": account, "description": "PPN", "rate": 11});
    let a: SalesTaxesAndChargesTemplate =
        insert(&mut ctx, sales("A", json!([row("On Net Total", "PPN - C")])))?;
    insert::<SalesTaxesAndChargesTemplate>(&mut ctx, sales("B", json!([row("Actual", "PPN - C")])))?;
    let a: SalesTaxesAndChargesTemplate = document::get(&mut ctx, &a.base.name)?;
    assert!(!a.is_default);
    for (rows, expected) in [
        (
            json!([row("On Previous Row Total", "PPN - C")]),
            "Cannot select charge type as",
        ),
        (
            json!([row("On Net Total", "Piutang - C")]),
            "is a Receivable account",
        ),
        (
            json!([row("On Net Total", "Aset - C")]),
            "You selected the account group",
        ),
    ] {
        let bad = insert::<SalesTaxesAndChargesTemplate>(&mut ctx, sales("X", rows));
        assert!(message(bad).contains(expected), "{expected}");
    }

    let rule = |from: &str, to: &str| {
        json!({"tax_type": "Sales", "sales_tax_template": "A - C", "company": "_C", "priority": 1,
            "from_date": from, "to_date": to})
    };
    insert::<TaxRule>(&mut ctx, rule("2026-01-01", "2026-06-30"))?;
    let conflict = insert::<TaxRule>(&mut ctx, rule("2026-06-01", "2026-12-31"));
    assert!(message(conflict).starts_with("Tax Rule Conflicts with"));
    insert::<TaxRule>(&mut ctx, rule("2026-07-01", "2026-12-31"))?;

    let shipping = |label: &str, conditions: Value| {
        json!({"label": label, "company": "_C", "account": "PPN - C", "cost_center": "Utama - C",
            "shipping_rule_type": "Selling", "calculate_based_on": "Net Total", "conditions": conditions})
    };
    let c = |from: i64, to: i64, amount: i64| json!({"from_value": from, "to_value": to, "shipping_amount": amount});
    let good: ShippingRule = insert(&mut ctx, shipping("Kurir", json!([c(0, 100, 10), c(101, 0, 5)])))?;
    assert_eq!(good.amount_for(dec("50")), dec("10"));
    assert_eq!(good.amount_for(dec("500")), dec("5"));
    let bad = insert::<ShippingRule>(&mut ctx, shipping("B", json!([c(0, 100, 1), c(50, 200, 2)])));
    assert!(message(bad).starts_with("Overlapping conditions"));
    let bad = insert::<ShippingRule>(&mut ctx, shipping("C", json!([c(9, 3, 1)])));
    assert_eq!(message(bad), "From value must be less than to value in row 1");

    // Rekening bank dan saldo penutupan
    let company_account = |name: &str| {
        json!({"account_name": name, "bank": "BCA", "is_company_account": 1, "company": "_C",
            "account": "Bank BCA - C", "is_default": 1})
    };
    ctx.flags.ignore_links = true; // Bank tidak diperlukan untuk uji ini
    let bank: BankAccount = insert(&mut ctx, company_account("Operasional"))?;
    assert_eq!(bank.base.name, "Operasional - BCA");
    let used = insert::<BankAccount>(&mut ctx, company_account("Cadangan"));
    assert!(message(used).contains("is already used by Operasional - BCA"));
    let balance =
        |amount: i64| json!({"bank_account": "Operasional - BCA", "date": "2026-12-01", "balance": amount});
    insert::<BankAccountBalance>(&mut ctx, balance(100))?;
    let again = insert::<BankAccountBalance>(&mut ctx, balance(200));
    assert!(message(again).starts_with("A closing balance already exists"));
    document::delete::<BankAccount>(&mut ctx, "Operasional - BCA")?;
    assert!(ctx.store.find("Bank Account Balance", &[])?.is_empty());
    Ok(())
}

#[test]
fn other_masters() -> Result<()> {
    setup!(ctx);
    ctx.flags.ignore_links = true; // Language, Item, Customer, Share Type tidak diperlukan
    let plan = |count: i64| {
        json!({"plan_name": format!("P{count}"), "currency": "IDR", "item": "X", "price_determination": "Fixed Rate",
            "cost": 10, "billing_interval": "Month", "billing_interval_count": count})
    };
    insert::<SubscriptionPlan>(&mut ctx, plan(1))?;
    assert_eq!(
        message(insert::<SubscriptionPlan>(&mut ctx, plan(0))),
        "Billing Interval Count cannot be less than 1"
    );

    let dunning = |name: &str| {
        json!({"dunning_type": name, "company": "_C", "is_default": 1, "income_account": "Penjualan - C",
            "dunning_letter_text": [{"language": "id", "is_default_language": 1}]})
    };
    let first: DunningType = insert(&mut ctx, dunning("Satu"))?;
    assert_eq!(first.base.name, "Satu - C");
    insert::<DunningType>(&mut ctx, dunning("Dua"))?;
    assert!(!document::get::<DunningType>(&mut ctx, "Satu - C")?.is_default);

    let entry = |row: Value| {
        json!({"template_title": "Gaji", "voucher_type": "Journal Entry", "company": "_C",
            "naming_series": "ACC-JV-", "accounts": [row]})
    };
    let bad = insert::<JournalEntryTemplate>(
        &mut ctx,
        entry(json!({"account": "Kas - C", "party_type": "Customer"})),
    );
    assert!(message(bad).contains("Party Type is only allowed"));
    insert::<JournalEntryTemplate>(&mut ctx, entry(json!({"account": "Kas - C"})))?;

    let coupon: CouponCode = insert(
        &mut ctx,
        json!({"coupon_name": " Diskon 2026 Akhir ", "coupon_type": "Promotional"}),
    )?;
    assert_eq!(coupon.base.name, "Diskon 2026 Akhir");
    assert_eq!(coupon.coupon_code.as_deref(), Some("DISKONAK"));
    let gift = insert::<CouponCode>(
        &mut ctx,
        json!({"coupon_name": "Hadiah", "coupon_type": "Gift Card"}),
    );
    assert_eq!(message(gift), "Please select the customer.");

    let holder = insert::<Shareholder>(
        &mut ctx,
        json!({"title": "A", "company": "_C", "share_balance": [{"share_type": "Biasa", "from_no": 1,
            "to_no": 10, "no_of_shares": 10, "rate": 5, "amount": 0}]}),
    );
    assert_eq!(
        message(holder),
        "Share balances can only be changed through Share Transfer"
    );
    Ok(())
}

#[test]
fn accounts_settings_validation() -> Result<()> {
    setup!(ctx);
    // setiap percobaan memuat ulang dokumen: simpan yang gagal meninggalkan `modified` baru di objek
    let save = |ctx: &mut Ctx<'_>, stale: i64, queue: i64, both: bool| -> Result<()> {
        let mut settings: AccountsSettings = frappe_core::single::get_doc(ctx)?;
        settings.allow_stale = false;
        settings.stale_days = stale;
        settings.auto_reconciliation_job_trigger = 15;
        settings.reconciliation_queue_size = queue;
        settings.add_taxes_from_item_tax_template = true; // bawaan JSON-nya sudah 1
        settings.add_taxes_from_taxes_and_charges_template = both;
        settings.enable_common_party_accounting = true;
        document::save(ctx, &mut settings)
    };
    assert_eq!(
        message(save(&mut ctx, 0, 10, false)),
        "Stale Days should start from 1."
    );
    assert_eq!(
        message(save(&mut ctx, 1, 2, false)),
        "Queue Size should be between 5 and 100"
    );
    assert!(message(save(&mut ctx, 1, 10, true)).starts_with("You cannot enable both"));
    save(&mut ctx, 1, 10, false)?;
    assert_eq!(
        frappe_core::defaults::get_default(&mut ctx, "enable_common_party_accounting", "__default")?
            .as_deref(),
        Some("1")
    );
    Ok(())
}

#[test]
fn withholding_loyalty_and_dimension_filter() -> Result<()> {
    setup!(ctx);
    ctx.flags.ignore_links = true;
    let category = |name: &str, rates: Value, accounts: Value| {
        json!({"name": name, "category_name": name, "tax_deduction_basis": "Net Total", "rates": rates,
            "accounts": accounts})
    };
    let rate = |from: &str, to: &str, single: i64, cumulative: i64| {
        json!({"from_date": from, "to_date": to, "tax_withholding_rate": 2, "single_threshold": single,
            "cumulative_threshold": cumulative})
    };
    let account = json!([{"company": "_C", "account": "Kas - C"}]);
    for (rates, accounts, expected) in [
        (
            json!([
                rate("2026-01-01", "2026-06-30", 0, 0),
                rate("2026-06-01", "2026-12-31", 0, 0)
            ]),
            account.clone(),
            "Row #2: Dates overlapping with other row in group Default",
        ),
        (
            json!([rate("2026-01-01", "2026-12-31", 100, 50)]),
            account.clone(),
            "Row #1: Cumulative threshold cannot be less than Single Transaction threshold",
        ),
        (
            json!([rate("2026-01-01", "2026-12-31", 0, 0)]),
            json!([{"company": "_C", "account": "Kas - C"}, {"company": "_C", "account": "Piutang - C"}]),
            "Company _C added multiple times",
        ),
    ] {
        let bad = insert::<TaxWithholdingCategory>(&mut ctx, category("PPh", rates, accounts));
        assert_eq!(message(bad), expected);
    }
    insert::<TaxWithholdingCategory>(
        &mut ctx,
        category("PPh 23", json!([rate("2026-01-01", "2026-12-31", 0, 0)]), account),
    )?;

    let program = |name: &str, lowest: i64| {
        json!({"loyalty_program_name": name, "from_date": "2026-01-01",
            "collection_rules": [{"tier_name": "A", "min_spent": lowest, "collection_factor": 1}]})
    };
    let bad = insert::<LoyaltyProgram>(&mut ctx, program("P", 10));
    assert!(message(bad).starts_with("The lowest tier must have"));
    insert::<LoyaltyProgram>(&mut ctx, program("Q", 0))?;

    let filter = |account: &str| {
        json!({"accounting_dimension": "Cost Center", "company": "_C", "apply_restriction_on_values": 0,
            "accounts": [{"applicable_on_account": account}]})
    };
    let group = insert::<AccountingDimensionFilter>(&mut ctx, filter("Aset - C"));
    assert!(message(group).contains("is a group account"));
    let first: AccountingDimensionFilter = insert(&mut ctx, filter("Kas - C"))?;
    assert_eq!(first.fieldname.as_deref(), Some("cost_center"));
    let again = insert::<AccountingDimensionFilter>(&mut ctx, filter("Kas - C"));
    assert!(message(again).contains("already applied"));
    Ok(())
}
