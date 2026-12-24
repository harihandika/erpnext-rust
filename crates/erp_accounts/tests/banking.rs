//! Bank Transaction, Bank Clearance, pencocokan voucher, Payment Schedule, dan Dunning atas voucher nyata.

use erp_accounts::bank::{get_payment_entries, unreconcile_transaction, update_clearance_date};
use erp_accounts::bank_reconciliation::{MatchFilter, get_linked_payments, reconcile_vouchers};
use erp_accounts::dunning::create_dunning;
use erp_accounts::{
    BankClearance, BankTransaction, Dunning, InvoiceDiscounting, JournalEntry, PaymentEntry,
    ProcessPaymentReconciliation, RepostAccountingLedger, RepostPaymentLedger, SalesInvoice,
};
use erp_accounts_core::BankTransactionRule;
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
        .load_json(erp_stock::DOCTYPE_JSON)?
        .load_json(erp_stock_core::DOCTYPE_JSON)?;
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
    for (name, side) in [("Standard Selling", "selling"), ("Standard Buying", "buying")] {
        ctx.store.insert(
            "Price List",
            row(
                json!({"name": name, "price_list_name": name, "enabled": 1, side: 1, "currency": "IDR",
                "docstatus": 0}),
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
    if ctx
        .store
        .find("Customer", &[("name", Value::from("Budi"))])?
        .is_empty()
    {
        ctx.store.insert(
            "Customer",
            row(json!({"name": "Budi", "customer_name": "Budi", "docstatus": 0}))?,
        )?;
    }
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
    ctx.store.insert(
        "Payment Terms Template",
        row(json!({"name": "30-70", "template_name": "30-70", "docstatus": 0}))?,
    )?;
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

const TOOL_PATH: &str = "erpnext.accounts.doctype.bank_reconciliation_tool.bank_reconciliation_tool";

fn call(ctx: &mut Ctx<'_>, path: &str, http: &str, args: Value) -> Result<Value> {
    method::execute(ctx, path, http, row(args)?)
}

fn tool(ctx: &mut Ctx<'_>, name: &str, args: Value) -> Result<Value> {
    call(ctx, &format!("{TOOL_PATH}.{name}"), "POST", args)
}

/// Rekening bank kedua dengan akun GL sendiri.
fn second_bank(ctx: &mut Ctx<'_>) -> Result<()> {
    ctx.store.insert(
        "Account",
        row(
            json!({"name": "Giro - C", "account_name": "Giro", "company": "_C", "is_group": 0,
            "report_type": "Balance Sheet", "account_type": "Bank", "account_currency": "IDR", "docstatus": 0,
            "lft": 0, "rgt": 0}),
        )?,
    )?;
    ctx.store.insert(
        "Bank Account",
        row(
            json!({"name": "BB - C", "account_name": "BB", "account": "Giro - C", "company": "_C",
            "is_company_account": 1, "docstatus": 0}),
        )?,
    )
}

fn movement(ctx: &mut Ctx<'_>, account: &str, side: &str, reference: &str, amount: i64) -> Result<String> {
    let mut value = json!({
        "naming_series": "ACC-BTN-.YYYY.-", "date": "2026-12-22", "bank_account": account,
        "company": "_C", "currency": "IDR", "reference_number": reference});
    value[side] = json!(amount);
    let mut bt: BankTransaction = serde_json::from_value(value)?;
    document::insert(ctx, &mut bt)?;
    document::submit(ctx, &mut bt)?;
    Ok(bt.base.name)
}

fn status(ctx: &mut Ctx<'_>, name: &str) -> Result<String> {
    Ok(transaction(ctx, name)?.2)
}

fn balance(ctx: &mut Ctx<'_>, account: &str) -> Result<i64> {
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
    let total: f64 = rows
        .iter()
        .map(|r| number(r.get("debit")) - number(r.get("credit")))
        .sum();
    #[allow(clippy::cast_possible_truncation)]
    Ok(total.round() as i64)
}

#[test]
fn internal_transfer_reconciles_both_sides() -> Result<()> {
    setup!(ctx);
    second_bank(&mut ctx)?;
    let out = movement(&mut ctx, "BA - C", "withdrawal", "TRF1", 700)?;
    let into = movement(&mut ctx, "BB - C", "deposit", "TRF1", 700)?;
    let found = call(
        &mut ctx,
        &format!("{TOOL_PATH}.search_for_transfer_transaction"),
        "GET",
        json!({"transaction_id": out}),
    )?;
    assert_eq!(found["name"], json!(into));
    assert_eq!(found["account"], json!("Giro - C"));

    let made = tool(
        &mut ctx,
        "create_internal_transfer",
        json!({"bank_transaction_name": out, "posting_date": "2026-12-22", "reference_date": "2026-12-22",
            "reference_no": "TRF1", "paid_to": "Giro - C", "mirror_transaction_name": into}),
    )?;
    let payment = made["payment_entry"]["name"].as_str().unwrap_or("").to_string();
    assert_eq!(made["payment_entry"]["payment_type"], json!("Internal Transfer"));
    assert_eq!(status(&mut ctx, &out)?, "Reconciled");
    assert_eq!(status(&mut ctx, &into)?, "Reconciled");
    assert_eq!(balance(&mut ctx, "Giro - C")?, 700);
    assert_eq!(balance(&mut ctx, "Bank - C")?, -700);

    // Bank Clearance Summary akun asal
    let filters = row(json!({"account": "Bank - C", "from_date": "2026-01-01", "to_date": "2026-12-31"}))?;
    let summary = report::run(&mut ctx, "Bank Clearance Summary", &filters)?;
    assert_eq!(summary.result.len(), 1);
    assert_eq!(summary.result[0]["payment_entry"], json!(payment));
    assert_eq!(summary.result[0]["amount"].as_f64(), Some(-700.0));
    assert_eq!(summary.result[0]["clearance_date"], json!("2026-12-22"));
    let filters = row(json!({"account": "Penjualan - C"}))?;
    assert!(
        message(report::run(&mut ctx, "Bank Clearance Summary", &filters)).contains("Bank or Cash account")
    );

    // metode dokumen: tabel Bank Clearance, lalu lepas voucher dari transaksinya
    let clearance = json!({"account": "Giro - C", "from_date": "2026-01-01", "to_date": "2026-12-31",
        "include_reconciled_entries": 1});
    let doc = call(
        &mut ctx,
        "erpnext.accounts.doctype.bank_clearance.bank_clearance.get_payment_entries",
        "POST",
        json!({"docs": clearance.to_string()}),
    )?;
    assert_eq!(doc["payment_entries"][0]["payment_entry"], json!(payment));
    let removed = call(
        &mut ctx,
        "erpnext.accounts.doctype.bank_transaction.bank_transaction.remove_payment_entries",
        "POST",
        json!({"docs": {"name": into}}),
    )?;
    assert_eq!(removed["status"], json!("Unreconciled"));
    Ok(())
}

#[test]
fn bulk_entries_and_auto_reconcile() -> Result<()> {
    setup!(ctx);
    let fee = movement(&mut ctx, "BA - C", "withdrawal", "ADM", 25)?;
    let interest = movement(&mut ctx, "BA - C", "deposit", "BUNGA", 40)?;
    let made = tool(
        &mut ctx,
        "create_bulk_bank_entry_and_reconcile",
        json!({"bank_transactions": [fee, interest], "account": "Penjualan - C"}),
    )?;
    assert_eq!(made[0]["journal_entry"]["voucher_type"], json!("Bank Entry"));
    assert_eq!(status(&mut ctx, &fee)?, "Reconciled");
    assert_eq!(status(&mut ctx, &interest)?, "Reconciled");
    assert_eq!(balance(&mut ctx, "Bank - C")?, 15);

    ctx.store.insert(
        "Customer",
        row(json!({"name": "Toko", "customer_name": "Toko", "docstatus": 0}))?,
    )?;
    let paid = movement(&mut ctx, "BA - C", "deposit", "BYR", 900)?;
    let made = tool(
        &mut ctx,
        "create_bulk_payment_entry_and_reconcile",
        json!({"bank_transaction_names": [paid], "party_type": "Customer", "party": "Toko",
            "account": "Piutang - C"}),
    )?;
    assert_eq!(made[0]["payment_entry"]["payment_type"], json!("Receive"));
    assert_eq!(status(&mut ctx, &paid)?, "Reconciled");
    assert_eq!(balance(&mut ctx, "Piutang - C")?, -900);

    let journal = receipt(&mut ctx, "AUTO", 300)?;
    let waiting = movement(&mut ctx, "BA - C", "deposit", "AUTO", 300)?;
    let result = tool(
        &mut ctx,
        "auto_reconcile_vouchers",
        json!({"bank_account": "BA - C"}),
    )?;
    assert_eq!(result, json!({"reconciled": 1, "partially_reconciled": 0}));
    assert_eq!(status(&mut ctx, &waiting)?, "Reconciled");
    assert_eq!(cleared(&mut ctx, &journal)?, day(12, 22));
    Ok(())
}

#[test]
fn bulk_and_document_endpoints_need_permission() -> Result<()> {
    setup!(ctx);
    let bt = movement(&mut ctx, "BA - C", "withdrawal", "X", 10)?;
    ctx.user = "staf@example.com".into();
    let clearance = json!({"account": "Bank - C", "from_date": "2026-01-01", "to_date": "2026-12-31"});
    let denied = [
        (
            "create_internal_transfer",
            json!({"bank_transaction_name": bt, "paid_to": "Kas - C"}),
        ),
        (
            "create_bulk_bank_entry_and_reconcile",
            json!({"bank_transactions": [bt], "account": "Penjualan - C"}),
        ),
        ("auto_reconcile_vouchers", json!({"bank_account": "BA - C"})),
    ];
    for (name, args) in denied {
        let result = tool(&mut ctx, name, args);
        assert!(
            matches!(result, Err(Error::PermissionDenied(_))),
            "{name}: {result:?}"
        );
    }
    for (path, args) in [
        (
            "erpnext.accounts.doctype.bank_clearance.bank_clearance.get_payment_entries",
            json!({"docs": clearance}),
        ),
        (
            "erpnext.accounts.doctype.bank_transaction.bank_transaction.remove_payment_entries",
            json!({"docs": {"name": bt}}),
        ),
        (
            "erpnext.accounts.doctype.dunning.dunning.get_dunning_letter_text",
            json!({"docs": {"dunning_type": "DT - C"}}),
        ),
    ] {
        let result = call(&mut ctx, path, "POST", args);
        assert!(
            matches!(result, Err(Error::PermissionDenied(_))),
            "{path}: {result:?}"
        );
    }
    Ok(())
}

#[test]
fn dunning_letter_text_endpoint() -> Result<()> {
    setup!(ctx);
    ctx.store.insert(
        "Dunning Letter Text",
        row(
            json!({"name": "DLT1", "parent": "DT - C", "parenttype": "Dunning Type",
            "parentfield": "dunning_letter_text", "idx": 1, "language": "id", "is_default_language": 1,
            "body_text": "Harap segera membayar", "closing_text": "Salam {{ name }}", "docstatus": 0}),
        )?,
    )?;
    let doc = call(
        &mut ctx,
        "erpnext.accounts.doctype.dunning.dunning.get_dunning_letter_text",
        "POST",
        json!({"docs": {"dunning_type": "DT - C"}}),
    )?;
    assert_eq!(doc["body_text"], json!("Harap segera membayar"));
    assert_eq!(doc["language"], json!("id"));
    // template Jinja belum dirender
    assert!(doc.get("closing_text").is_none_or(Value::is_null));
    Ok(())
}

#[test]
fn closed_accounting_period_blocks_documents() -> Result<()> {
    setup!(ctx);
    let mut period: erp_accounts_core::AccountingPeriod = serde_json::from_value(json!({
        "period_name": "Desember", "company": "_C", "start_date": "2026-12-01", "end_date": "2026-12-22"}))?;
    document::insert(&mut ctx, &mut period)?;
    assert!(
        period
            .closed_documents
            .iter()
            .any(|d| d.document_type.as_deref() == Some("Journal Entry") && d.closed)
    );
    let offered = call(
        &mut ctx,
        "erpnext.accounts.doctype.accounting_period.accounting_period.get_doctypes_for_closing",
        "POST",
        json!({}),
    )?;
    assert_eq!(offered[0]["document_type"], json!("Sales Invoice"));
    assert!(
        message(receipt(&mut ctx, "TUTUP", 100))
            .contains("You cannot create a Journal Entry within the closed Accounting Period Desember - C")
    );
    Ok(())
}

#[test]
fn payment_reconciliation_allocates_unused_payment() -> Result<()> {
    setup!(ctx);
    ctx.store.insert(
        "Customer",
        row(json!({"name": "Budi", "customer_name": "Budi", "docstatus": 0}))?,
    )?;
    let first = invoice(&mut ctx, "2026-12-01", "2026-12-31", None)?;
    let second = invoice(&mut ctx, "2026-12-02", "2026-12-31", None)?;
    let paid = movement(&mut ctx, "BA - C", "deposit", "MUKA", 150_000)?;
    let made = tool(
        &mut ctx,
        "create_bulk_payment_entry_and_reconcile",
        json!({"bank_transaction_names": [paid], "party_type": "Customer", "party": "Budi",
            "account": "Piutang - C"}),
    )?;
    let payment = made[0]["payment_entry"]["name"]
        .as_str()
        .unwrap_or("")
        .to_string();

    let path = "erpnext.accounts.doctype.payment_reconciliation.payment_reconciliation";
    let step = |ctx: &mut Ctx<'_>, name: &str, doc: &Value| {
        call(ctx, &format!("{path}.{name}"), "POST", json!({"docs": doc}))
    };
    let filters = json!({"company": "_C", "party_type": "Customer", "party": "Budi",
        "receivable_payable_account": "Piutang - C"});
    let doc = step(&mut ctx, "get_unreconciled_entries", &filters)?;
    assert_eq!(doc["payments"][0]["reference_name"], json!(payment));
    assert_eq!(doc["invoices"].as_array().map(Vec::len), Some(2));
    let doc = step(&mut ctx, "allocate_entries", &doc)?;
    assert_eq!(doc["allocation"].as_array().map(Vec::len), Some(2));
    let after = step(&mut ctx, "reconcile", &doc)?;
    // 150.000 melunasi faktur pertama dan separuh faktur kedua
    assert_eq!(after["payments"].as_array().map(Vec::len), Some(0));
    assert_eq!(after["invoices"].as_array().map(Vec::len), Some(1));
    assert_eq!(outstanding(&mut ctx, &first.base.name)?, 0);
    assert_eq!(outstanding(&mut ctx, &second.base.name)?, 50_000);
    assert!(
        message(step(&mut ctx, "reconcile", &doc)).contains("modified after you pulled it"),
        "alokasi lama ditolak"
    );

    // membatalkan pembayaran mengembalikan outstanding
    let mut entry: PaymentEntry = document::get(&mut ctx, &payment)?;
    document::cancel(&mut ctx, &mut entry)?;
    assert_eq!(outstanding(&mut ctx, &first.base.name)?, 100_000);
    assert_eq!(outstanding(&mut ctx, &second.base.name)?, 100_000);
    Ok(())
}

fn outstanding(ctx: &mut Ctx<'_>, invoice: &str) -> Result<i64> {
    let si: SalesInvoice = document::get(ctx, invoice)?;
    Ok(si
        .outstanding_amount
        .normalize()
        .to_string()
        .parse()
        .unwrap_or(-1))
}

#[test]
fn ledger_reports_from_invoice_and_payment() -> Result<()> {
    setup!(ctx);
    ctx.store.insert(
        "Customer",
        row(json!({"name": "Budi", "customer_name": "Budi Santoso", "docstatus": 0}))?,
    )?;
    let si = invoice(&mut ctx, "2026-12-01", "2026-12-31", None)?;
    pay(&mut ctx, &si.base.name, 40_000)?;
    let run = |ctx: &mut Ctx<'_>, name: &str, filters: Value| report::run(ctx, name, &row(filters)?);
    let amount = |r: &Row, k: &str| r.get(k).and_then(Value::as_f64).unwrap_or(0.0).round() as i64;

    let out = run(&mut ctx, "Voucher-wise Balance", json!({"company": "_C"}))?;
    assert!(out.result.is_empty(), "semua voucher seimbang: {:?}", out.result);

    let out = run(&mut ctx, "Day Book", json!({"company": "_C", "detailed": 1}))?;
    let heads: Vec<&Row> = out.result.iter().filter(|r| r["indent"] == json!(0)).collect();
    assert_eq!(heads.len(), 2);
    assert_eq!(heads[0]["particulars"], json!("Budi Santoso"));
    assert_eq!(amount(heads[0], "debit"), 100_000);
    assert_eq!(amount(heads[1], "credit"), 40_000);
    assert_eq!(out.result.len(), 6);

    let out = run(&mut ctx, "Payment Ledger", json!({"company": "_C"}))?;
    let total = out
        .result
        .iter()
        .find(|r| r.get("against_voucher_no") == Some(&json!("Outstanding:")))
        .map(|r| amount(r, "amount"));
    assert_eq!(total, Some(60_000));
    assert_eq!(out.result.len(), 4);

    let filters = json!({"company": "_C", "fiscal_year": "2026", "party_type": "Customer"});
    let out = run(&mut ctx, "Trial Balance for Party", filters)?;
    assert_eq!(out.result.len(), 2);
    assert_eq!(amount(&out.result[0], "debit"), 100_000);
    assert_eq!(amount(&out.result[0], "credit"), 40_000);
    assert_eq!(amount(&out.result[0], "closing_debit"), 60_000);
    assert_eq!(amount(&out.result[1], "closing_debit"), 60_000);
    assert!(
        message(run(&mut ctx, "Trial Balance for Party", json!({"company": "_C"})))
            .contains("Fiscal Year None is required")
    );

    // faktur sebelum periode menjadi saldo awal; pembayaran (hari ini) tetap mutasi
    let filters = json!({"company": "_C", "fiscal_year": "2026", "party_type": "Customer",
        "from_date": "2026-12-15"});
    let out = run(&mut ctx, "Trial Balance for Party", filters)?;
    assert_eq!(amount(&out.result[0], "opening_debit"), 100_000);
    assert_eq!(amount(&out.result[0], "debit"), 0);
    assert_eq!(amount(&out.result[0], "credit"), 40_000);
    assert_eq!(amount(&out.result[0], "closing_debit"), 60_000);
    Ok(())
}

#[test]
fn summary_and_integrity_reports() -> Result<()> {
    setup!(ctx);
    ctx.store.insert(
        "Customer",
        row(json!({"name": "Budi", "customer_name": "Budi Santoso", "docstatus": 0}))?,
    )?;
    let si = invoice(&mut ctx, "2026-12-01", "2026-12-31", None)?;
    pay(&mut ctx, &si.base.name, 40_000)?;
    let run = |ctx: &mut Ctx<'_>, name: &str, filters: Value| report::run(ctx, name, &row(filters)?);
    let amount = |r: &Row, k: &str| r.get(k).and_then(Value::as_f64).unwrap_or(0.0).round() as i64;

    let out = run(
        &mut ctx,
        "Accounts Receivable Summary",
        json!({"company": "_C", "report_date": "2026-12-22", "show_gl_balance": 1}),
    )?;
    let party = &out.result[0];
    assert_eq!(party["party"], json!("Budi"));
    assert_eq!(amount(party, "invoiced"), 100_000);
    assert_eq!(amount(party, "paid"), 40_000);
    assert_eq!(amount(party, "outstanding"), 60_000);
    assert_eq!(amount(party, "range1"), 60_000);
    assert_eq!(amount(party, "gl_balance"), 60_000);
    assert_eq!(amount(party, "diff"), 0);
    assert_eq!(out.result.len(), 2, "baris total ditambahkan kerangka");

    let out = run(
        &mut ctx,
        "Account Balance",
        json!({"company": "_C", "report_date": "2026-12-22"}),
    )?;
    let balance = |name: &str| {
        out.result
            .iter()
            .find(|r| r.get("account") == Some(&json!(name)))
            .map(|r| amount(r, "balance"))
    };
    assert_eq!(balance("Piutang - C"), Some(60_000));
    assert_eq!(balance("Kas - C"), Some(40_000));
    assert_eq!(balance("Penjualan - C"), Some(-100_000));

    let out = run(&mut ctx, "Trial Balance (Simple)", json!({"company": "_C"}))?;
    let total = out
        .result
        .last()
        .map(|r| (amount(r, "Debit"), amount(r, "Credit")));
    assert_eq!(total, Some((140_000, 140_000)));

    let period = json!({"company": "_C", "from_date": "2026-01-01", "to_date": "2026-12-31"});
    let out = run(&mut ctx, "Invalid Ledger Entries", period.clone())?;
    assert!(out.result.is_empty(), "{:?}", out.result);
    let out = run(
        &mut ctx,
        "General and Payment Ledger Comparison",
        json!({"company": "_C"}),
    )?;
    assert!(out.result.is_empty(), "{:?}", out.result);

    // Payment Ledger yang dilepas tanpa membatalkan GL muncul sebagai selisih
    let entries = ctx.store.find(
        "Payment Ledger Entry",
        &[("voucher_type", Value::from("Payment Entry"))],
    )?;
    let name = entries[0]["name"].as_str().unwrap_or("").to_string();
    frappe_core::store::set_value(
        ctx.store,
        "Payment Ledger Entry",
        &name,
        &[("delinked", Value::from(1))],
    )?;
    let out = run(
        &mut ctx,
        "General and Payment Ledger Comparison",
        json!({"company": "_C"}),
    )?;
    assert_eq!(out.result.len(), 1);
    assert_eq!(amount(&out.result[0], "gl_balance"), -40_000);
    assert_eq!(out.result[0]["pl_balance"], Value::Null);

    // voucher yang dibuat draft lagi masih meninggalkan baris buku besar
    frappe_core::store::set_value(
        ctx.store,
        "Sales Invoice",
        &si.base.name,
        &[("docstatus", Value::from(0))],
    )?;
    let out = run(&mut ctx, "Invalid Ledger Entries", period)?;
    assert_eq!(out.result.len(), 1);
    assert_eq!(out.result[0]["voucher_no"], json!(si.base.name));
    Ok(())
}

/// Unreconcile Payment melepas alokasi tanpa membatalkan pembayaran; repost membangun ulang ledger yang sama.
#[test]
fn unreconcile_and_repost_ledgers() -> Result<()> {
    setup!(ctx);
    ctx.store.insert(
        "Customer",
        row(json!({"name": "Budi", "customer_name": "Budi", "docstatus": 0}))?,
    )?;
    let first = invoice(&mut ctx, "2026-12-01", "2026-12-31", None)?;
    let paid = pay(&mut ctx, &first.base.name, 60_000)?.base.name;
    assert_eq!(outstanding(&mut ctx, &first.base.name)?, 40_000);

    let path = "erpnext.accounts.doctype.unreconcile_payment.unreconcile_payment";
    let count = call(
        &mut ctx,
        &format!("{path}.doc_has_references"),
        "GET",
        json!({"doctype": "Sales Invoice", "docname": first.base.name}),
    )?;
    assert_eq!(count, json!(1));
    let linked = call(
        &mut ctx,
        &format!("{path}.get_linked_payments_for_doc"),
        "GET",
        json!({"company": "_C", "doctype": "Payment Entry", "docname": paid}),
    )?;
    assert_eq!(linked[0]["reference_name"], json!(first.base.name));
    call(
        &mut ctx,
        &format!("{path}.create_unreconcile_doc_for_selection"),
        "POST",
        json!({"selections": [{"company": "_C", "voucher_type": "Payment Entry", "voucher_no": paid,
            "against_voucher_type": "Sales Invoice", "against_voucher_no": first.base.name}]}),
    )?;
    assert_eq!(outstanding(&mut ctx, &first.base.name)?, 100_000);
    let entry: PaymentEntry = document::get(&mut ctx, &paid)?;
    assert!(entry.references.is_empty());
    assert_eq!(entry.unallocated_amount, dec("60000"));

    ctx.store.insert(
        "Repost Allowed Types",
        row(
            json!({"name": "rat", "document_type": "Sales Invoice", "parent": "Accounts Settings",
            "parenttype": "Accounts Settings", "parentfield": "repost_allowed_types", "docstatus": 0}),
        )?,
    )?;
    let mut repost: RepostAccountingLedger = serde_json::from_value(json!({"company": "_C",
        "vouchers": [{"voucher_type": "Sales Invoice", "voucher_no": first.base.name}]}))?;
    document::insert(&mut ctx, &mut repost)?;
    document::submit(&mut ctx, &mut repost)?;
    let done: RepostAccountingLedger = document::get(&mut ctx, &repost.base.name)?;
    assert_eq!(done.status.as_deref(), Some("Completed"));
    assert_eq!(outstanding(&mut ctx, &first.base.name)?, 100_000);

    let mut ledger: RepostPaymentLedger = serde_json::from_value(json!({"company": "_C",
        "posting_date": "2026-12-01", "voucher_type": "Sales Invoice"}))?;
    document::insert(&mut ctx, &mut ledger)?;
    assert_eq!(ledger.repost_vouchers.len(), 1);
    document::submit(&mut ctx, &mut ledger)?;
    let done: RepostPaymentLedger = document::get(&mut ctx, &ledger.base.name)?;
    assert_eq!(done.repost_status.as_deref(), Some("Completed"));
    assert_eq!(outstanding(&mut ctx, &first.base.name)?, 100_000);
    Ok(())
}

#[test]
fn payment_period_and_pos_register() -> Result<()> {
    setup!(ctx);
    let first = invoice(&mut ctx, "2026-12-01", "2026-12-31", None)?;
    let paid = pay(&mut ctx, &first.base.name, 60_000)?.base.name;
    let filters = row(
        json!({"company": "_C", "payment_type": "Incoming", "from_date": "2026-12-01",
        "to_date": "2026-12-31"}),
    )?;
    let out = report::run(&mut ctx, "Payment Period Based On Invoice Date", &filters)?;
    assert_eq!(out.result[0].get("payment_entry"), Some(&Value::from(paid)));
    assert_eq!(out.result[0].get("age"), Some(&Value::from(21)));
    assert_eq!(out.result[0].get("delay_in_payment"), Some(&Value::from(-9)));
    let range = out.result[0].get("range1").and_then(Value::as_f64);
    assert_eq!(range.map(|v| v.round() as i64), Some(60_000));

    let filters = row(
        json!({"company": "_C", "from_date": "2026-12-01", "to_date": "2026-12-31",
        "group_by": "Cashier"}),
    )?;
    let out = report::run(&mut ctx, "POS Register", &filters)?;
    assert!(out.result.is_empty(), "invoice biasa bukan POS");
    assert_eq!(out.columns[0].fieldname, "owner");
    Ok(())
}

/// Baris jurnal kredit piutang dipecah saat direkonsiliasi ke dua invoice; pembatalan jurnal melepasnya.
#[test]
fn payment_reconciliation_from_journal_entry() -> Result<()> {
    setup!(ctx);
    ctx.store.insert(
        "Customer",
        row(json!({"name": "Budi", "customer_name": "Budi", "docstatus": 0}))?,
    )?;
    let first = invoice(&mut ctx, "2026-12-01", "2026-12-31", None)?;
    let second = invoice(&mut ctx, "2026-12-02", "2026-12-31", None)?;
    let mut je: JournalEntry = serde_json::from_value(json!({
    "voucher_type": "Journal Entry", "company": "_C", "naming_series": "ACC-JV-.YYYY.-",
    "posting_date": "2026-12-20", "accounts": [
        {"account": "Kas - C", "debit_in_account_currency": 150_000, "cost_center": "Utama - C"},
        {"account": "Piutang - C", "credit_in_account_currency": 150_000, "party_type": "Customer",
            "party": "Budi", "cost_center": "Utama - C"},
    ]}))?;
    document::insert(&mut ctx, &mut je)?;
    document::submit(&mut ctx, &mut je)?;

    let path = "erpnext.accounts.doctype.payment_reconciliation.payment_reconciliation";
    let step = |ctx: &mut Ctx<'_>, name: &str, doc: &Value| {
        call(ctx, &format!("{path}.{name}"), "POST", json!({"docs": doc}))
    };
    let filters = json!({"company": "_C", "party_type": "Customer", "party": "Budi",
        "receivable_payable_account": "Piutang - C"});
    let doc = step(&mut ctx, "get_unreconciled_entries", &filters)?;
    assert_eq!(doc["payments"][0]["reference_type"], json!("Journal Entry"));
    let doc = step(&mut ctx, "allocate_entries", &doc)?;
    let after = step(&mut ctx, "reconcile", &doc)?;
    assert_eq!(after["payments"].as_array().map(Vec::len), Some(0));
    assert_eq!(outstanding(&mut ctx, &first.base.name)?, 0);
    assert_eq!(outstanding(&mut ctx, &second.base.name)?, 50_000);
    let entry: JournalEntry = document::get(&mut ctx, &je.base.name)?;
    assert_eq!(entry.accounts.len(), 3);

    let mut entry: JournalEntry = document::get(&mut ctx, &je.base.name)?;
    document::cancel(&mut ctx, &mut entry)?;
    assert_eq!(outstanding(&mut ctx, &first.base.name)?, 100_000);
    assert_eq!(outstanding(&mut ctx, &second.base.name)?, 100_000);
    Ok(())
}

#[test]
fn invoice_discounting_follows_loan() -> Result<()> {
    setup!(ctx);
    for (name, kind) in [
        ("Diskonto Kredit", "Receivable"),
        ("Diskonto", "Receivable"),
        ("Diskonto Macet", "Receivable"),
        ("Pinjaman", ""),
        ("Biaya Bank", "Expense Account"),
    ] {
        ctx.store.insert(
            "Account",
            row(
                json!({"name": format!("{name} - C"), "account_name": name, "company": "_C", "is_group": 0,
                "report_type": "Balance Sheet", "account_type": kind, "account_currency": "IDR",
                "docstatus": 0, "lft": 0, "rgt": 0}),
            )?,
        )?;
    }
    let si = invoice(&mut ctx, "2026-12-20", "2027-01-20", None)?;
    let mut loan: InvoiceDiscounting = serde_json::from_value(json!({
        "company": "_C", "posting_date": "2026-12-21", "loan_start_date": "2026-12-21", "loan_period": 30,
        "bank_account": "Bank - C", "short_term_loan": "Pinjaman - C", "bank_charges": 2000,
        "bank_charges_account": "Biaya Bank - C", "accounts_receivable_credit": "Diskonto Kredit - C",
        "accounts_receivable_discounted": "Diskonto - C", "accounts_receivable_unpaid": "Diskonto Macet - C",
        "invoices": [{"sales_invoice": si.base.name, "customer": "Budi", "outstanding_amount": 100_000}]}))?;
    document::insert(&mut ctx, &mut loan)?;
    document::submit(&mut ctx, &mut loan)?;
    assert_eq!(loan.total_amount, dec("100000"));
    assert_eq!(balance(&mut ctx, "Diskonto Kredit - C")?, 100_000);
    assert_eq!(balance(&mut ctx, "Piutang - C")?, 0);

    // pencairan: draft jurnal dari endpoint, lalu disubmit
    const PATH: &str = "erpnext.accounts.doctype.invoice_discounting.invoice_discounting";
    let draft = |ctx: &mut Ctx<'_>, name: &str| -> Result<JournalEntry> {
        let value = call(
            ctx,
            &format!("{PATH}.{name}"),
            "POST",
            json!({"name": loan.base.name}),
        )?;
        let mut je: JournalEntry = serde_json::from_value(value)?;
        je.naming_series = Some("ACC-JV-.YYYY.-".into());
        je.posting_date = day(12, 22);
        document::insert(ctx, &mut je)?;
        document::submit(ctx, &mut je)?;
        Ok(je)
    };
    draft(&mut ctx, "create_disbursement_entry")?;
    let status = |ctx: &mut Ctx<'_>, name: &str| -> Result<String> {
        let doc: InvoiceDiscounting = document::get(ctx, name)?;
        Ok(doc.status.unwrap_or_default())
    };
    assert_eq!(status(&mut ctx, &loan.base.name)?, "Disbursed");
    assert_eq!(balance(&mut ctx, "Bank - C")?, 98_000);
    assert_eq!(balance(&mut ctx, "Diskonto - C")?, 100_000);
    let current: SalesInvoice = document::get(&mut ctx, &si.base.name)?;
    assert_eq!(current.status.as_deref(), Some("Unpaid and Discounted"));

    let mut settlement = draft(&mut ctx, "close_loan")?;
    assert_eq!(status(&mut ctx, &loan.base.name)?, "Settled");
    assert_eq!(balance(&mut ctx, "Pinjaman - C")?, 0);
    assert_eq!(balance(&mut ctx, "Diskonto Macet - C")?, 100_000);
    document::cancel(&mut ctx, &mut settlement)?;
    assert_eq!(status(&mut ctx, &loan.base.name)?, "Disbursed");

    // invoice yang sudah didiskontokan tidak ditawarkan lagi
    let open = call(
        &mut ctx,
        &format!("{PATH}.get_invoices"),
        "GET",
        json!({"filters": {"company": "_C"}}),
    )?;
    assert_eq!(open, json!([]));
    Ok(())
}

#[test]
fn opening_invoices_are_submitted_with_their_numbers() -> Result<()> {
    setup!(ctx);
    ctx.store.insert(
        "Account",
        row(
            json!({"name": "Pembukaan - C", "account_name": "Pembukaan", "company": "_C", "is_group": 0,
            "report_type": "Balance Sheet", "account_type": "Temporary", "account_currency": "IDR",
            "docstatus": 0, "lft": 0, "rgt": 0}),
        )?,
    )?;
    ctx.store.insert(
        "Customer",
        row(json!({"name": "Budi", "customer_name": "Budi", "docstatus": 0}))?,
    )?;
    const PATH: &str = "erpnext.accounts.doctype.opening_invoice_creation_tool.opening_invoice_creation_tool";
    let account = call(
        &mut ctx,
        &format!("{PATH}.get_temporary_opening_account"),
        "GET",
        json!({"company": "_C"}),
    )?;
    assert_eq!(account, json!("Pembukaan - C"));

    let names = call(
        &mut ctx,
        &format!("{PATH}.make_invoices"),
        "POST",
        json!({"docs": {"company": "_C", "invoice_type": "Sales", "invoices": [
            {"party": "Budi", "outstanding_amount": 50_000, "invoice_number": "SALDO-1",
             "posting_date": "2026-12-01", "due_date": "2027-01-01"}]}}),
    )?;
    assert_eq!(names, json!(["SALDO-1"]));
    let si: SalesInvoice = document::get(&mut ctx, "SALDO-1")?;
    assert_eq!(si.outstanding_amount, dec("50000"));
    assert_eq!(balance(&mut ctx, "Piutang - C")?, 50_000);
    assert_eq!(balance(&mut ctx, "Pembukaan - C")?, -50_000);

    let missing = message(call(
        &mut ctx,
        &format!("{PATH}.make_invoices"),
        "POST",
        json!({"docs": {"company": "_C", "invoice_type": "Sales",
            "invoices": [{"party": "Tidak Ada", "outstanding_amount": 1}]}}),
    ));
    assert!(missing.contains("does not exist"), "{missing}");
    Ok(())
}

#[test]
fn process_payment_reconciliation_allocates_and_logs() -> Result<()> {
    setup!(ctx);
    ctx.store.insert(
        "Customer",
        row(json!({"name": "Budi", "customer_name": "Budi", "docstatus": 0}))?,
    )?;
    let first = invoice(&mut ctx, "2026-12-01", "2026-12-31", None)?;
    let paid = movement(&mut ctx, "BA - C", "deposit", "MUKA", 100_000)?;
    tool(
        &mut ctx,
        "create_bulk_payment_entry_and_reconcile",
        json!({"bank_transaction_names": [paid], "party_type": "Customer", "party": "Budi",
            "account": "Piutang - C"}),
    )?;

    let mut process: ProcessPaymentReconciliation = serde_json::from_value(json!({
        "company": "_C", "party_type": "Customer", "party": "Budi",
        "receivable_payable_account": "Piutang - C"}))?;
    document::insert(&mut ctx, &mut process)?;
    document::submit(&mut ctx, &mut process)?;
    let path = "erpnext.accounts.doctype.process_payment_reconciliation.process_payment_reconciliation";
    let trigger = |ctx: &mut Ctx<'_>| {
        call(
            ctx,
            &format!("{path}.trigger_job_for_doc"),
            "POST",
            json!({"docname": process.base.name}),
        )
    };
    assert!(message(trigger(&mut ctx)).contains("has been disabled"));
    frappe_core::single::set_value(
        &mut ctx,
        "Accounts Settings",
        &[("auto_reconcile_payments", Value::from(1))],
    )?;
    trigger(&mut ctx)?;
    assert_eq!(outstanding(&mut ctx, &first.base.name)?, 0);
    let done: ProcessPaymentReconciliation = document::get(&mut ctx, &process.base.name)?;
    assert_eq!(done.status.as_deref(), Some("Completed"));
    let count = call(
        &mut ctx,
        &format!("{path}.get_reconciled_count"),
        "GET",
        json!({"docname": process.base.name}),
    )?;
    assert_eq!(count, json!({"processed": 1, "total": 1}));
    Ok(())
}

#[test]
fn bank_transaction_rules_classify_by_priority() -> Result<()> {
    setup!(ctx);
    let rule = |name: &str, extra: Value| -> Result<BankTransactionRule> {
        let mut doc = json!({"rule_name": name, "company": "_C", "transaction_type": "Deposit",
            "classify_as": "Bank Entry", "bank_entry_type": "Single Account", "account": "Penjualan - C",
            "description_rules": [{"check": "Contains", "value": "bunga"}]});
        for (key, value) in row(extra)? {
            doc[key] = value;
        }
        Ok(serde_json::from_value(doc)?)
    };
    let mut bad = rule(
        "Salah",
        json!({"bank_entry_type": "Multiple Accounts", "accounts": [
            {"account": "Penjualan - C", "debit": "2 ** 3"}, {"account": "Kas - C"}]}),
    )?;
    assert!(message(document::insert(&mut ctx, &mut bad)).contains("Invalid debit/credit formula"));
    let mut large = rule("Besar", json!({"min_amount": 1_000_000}))?;
    document::insert(&mut ctx, &mut large)?;
    let mut any = rule(
        "Semua",
        json!({"bank_entry_type": "Multiple Accounts", "accounts": [
            {"account": "Penjualan - C", "debit": "transaction_amount * (1 - 0.1)"}, {"account": "Kas - C"}]}),
    )?;
    document::insert(&mut ctx, &mut any)?;
    assert_eq!((large.priority, any.priority), (1, 2));

    let matched = deposit(&mut ctx, "A1", 5_000)?;
    let values = [("description", Value::from("Terima BUNGA giro"))];
    frappe_core::store::set_value(ctx.store, "Bank Transaction", &matched, &values)?;
    let other = deposit(&mut ctx, "A2", 5_000)?;
    call(
        &mut ctx,
        "erpnext.accounts.doctype.bank_transaction_rule.bank_transaction_rule.run_rule_evaluation",
        "POST",
        json!({}),
    )?;
    let found = |ctx: &mut Ctx<'_>, name: &str| -> Result<(Option<String>, bool)> {
        let bt: BankTransaction = document::get(ctx, name)?;
        Ok((bt.matched_transaction_rule, bt.is_rule_evaluated))
    };
    assert_eq!(found(&mut ctx, &matched)?, (Some("Semua".to_string()), true));
    assert_eq!(found(&mut ctx, &other)?, (None, true));
    Ok(())
}
