//! Bank Transaction, Bank Clearance, pencocokan voucher, Payment Schedule, dan Dunning atas voucher nyata.

use erp_accounts::bank::{get_payment_entries, unreconcile_transaction, update_clearance_date};
use erp_accounts::bank_reconciliation::{MatchFilter, get_linked_payments, reconcile_vouchers};
use erp_accounts::dunning::create_dunning;
use erp_accounts::{BankClearance, BankTransaction, Dunning, JournalEntry, PaymentEntry, SalesInvoice};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::report;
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
    reg.load_json(erp_party::DOCTYPE_JSON)?
        .load_json(erp_stock::DOCTYPE_JSON)?;
    Ok(reg)
}

fn row(v: Value) -> Result<Row> {
    Ok(serde_json::from_value(v)?)
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    let company = json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR",
        "default_receivable_account": "Piutang - C", "default_income_account": "Penjualan - C",
        "cost_center": "Utama - C", "round_off_account": "Pembulatan - C",
        "round_off_cost_center": "Utama - C", "docstatus": 0});
    ctx.store.insert("Company", row(company)?)?;
    ctx.store.insert(
        "Fiscal Year",
        row(
            json!({"name": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31",
            "disabled": 0, "docstatus": 0}),
        )?,
    )?;
    for (name, kind, report) in [
        ("Piutang", "Receivable", "Balance Sheet"),
        ("Kas", "Cash", "Balance Sheet"),
        ("Bank", "Bank", "Balance Sheet"),
        ("Penjualan", "Income Account", "Profit and Loss"),
        ("Pembulatan", "Round Off", "Profit and Loss"),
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
        "Bank Account",
        row(
            json!({"name": "BA - C", "account_name": "BA", "account": "Bank - C", "company": "_C",
            "is_company_account": 1, "docstatus": 0}),
        )?,
    )?;
    ctx.store.insert(
        "Dunning Type",
        row(
            json!({"name": "DT - C", "dunning_type": "DT", "company": "_C", "dunning_fee": 1000,
            "rate_of_interest": 36.5, "is_default": 1, "income_account": "Penjualan - C",
            "cost_center": "Utama - C", "docstatus": 0}),
        )?,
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
        $ctx.flags.ignore_links = true; // Customer, Item, Bank, Currency tidak dibuat
    };
}

fn day(month: u32, day: u32) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(2026, month, day)
}

fn dec(v: &str) -> Decimal {
    v.parse().expect("angka")
}

fn message<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(e) => e.to_string(),
        Ok(v) => panic!("expected error, got {v:?}"),
    }
}

/// Jurnal penerimaan di akun bank.
fn receipt(ctx: &mut Ctx<'_>, reference: &str, amount: i64) -> Result<String> {
    let mut je: JournalEntry = serde_json::from_value(json!({
    "voucher_type": "Journal Entry", "company": "_C", "naming_series": "ACC-JV-.YYYY.-",
    "posting_date": "2026-12-20", "cheque_no": reference, "cheque_date": "2026-12-20",
    "accounts": [
        {"account": "Bank - C", "debit_in_account_currency": amount, "cost_center": "Utama - C"},
        {"account": "Penjualan - C", "credit_in_account_currency": amount, "cost_center": "Utama - C"},
    ]}))?;
    document::insert(ctx, &mut je)?;
    document::submit(ctx, &mut je)?;
    Ok(je.base.name)
}

fn deposit(ctx: &mut Ctx<'_>, reference: &str, amount: i64) -> Result<String> {
    let mut bt: BankTransaction = serde_json::from_value(json!({
        "naming_series": "ACC-BTN-.YYYY.-", "date": "2026-12-22", "bank_account": "BA - C",
        "company": "_C", "currency": "IDR", "deposit": amount, "reference_number": reference}))?;
    document::insert(ctx, &mut bt)?;
    document::submit(ctx, &mut bt)?;
    Ok(bt.base.name)
}

fn transaction(ctx: &mut Ctx<'_>, name: &str) -> Result<(Decimal, Decimal, String)> {
    let bt: BankTransaction = document::get(ctx, name)?;
    Ok((
        bt.allocated_amount.normalize(),
        bt.unallocated_amount.normalize(),
        bt.status.unwrap_or_default(),
    ))
}

fn cleared(ctx: &mut Ctx<'_>, journal: &str) -> Result<Option<NaiveDate>> {
    let je: JournalEntry = document::get(ctx, journal)?;
    Ok(je.clearance_date)
}

fn matching() -> MatchFilter {
    MatchFilter {
        document_types: vec!["journal_entry".into(), "payment_entry".into()],
        ..MatchFilter::default()
    }
}

fn pick(journal: &str) -> Vec<(String, String)> {
    vec![("Journal Entry".to_string(), journal.to_string())]
}

#[test]
fn reconcile_and_unreconcile() -> Result<()> {
    setup!(ctx);
    let journal = receipt(&mut ctx, "TRX1", 1000)?;
    let bt = deposit(&mut ctx, "TRX1", 1000)?;
    assert_eq!(
        transaction(&mut ctx, &bt)?,
        (dec("0"), dec("1000"), "Unreconciled".into())
    );

    let found = get_linked_payments(&mut ctx, &bt, &matching())?;
    let summary: Vec<(i64, &str, i64)> = found
        .iter()
        .map(|m| (m.rank, m.name.as_str(), m.paid_amount.round() as i64))
        .collect();
    assert_eq!(summary, vec![(3, journal.as_str(), 1000)]);

    reconcile_vouchers(&mut ctx, &bt, &pick(&journal), false)?;
    assert_eq!(
        transaction(&mut ctx, &bt)?,
        (dec("1000"), dec("0"), "Reconciled".into())
    );
    assert_eq!(cleared(&mut ctx, &journal)?, day(12, 22));
    assert!(get_linked_payments(&mut ctx, &bt, &matching())?.is_empty());
    assert_eq!(
        message(reconcile_vouchers(&mut ctx, &bt, &pick(&journal), false)),
        format!("Bank Transaction {bt} is already fully reconciled")
    );

    unreconcile_transaction(&mut ctx, &bt)?;
    assert_eq!(
        transaction(&mut ctx, &bt)?,
        (dec("0"), dec("1000"), "Unreconciled".into())
    );
    assert_eq!(cleared(&mut ctx, &journal)?, None);

    // voucher yang dibatalkan dilepas dari transaksinya
    reconcile_vouchers(&mut ctx, &bt, &pick(&journal), false)?;
    let mut je: JournalEntry = document::get(&mut ctx, &journal)?;
    document::cancel(&mut ctx, &mut je)?;
    assert_eq!(
        transaction(&mut ctx, &bt)?,
        (dec("0"), dec("1000"), "Unreconciled".into())
    );
    Ok(())
}

#[test]
fn partial_allocation() -> Result<()> {
    setup!(ctx);
    let journal = receipt(&mut ctx, "TRX2", 1000)?;
    let first = deposit(&mut ctx, "A", 500)?;
    reconcile_vouchers(&mut ctx, &first, &pick(&journal), false)?;
    assert_eq!(
        transaction(&mut ctx, &first)?,
        (dec("500"), dec("0"), "Reconciled".into())
    );
    assert_eq!(cleared(&mut ctx, &journal)?, None);

    let second = deposit(&mut ctx, "B", 700)?;
    let found = get_linked_payments(&mut ctx, &second, &matching())?;
    assert_eq!(found.first().map(|m| m.paid_amount.round() as i64), Some(500));
    reconcile_vouchers(&mut ctx, &second, &pick(&journal), false)?;
    assert_eq!(
        transaction(&mut ctx, &second)?,
        (dec("500"), dec("200"), "Unreconciled".into())
    );
    assert_eq!(cleared(&mut ctx, &journal)?, day(12, 22));

    let mut bt: BankTransaction = document::get(&mut ctx, &second)?;
    document::cancel(&mut ctx, &mut bt)?;
    assert_eq!(cleared(&mut ctx, &journal)?, None);
    assert_eq!(transaction(&mut ctx, &second)?.2, "Cancelled");
    Ok(())
}

#[test]
fn clearance_and_statement() -> Result<()> {
    setup!(ctx);
    let journal = receipt(&mut ctx, "TRX3", 750)?;
    let filters = row(json!({"company": "_C", "account": "Bank - C", "report_date": "2026-12-31"}))?;
    let out = report::run(&mut ctx, "Bank Reconciliation Statement", &filters)?;
    let amount = |r: &Row, k: &str| r.get(k).and_then(Value::as_f64).unwrap_or(0.0).round() as i64;
    assert_eq!(out.result.first().map(|r| amount(r, "debit")), Some(750));
    // saldo GL 750, belum clearance 750 -> saldo rekening koran 0
    assert_eq!(out.result.last().map(|r| amount(r, "debit")), Some(0));

    let mut tool = BankClearance {
        account: Some("Bank - C".into()),
        from_date: day(12, 1),
        to_date: day(12, 31),
        ..BankClearance::default()
    };
    get_payment_entries(&mut ctx, &mut tool)?;
    assert_eq!(tool.payment_entries.len(), 1);
    assert!(
        tool.payment_entries
            .iter()
            .all(|r| r.amount.as_deref().is_some_and(|a| a.ends_with(" Dr")))
    );
    for entry in &mut tool.payment_entries {
        entry.clearance_date = day(12, 19);
    }
    assert_eq!(
        message(update_clearance_date(&mut ctx, &mut tool)),
        "Row 1: Clearance date cannot be before posting date."
    );
    for entry in &mut tool.payment_entries {
        entry.clearance_date = day(12, 21);
    }
    assert_eq!(update_clearance_date(&mut ctx, &mut tool)?, 1);
    assert_eq!(cleared(&mut ctx, &journal)?, day(12, 21));
    assert!(tool.payment_entries.is_empty());
    let out = report::run(&mut ctx, "Bank Reconciliation Statement", &filters)?;
    assert_eq!(out.result.last().map(|r| amount(r, "debit")), Some(750));
    Ok(())
}

fn invoice(ctx: &mut Ctx<'_>, posting: &str, due: &str, template: Option<&str>) -> Result<SalesInvoice> {
    let mut si: SalesInvoice = serde_json::from_value(
        json!({"company": "_C", "customer": "Budi", "naming_series": "ACC-SINV-.YYYY.-",
        "set_posting_time": 1, "posting_date": posting, "due_date": due, "payment_terms_template": template,
        "selling_price_list": "Standard Selling",
        "items": [{"item_name": "Jasa", "uom": "Nos", "qty": 1, "rate": 100_000}]}),
    )?;
    document::insert(ctx, &mut si)?;
    document::submit(ctx, &mut si)?;
    Ok(si)
}

fn pay(ctx: &mut Ctx<'_>, invoice: &str, amount: i64) -> Result<PaymentEntry> {
    let mut pe: PaymentEntry = serde_json::from_value(
        json!({"payment_type": "Receive", "company": "_C", "party_type": "Customer",
        "party": "Budi", "naming_series": "ACC-PAY-.YYYY.-", "paid_from": "Piutang - C", "paid_to": "Kas - C",
        "paid_amount": amount, "references": [{"reference_doctype": "Sales Invoice",
        "reference_name": invoice, "allocated_amount": amount}]}),
    )?;
    document::insert(ctx, &mut pe)?;
    document::submit(ctx, &mut pe)?;
    Ok(pe)
}

fn dunning_status(ctx: &mut Ctx<'_>, name: &str) -> Result<String> {
    let doc: Dunning = document::get(ctx, name)?;
    Ok(doc.status.unwrap_or_default())
}

#[test]
fn payment_schedule_from_template() -> Result<()> {
    setup!(ctx);
    for (idx, portion, days) in [(1, 30, 0), (2, 70, 30)] {
        ctx.store.insert(
            "Payment Terms Template Detail",
            row(
                json!({"name": format!("term{idx}"), "idx": idx, "parent": "30-70",
                "parenttype": "Payment Terms Template", "parentfield": "terms", "invoice_portion": portion,
                "due_date_based_on": "Day(s) after invoice date", "credit_days": days, "docstatus": 0}),
            )?,
        )?;
    }
    let si = invoice(&mut ctx, "2026-12-01", "2026-12-01", Some("30-70"))?;
    let schedule: Vec<(Option<NaiveDate>, Decimal, Decimal)> = si
        .payment_schedule
        .iter()
        .map(|r| {
            (
                r.due_date,
                r.payment_amount.normalize(),
                r.outstanding.normalize(),
            )
        })
        .collect();
    assert_eq!(
        schedule,
        vec![
            (day(12, 1), dec("30000"), dec("30000")),
            (day(12, 31), dec("70000"), dec("70000")),
        ]
    );
    assert_eq!(si.due_date, day(12, 31));

    // hanya termin pertama yang sudah lewat jatuh tempo
    let dunning = create_dunning(&mut ctx, &si.base.name)?;
    assert_eq!(dunning.overdue_payments.len(), 1);
    assert_eq!(dunning.total_outstanding.normalize(), dec("30000"));

    // AR per termin: pembayaran 40.000 melunasi termin pertama, sisanya mengurangi termin kedua
    let by_terms = json!({"company": "_C", "report_date": "2026-12-22", "age_as_on": "Report Date",
        "based_on_payment_terms": 1, "ageing_based_on": "Due Date"});
    pay(&mut ctx, &si.base.name, 40_000)?;
    assert_eq!(
        receivable(&mut ctx, by_terms)?,
        vec![(day(12, 31), 70_000, 10_000, 60_000)]
    );
    Ok(())
}

/// (jatuh tempo, ditagih, dibayar, sisa) satu baris piutang.
type Term = (Option<NaiveDate>, i64, i64, i64);

/// (due date, invoiced, paid, outstanding) baris Accounts Receivable.
fn receivable(ctx: &mut Ctx<'_>, filters: Value) -> Result<Vec<Term>> {
    let out = report::run(ctx, "Accounts Receivable", &row(filters)?)?;
    let amount = |r: &Row, k: &str| r.get(k).and_then(Value::as_f64).unwrap_or(0.0).round() as i64;
    Ok(out
        .result
        .iter()
        .map(|r| {
            let due = r
                .get("due_date")
                .and_then(Value::as_str)
                .and_then(|d| d.parse().ok());
            (
                due,
                amount(r, "invoiced"),
                amount(r, "paid"),
                amount(r, "outstanding"),
            )
        })
        .collect())
}

#[test]
fn receivable_sales_filters() -> Result<()> {
    setup!(ctx);
    ctx.store.insert(
        "Customer",
        row(
            json!({"name": "Budi", "customer_name": "Budi", "customer_group": "Retail", "territory": "Bali",
            "docstatus": 0}),
        )?,
    )?;
    let si = invoice(&mut ctx, "2026-12-01", "2026-12-31", None)?;
    ctx.store.insert(
        "Sales Team",
        row(
            json!({"name": "team1", "parent": si.base.name, "parenttype": "Sales Invoice",
            "parentfield": "sales_team", "sales_person": "Sari", "docstatus": 1}),
        )?,
    )?;
    let base = |extra: (&str, Value)| {
        let mut filters = json!({"company": "_C", "report_date": "2026-12-22"});
        filters[extra.0] = extra.1;
        filters
    };
    let found = vec![(day(12, 31), 100_000, 0, 100_000)];
    for (key, value) in [
        ("customer_group", "Retail"),
        ("territory", "Bali"),
        ("sales_person", "Sari"),
    ] {
        assert_eq!(receivable(&mut ctx, base((key, json!([value]))))?, found, "{key}");
        assert!(
            receivable(&mut ctx, base((key, json!(["Lain"]))))?.is_empty(),
            "{key}"
        );
    }
    assert!(receivable(&mut ctx, base(("sales_partner", json!(["Mitra"]))))?.is_empty());
    Ok(())
}

#[test]
fn dunning_follows_payment() -> Result<()> {
    setup!(ctx);
    let future = invoice(&mut ctx, "2026-12-01", "2026-12-31", None)?;
    assert_eq!(
        message(create_dunning(&mut ctx, &future.base.name)),
        "There are no overdue payments to include in this Dunning."
    );

    let si = invoice(&mut ctx, "2026-10-01", "2026-10-31", None)?;
    let mut dunning = create_dunning(&mut ctx, &si.base.name)?;
    // 52 hari x 100.000 x 36,5% / 365
    assert_eq!(dunning.total_interest.normalize(), dec("5200"));
    assert_eq!(dunning.dunning_amount.normalize(), dec("6200"));
    assert_eq!(dunning.grand_total.normalize(), dec("106200"));
    document::insert(&mut ctx, &mut dunning)?;
    document::submit(&mut ctx, &mut dunning)?;
    assert_eq!(dunning_status(&mut ctx, &dunning.base.name)?, "Unresolved");
    pay(&mut ctx, &si.base.name, 100_000)?;
    // bunga dan biaya belum dibayar
    assert_eq!(dunning_status(&mut ctx, &dunning.base.name)?, "Unresolved");

    let other = invoice(&mut ctx, "2026-10-01", "2026-10-31", None)?;
    let mut free = create_dunning(&mut ctx, &other.base.name)?;
    free.dunning_type = None;
    free.dunning_fee = Decimal::ZERO;
    free.rate_of_interest = Decimal::ZERO;
    document::insert(&mut ctx, &mut free)?;
    document::submit(&mut ctx, &mut free)?;
    let mut payment = pay(&mut ctx, &other.base.name, 100_000)?;
    assert_eq!(dunning_status(&mut ctx, &free.base.name)?, "Resolved");
    document::cancel(&mut ctx, &mut payment)?;
    assert_eq!(dunning_status(&mut ctx, &free.base.name)?, "Unresolved");
    Ok(())
}

#[test]
fn bank_endpoints_need_permission() -> Result<()> {
    setup!(ctx);
    let journal = receipt(&mut ctx, "TRX9", 1000)?;
    let bt = deposit(&mut ctx, "TRX9", 1000)?;
    let tool = "erpnext.accounts.doctype.bank_reconciliation_tool.bank_reconciliation_tool";
    let transaction_path = "erpnext.accounts.doctype.bank_transaction.bank_transaction";
    let vouchers = json!([{"payment_doctype": "Journal Entry", "payment_name": journal}]);
    let linked = json!({"bank_transaction_name": bt, "document_types": "[\"journal_entry\"]"});
    let reconcile = json!({"bank_transaction_name": bt, "vouchers": vouchers.to_string()});

    ctx.user = "staf@example.com".into();
    let denied = [
        (format!("{tool}.get_linked_payments"), "POST", linked.clone()),
        (format!("{tool}.reconcile_vouchers"), "POST", reconcile.clone()),
        (
            format!("{tool}.get_bank_transactions"),
            "GET",
            json!({"bank_account": "BA - C"}),
        ),
        (
            format!("{tool}.clear_clearing_date"),
            "POST",
            json!({"voucher_type": "Journal Entry", "voucher_name": journal}),
        ),
        (
            format!("{transaction_path}.unreconcile_transaction"),
            "POST",
            json!({"transaction_name": bt}),
        ),
    ];
    for (path, http, args) in denied {
        let result = method::execute(&mut ctx, &path, http, row(args)?);
        assert!(
            matches!(result, Err(Error::PermissionDenied(_))),
            "{path}: {result:?}"
        );
    }

    ctx.user = "Administrator".into();
    let found = method::execute(
        &mut ctx,
        &format!("{tool}.get_linked_payments"),
        "POST",
        row(linked)?,
    )?;
    assert_eq!(found[0]["name"], json!(journal));
    method::execute(
        &mut ctx,
        &format!("{tool}.reconcile_vouchers"),
        "POST",
        row(reconcile)?,
    )?;
    assert_eq!(cleared(&mut ctx, &journal)?, day(12, 22));
    Ok(())
}
