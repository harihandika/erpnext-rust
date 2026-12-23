//! Bank Reconciliation Tool (ACC-03-003) dan endpoint bank (ACC-09-010, ACC-09-013, ACC-09-016). Port
//! `bank_reconciliation_tool.py` dan fungsi `bank_account.py`.
//!
//! Belum: rekonsiliasi massal (`create_bulk_*`), internal transfer, pencarian transaksi transfer pasangan,
//! auto reconcile lewat antrean, multi mata uang pada Payment Entry, cek permission per voucher, dan aturan
//! Bank Transaction Rule. Rentang tanggal kosong pada pencocokan berarti tanpa batas.

use frappe_core::document;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::method::Method;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Perm, Registry, Result};

use crate::bank::{
    RECONCILIATION_DOCTYPES, date_of, date_value, gl_account_of, num, set_clearance_date, submitted,
    submitted_with, total_allocated_amount, unreconcile_transaction, unreconcile_transaction_entry,
    validate_clearance_date,
};
use crate::common::{
    Money, decimal, exchange_rate, flag, float, json as number, require, row_of, text, throw,
};
use crate::reports::bank_reconciliation_statement::statement_balance;
use crate::{BankTransaction, JournalEntry, PaymentEntry};

fn optional(value: &str) -> Option<String> {
    Some(value.to_string()).filter(|v| !v.is_empty())
}

/// `get_bank_transactions`: transaksi tersubmit satu rekening bank, urut tanggal.
pub fn get_bank_transactions(
    ctx: &mut Ctx<'_>,
    bank_account: &str,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    all_transactions: bool,
) -> Result<Vec<Row>> {
    validate_date_range(from, to)?;
    let mut rows: Vec<Row> = ctx
        .store
        .find(
            BankTransaction::DOCTYPE,
            &[
                ("bank_account", Value::from(bank_account)),
                ("docstatus", Value::from(1)),
            ],
        )?
        .into_iter()
        .filter(|r| {
            let date = date_of(r, "date");
            (all_transactions || num(r, "unallocated_amount") > 0.0)
                && from.is_none_or(|f| date >= Some(f))
                && to.is_none_or(|t| date.is_some_and(|d| d <= t))
        })
        .collect();
    rows.sort_by_key(|r| date_of(r, "date"));
    Ok(rows)
}

fn validate_date_range(from: Option<NaiveDate>, to: Option<NaiveDate>) -> Result<()> {
    if let (Some(from), Some(to)) = (from, to) {
        if from > to {
            return throw("From Date cannot be greater than To Date");
        }
    }
    Ok(())
}

/// Saldo GL akun sampai `date` (`get_balance_on` untuk akun neraca), dalam mata uang akun.
pub fn balance_on(
    ctx: &mut Ctx<'_>,
    account: &str,
    date: NaiveDate,
    finance_book: Option<&str>,
) -> Result<f64> {
    let row = row_of(ctx, "Account", account)?;
    let company_currency = text(
        &row_of(ctx, "Company", text(&row, "company"))?,
        "default_currency",
    )
    .to_string();
    let own =
        !text(&row, "account_currency").is_empty() && text(&row, "account_currency") != company_currency;
    let (debit, credit) = if own {
        ("debit_in_account_currency", "credit_in_account_currency")
    } else {
        ("debit", "credit")
    };
    let total: f64 = ctx
        .store
        .find(
            "GL Entry",
            &[
                ("account", Value::from(account)),
                ("is_cancelled", Value::from(0)),
            ],
        )?
        .iter()
        .filter(|r| date_of(r, "posting_date").is_some_and(|d| d <= date))
        .filter(|r| {
            let book = text(r, "finance_book");
            book.is_empty() || finance_book.is_some_and(|f| f == book)
        })
        .map(|r| num(r, debit) - num(r, credit))
        .sum();
    Ok(Money::of(ctx).flt(total))
}

/// `get_account_balance`: saldo rekening koran menurut sistem sampai `till_date`.
pub fn get_account_balance(
    ctx: &mut Ctx<'_>,
    bank_account: &str,
    till_date: NaiveDate,
    company: &str,
) -> Result<f64> {
    let account = gl_account_of(ctx, bank_account)?;
    let balance = balance_on(ctx, &account, till_date, None)?;
    statement_balance(ctx, &account, till_date, company, balance)
}

/// `get_account_opening_balance`.
pub fn get_account_opening_balance(
    ctx: &mut Ctx<'_>,
    bank_account: &str,
    till_date: NaiveDate,
) -> Result<f64> {
    let account = gl_account_of(ctx, bank_account)?;
    balance_on(ctx, &account, till_date, None)
}

/// `update_bank_transaction`: nomor referensi dan pihak.
pub fn update_bank_transaction(
    ctx: &mut Ctx<'_>,
    name: &str,
    reference_number: &str,
    party_type: Option<&str>,
    party: Option<&str>,
) -> Result<BankTransaction> {
    let mut doc: BankTransaction = document::get(ctx, name)?;
    doc.reference_number = optional(reference_number);
    doc.party_type = party_type.and_then(optional);
    doc.party = party.and_then(optional);
    document::save(ctx, &mut doc)?;
    Ok(doc)
}

/// `_reconcile_vouchers`: tambahkan voucher `(doctype, nama)` lalu simpan (alokasi terjadi saat simpan).
pub fn reconcile_vouchers(
    ctx: &mut Ctx<'_>,
    transaction: &str,
    vouchers: &[(String, String)],
    is_new_voucher: bool,
) -> Result<BankTransaction> {
    for (doctype, _) in vouchers {
        if !RECONCILIATION_DOCTYPES.contains(&doctype.as_str()) && doctype != BankTransaction::DOCTYPE {
            return throw(format!(
                "{doctype} cannot be reconciled against a bank transaction"
            ));
        }
    }
    let mut doc: BankTransaction = document::get(ctx, transaction)?;
    doc.add_payment_entries(vouchers, is_new_voucher)?;
    document::save(ctx, &mut doc)?;
    document::get(ctx, transaction)
}

// ---------------------------------------------------------------------------------------------------------
// Pencocokan voucher

/// Voucher yang cocok dengan satu transaksi bank.
#[derive(Debug, Clone, Default)]
pub struct Match {
    /// Peringkat kecocokan (makin besar makin cocok).
    pub rank: i64,
    /// DocType voucher.
    pub doctype: String,
    /// Nama voucher.
    pub name: String,
    /// Nilai yang belum dialokasikan.
    pub paid_amount: f64,
    /// Nomor referensi.
    pub reference_no: String,
    /// Tanggal referensi.
    pub reference_date: Option<NaiveDate>,
    /// Pihak.
    pub party: String,
    /// Tipe pihak.
    pub party_type: String,
    /// Tanggal posting.
    pub posting_date: Option<NaiveDate>,
    /// Mata uang.
    pub currency: String,
}

/// Argumen `get_linked_payments`.
#[derive(Debug, Clone, Default)]
pub struct MatchFilter {
    /// Jenis voucher: `payment_entry`, `journal_entry`, `sales_invoice`, `purchase_invoice`,
    /// `bank_transaction`; `exact_match` hanya nilai yang sama persis.
    pub document_types: Vec<String>,
    /// Dari tanggal posting.
    pub from_date: Option<NaiveDate>,
    /// Sampai tanggal posting.
    pub to_date: Option<NaiveDate>,
    /// Saring menurut tanggal referensi.
    pub filter_by_reference_date: bool,
    /// Dari tanggal referensi.
    pub from_reference_date: Option<NaiveDate>,
    /// Sampai tanggal referensi.
    pub to_reference_date: Option<NaiveDate>,
    /// Auto reconcile: nomor referensi harus sama.
    pub require_reference: bool,
}

impl MatchFilter {
    fn wants(&self, kind: &str) -> bool {
        self.document_types.iter().any(|d| d == kind)
    }

    fn in_range(&self, posting: Option<NaiveDate>, reference: Option<NaiveDate>) -> bool {
        let (date, from, to) = if self.filter_by_reference_date {
            (reference, self.from_reference_date, self.to_reference_date)
        } else {
            (posting, self.from_date, self.to_date)
        };
        from.is_none_or(|f| date.is_some_and(|d| d >= f)) && to.is_none_or(|t| date.is_some_and(|d| d <= t))
    }
}

fn amount_ok(exact: bool, amount: f64, wanted: f64) -> bool {
    if exact { amount == wanted } else { amount > 0.0 }
}

/// Data transaksi bank yang dipakai semua pencocokan.
struct Wanted {
    name: String,
    bank_account: String,
    gl_account: String,
    amount: f64,
    deposit: bool,
    withdrawal: bool,
    reference: String,
    party_type: String,
    party: String,
}

impl Wanted {
    fn same_party(&self, party_type: &str, party: &str) -> i64 {
        i64::from(!party.is_empty() && party_type == self.party_type && party == self.party)
    }
}

fn payment_entry_matches(ctx: &mut Ctx<'_>, w: &Wanted, f: &MatchFilter) -> Result<Vec<Match>> {
    let side = if w.deposit { "paid_to" } else { "paid_from" };
    let payment_type = if w.deposit { "Receive" } else { "Pay" };
    let exact = f.wants("exact_match");
    let mut out = Vec::new();
    for r in submitted_with(ctx, PaymentEntry::DOCTYPE, &[side], &w.gl_account)? {
        let (after_tax, plain) = if w.deposit {
            ("received_amount_after_tax", "received_amount")
        } else {
            ("paid_amount_after_tax", "paid_amount")
        };
        let amount = if num(&r, after_tax) != 0.0 {
            num(&r, after_tax)
        } else {
            num(&r, plain)
        };
        let reference = text(&r, "reference_no").to_string();
        let kind = text(&r, "payment_type");
        if (kind != payment_type && kind != "Internal Transfer")
            || date_of(&r, "clearance_date").is_some()
            || !amount_ok(exact, amount, w.amount)
            || !f.in_range(date_of(&r, "posting_date"), date_of(&r, "reference_date"))
            || (f.require_reference && reference != w.reference)
        {
            continue;
        }
        out.push(Match {
            rank: i64::from(reference == w.reference)
                + i64::from(amount == w.amount)
                + w.same_party(text(&r, "party_type"), text(&r, "party"))
                + 1,
            doctype: PaymentEntry::DOCTYPE.into(),
            name: text(&r, "name").into(),
            paid_amount: amount,
            reference_no: reference,
            reference_date: date_of(&r, "reference_date"),
            party: text(&r, "party").into(),
            party_type: text(&r, "party_type").into(),
            posting_date: date_of(&r, "posting_date"),
            currency: text(&r, &format!("{side}_account_currency")).into(),
        });
    }
    out.sort_by_key(|m| {
        if f.filter_by_reference_date {
            m.reference_date
        } else {
            m.posting_date
        }
    });
    Ok(out)
}

fn journal_matches(ctx: &mut Ctx<'_>, w: &Wanted, f: &MatchFilter) -> Result<Vec<Match>> {
    let field = if w.withdrawal {
        "credit_in_account_currency"
    } else {
        "debit_in_account_currency"
    };
    let mut found: Vec<Match> = Vec::new();
    for line in ctx.store.find(
        "Journal Entry Account",
        &[("account", Value::from(w.gl_account.as_str()))],
    )? {
        let name = text(&line, "parent").to_string();
        let entry = row_of(ctx, JournalEntry::DOCTYPE, &name)?;
        let reference = text(&entry, "cheque_no").to_string();
        if !submitted(&entry)
            || text(&entry, "voucher_type") == "Opening Entry"
            || date_of(&entry, "clearance_date").is_some()
            || !f.in_range(date_of(&entry, "posting_date"), date_of(&entry, "cheque_date"))
            || (f.require_reference && reference != w.reference)
        {
            continue;
        }
        match found.iter_mut().find(|m| m.name == name) {
            Some(m) => m.paid_amount += num(&line, field),
            None => found.push(Match {
                doctype: JournalEntry::DOCTYPE.into(),
                name,
                paid_amount: num(&line, field),
                reference_no: reference,
                reference_date: date_of(&entry, "cheque_date"),
                party: text(&entry, "pay_to_recd_from").into(),
                party_type: text(&line, "party_type").into(),
                posting_date: date_of(&entry, "posting_date"),
                currency: text(&line, "account_currency").into(),
                rank: 0,
            }),
        }
    }
    let exact = f.wants("exact_match");
    found.retain(|m| amount_ok(exact, m.paid_amount, w.amount));
    for m in &mut found {
        m.rank = i64::from(m.reference_no == w.reference) + i64::from(m.paid_amount == w.amount) + 1;
    }
    found.sort_by_key(|m| {
        if f.filter_by_reference_date {
            m.reference_date
        } else {
            m.posting_date
        }
    });
    Ok(found)
}

fn sales_invoice_matches(
    ctx: &mut Ctx<'_>,
    w: &Wanted,
    f: &MatchFilter,
    currency: &str,
) -> Result<Vec<Match>> {
    if !ctx.registry.has("Sales Invoice Payment") {
        return Ok(Vec::new());
    }
    let exact = f.wants("exact_match");
    let mut out = Vec::new();
    for line in ctx.store.find(
        "Sales Invoice Payment",
        &[("account", Value::from(w.gl_account.as_str()))],
    )? {
        let invoice = row_of(ctx, "Sales Invoice", text(&line, "parent"))?;
        let amount = num(&line, "amount");
        let reference = text(&line, "reference_no").to_string();
        if !submitted(&invoice)
            || date_of(&line, "clearance_date").is_some()
            || !amount_ok(exact, amount, w.amount)
            || text(&invoice, "currency") != currency
            || (f.require_reference && reference != w.reference)
        {
            continue;
        }
        let customer = text(&invoice, "customer");
        out.push(Match {
            rank: i64::from(reference == w.reference)
                + i64::from(!customer.is_empty() && customer == w.party)
                + i64::from(amount == w.amount)
                + 1,
            doctype: "Sales Invoice".into(),
            name: text(&invoice, "name").into(),
            paid_amount: amount,
            reference_no: reference,
            reference_date: None,
            party: customer.into(),
            party_type: "Customer".into(),
            posting_date: date_of(&invoice, "posting_date"),
            currency: currency.into(),
        });
    }
    Ok(out)
}

fn purchase_invoice_matches(
    ctx: &mut Ctx<'_>,
    w: &Wanted,
    f: &MatchFilter,
    currency: &str,
) -> Result<Vec<Match>> {
    let exact = f.wants("exact_match");
    let mut out = Vec::new();
    for r in submitted_with(ctx, "Purchase Invoice", &["cash_bank_account"], &w.gl_account)? {
        let amount = num(&r, "paid_amount");
        if !flag(&r, "is_paid")
            || date_of(&r, "clearance_date").is_some()
            || !amount_ok(exact, amount, w.amount)
            || text(&r, "currency") != currency
        {
            continue;
        }
        let supplier = text(&r, "supplier");
        out.push(Match {
            rank: i64::from(!supplier.is_empty() && supplier == w.party) + i64::from(amount == w.amount) + 1,
            doctype: "Purchase Invoice".into(),
            name: text(&r, "name").into(),
            paid_amount: amount,
            party: supplier.into(),
            party_type: "Supplier".into(),
            posting_date: date_of(&r, "posting_date"),
            currency: currency.into(),
            ..Match::default()
        });
    }
    Ok(out)
}

fn transaction_matches(ctx: &mut Ctx<'_>, w: &Wanted, f: &MatchFilter) -> Result<Vec<Match>> {
    let field = if w.withdrawal { "deposit" } else { "withdrawal" };
    let exact = f.wants("exact_match");
    let mut out = Vec::new();
    for r in ctx.store.find(
        BankTransaction::DOCTYPE,
        &[
            ("bank_account", Value::from(w.bank_account.as_str())),
            ("docstatus", Value::from(1)),
        ],
    )? {
        let amount = num(&r, field);
        if text(&r, "name") == w.name
            || text(&r, "status") == "Reconciled"
            || !amount_ok(exact, amount, w.amount)
        {
            continue;
        }
        let reference = text(&r, "reference_number").to_string();
        out.push(Match {
            rank: i64::from(reference == w.reference)
                + i64::from(amount == w.amount)
                + w.same_party(text(&r, "party_type"), text(&r, "party"))
                + i64::from(num(&r, "unallocated_amount") == w.amount)
                + 1,
            doctype: BankTransaction::DOCTYPE.into(),
            name: text(&r, "name").into(),
            paid_amount: num(&r, "unallocated_amount"),
            reference_no: reference,
            reference_date: date_of(&r, "date"),
            party: text(&r, "party").into(),
            party_type: text(&r, "party_type").into(),
            posting_date: date_of(&r, "date"),
            currency: text(&r, "currency").into(),
        });
    }
    Ok(out)
}

/// `get_linked_payments`: voucher yang cocok, urut peringkat, dikurangi alokasi yang sudah ada.
pub fn get_linked_payments(ctx: &mut Ctx<'_>, transaction: &str, filter: &MatchFilter) -> Result<Vec<Match>> {
    if filter.filter_by_reference_date {
        if let (Some(from), Some(to)) = (filter.from_reference_date, filter.to_reference_date) {
            if from > to {
                return throw("From Reference Date cannot be greater than To Reference Date");
            }
        }
    } else {
        validate_date_range(filter.from_date, filter.to_date)?;
    }
    let row = row_of(ctx, BankTransaction::DOCTYPE, transaction)?;
    let bank_account = text(&row, "bank_account").to_string();
    let gl_account = gl_account_of(ctx, &bank_account)?;
    let wanted = Wanted {
        name: transaction.to_string(),
        bank_account,
        gl_account: gl_account.clone(),
        amount: num(&row, "unallocated_amount"),
        deposit: num(&row, "deposit") > 0.0,
        withdrawal: num(&row, "withdrawal") > 0.0,
        reference: text(&row, "reference_number").into(),
        party_type: text(&row, "party_type").into(),
        party: text(&row, "party").into(),
    };
    let currency = text(&row_of(ctx, "Account", &gl_account)?, "account_currency").to_string();
    let mut out = Vec::new();
    if filter.wants("payment_entry") {
        out.extend(payment_entry_matches(ctx, &wanted, filter)?);
    }
    if filter.wants("journal_entry") {
        out.extend(journal_matches(ctx, &wanted, filter)?);
    }
    if wanted.deposit && filter.wants("sales_invoice") {
        out.extend(sales_invoice_matches(ctx, &wanted, filter, &currency)?);
    }
    if wanted.withdrawal && filter.wants("purchase_invoice") {
        out.extend(purchase_invoice_matches(ctx, &wanted, filter, &currency)?);
    }
    if filter.wants("bank_transaction") {
        out.extend(transaction_matches(ctx, &wanted, filter)?);
    }
    out.sort_by_key(|m| std::cmp::Reverse(m.rank));
    for m in &mut out {
        let allocated = total_allocated_amount(ctx, &m.doctype, &m.name)?;
        if let Some(a) = allocated.get(&gl_account) {
            m.paid_amount -= a.total;
        }
    }
    Ok(out)
}

/// `start_auto_reconcile`: cocokkan otomatis transaksi yang belum penuh. Kembalikan (lunas, sebagian).
pub fn auto_reconcile_vouchers(
    ctx: &mut Ctx<'_>,
    bank_account: &str,
    filter: &MatchFilter,
) -> Result<(usize, usize)> {
    let filter = MatchFilter {
        document_types: vec![
            "payment_entry".into(),
            "journal_entry".into(),
            "sales_invoice".into(),
        ],
        require_reference: true,
        ..filter.clone()
    };
    let (mut reconciled, mut partial) = (0, 0);
    for row in get_bank_transactions(ctx, bank_account, None, None, false)? {
        let name = text(&row, "name").to_string();
        let vouchers: Vec<(String, String)> = get_linked_payments(ctx, &name, &filter)?
            .into_iter()
            .map(|m| (m.doctype, m.name))
            .collect();
        if vouchers.is_empty() {
            continue;
        }
        let updated = reconcile_vouchers(ctx, &name, &vouchers, false)?;
        if float(updated.unallocated_amount) <= 0.0 {
            reconciled += 1;
        } else if float(updated.unallocated_amount) != num(&row, "unallocated_amount") {
            partial += 1;
        }
    }
    Ok((reconciled, partial))
}

// ---------------------------------------------------------------------------------------------------------
// Voucher baru dari transaksi bank

/// Argumen `create_journal_entry_bts`.
#[derive(Debug, Clone, Default)]
pub struct JournalArgs {
    /// Akun lawan.
    pub second_account: String,
    /// Nomor referensi (`cheque_no`).
    pub reference_number: Option<String>,
    /// Tanggal referensi.
    pub reference_date: Option<NaiveDate>,
    /// Tanggal posting.
    pub posting_date: Option<NaiveDate>,
    /// `voucher_type`.
    pub entry_type: Option<String>,
    /// Mode of Payment.
    pub mode_of_payment: Option<String>,
    /// Tipe pihak.
    pub party_type: Option<String>,
    /// Pihak.
    pub party: Option<String>,
}

fn rate_for(ctx: &mut Ctx<'_>, from: &str, to: &str, date: Option<NaiveDate>) -> Result<f64> {
    if from == to {
        return Ok(1.0);
    }
    match exchange_rate(ctx, from, to, date)? {
        Some(rate) if !rate.is_zero() => Ok(float(rate)),
        _ => throw(format!(
            "No exchange rate found for {from} to {to}. Create a Currency Exchange record, or enable live rates in Currency Exchange Settings."
        )),
    }
}

fn default_cost_center(ctx: &mut Ctx<'_>, company: &str) -> Result<Value> {
    Ok(optional(text(&row_of(ctx, "Company", company)?, "cost_center")).map_or(Value::Null, Value::from))
}

/// `create_journal_entry_bts`: buat, submit, lalu rekonsiliasi Journal Entry.
pub fn create_journal_entry(ctx: &mut Ctx<'_>, transaction: &str, args: &JournalArgs) -> Result<String> {
    let bank = row_of(ctx, BankTransaction::DOCTYPE, transaction)?;
    let company_account = gl_account_of(ctx, text(&bank, "bank_account"))?;
    if args.second_account.is_empty() {
        return throw("Please select an Account");
    }
    let second = row_of(ctx, "Account", &args.second_account)?;
    if matches!(text(&second, "account_type"), "Receivable" | "Payable")
        && (args.party_type.is_none() || args.party.is_none())
    {
        return throw(format!(
            "Party Type and Party is required for Receivable / Payable account {}",
            args.second_account
        ));
    }
    let first = row_of(ctx, "Account", &company_account)?;
    let company = text(&first, "company").to_string();
    let base = text(&row_of(ctx, "Company", &company)?, "default_currency").to_string();
    let or_base = |v: &str| if v.is_empty() { base.clone() } else { v.to_string() };
    let account_currency = or_base(text(&first, "account_currency"));
    let second_currency = or_base(text(&second, "account_currency"));
    let currency = or_base(text(&bank, "currency"));
    let multi = account_currency != base || second_currency != base || currency != base;
    let money = Money::of(ctx);
    let (withdrawal, deposit) = (num(&bank, "withdrawal"), num(&bank, "deposit"));
    let rate = if multi {
        rate_for(ctx, &currency, &base, args.posting_date)?
    } else {
        1.0
    };
    let withdrawal_base = money.flt(rate * withdrawal.abs());
    let deposit_base = money.flt(rate * deposit.abs());
    let second_rate = rate_for(ctx, &second_currency, &base, args.posting_date)?;
    let cost_center = default_cost_center(ctx, &company)?;
    let second_row = json!({
        "account": args.second_account,
        "account_currency": second_currency,
        "party_type": args.party_type,
        "party": args.party,
        "cost_center": cost_center,
        "exchange_rate": number(second_rate),
        "credit": number(deposit_base),
        "debit": number(withdrawal_base),
        "credit_in_account_currency": number(money.flt(deposit_base / second_rate)),
        "debit_in_account_currency": number(money.flt(withdrawal_base / second_rate)),
    });
    let account_rate = rate_for(ctx, &account_currency, &base, args.posting_date)?;
    let company_row = json!({
        "account": company_account,
        "account_currency": account_currency,
        "bank_account": text(&bank, "bank_account"),
        "cost_center": cost_center,
        "exchange_rate": number(account_rate),
        "credit": number(withdrawal_base),
        "debit": number(deposit_base),
        "credit_in_account_currency": number(money.flt(withdrawal_base / account_rate)),
        "debit_in_account_currency": number(money.flt(deposit_base / account_rate)),
    });
    let mut entry: JournalEntry = frappe_core::meta::serde_json::from_value(json!({
        "voucher_type": args.entry_type.clone().unwrap_or_else(|| "Bank Entry".into()),
        "company": company,
        "naming_series": "ACC-JV-.YYYY.-",
        "posting_date": date_value(args.posting_date),
        "cheque_date": date_value(args.reference_date),
        "cheque_no": args.reference_number,
        "mode_of_payment": args.mode_of_payment,
        "multi_currency": i64::from(multi),
        "accounts": [second_row, company_row],
    }))?;
    document::insert(ctx, &mut entry)?;
    document::submit(ctx, &mut entry)?;
    reconcile_vouchers(
        ctx,
        transaction,
        &[(JournalEntry::DOCTYPE.to_string(), entry.base.name.clone())],
        true,
    )?;
    Ok(entry.base.name.clone())
}

/// Akun pihak: baris Party Account company, lalu akun default company (`get_party_account`).
fn party_account(ctx: &mut Ctx<'_>, party_type: &str, party: &str, company: &str) -> Result<String> {
    if ctx.registry.has("Party Account") {
        let rows = ctx.store.find(
            "Party Account",
            &[("parent", Value::from(party)), ("company", Value::from(company))],
        )?;
        if let Some(account) = rows.iter().find_map(|r| optional(text(r, "account"))) {
            return Ok(account);
        }
    }
    let field = if party_type == "Customer" {
        "default_receivable_account"
    } else {
        "default_payable_account"
    };
    let account = text(&row_of(ctx, "Company", company)?, field).to_string();
    if account.is_empty() {
        return throw(format!(
            "Please set default {party_type} account in Company {company}"
        ));
    }
    Ok(account)
}

/// Argumen `create_payment_entry_bts`.
#[derive(Debug, Clone, Default)]
pub struct PaymentArgs {
    /// Tipe pihak.
    pub party_type: String,
    /// Pihak.
    pub party: String,
    /// Nomor referensi.
    pub reference_number: Option<String>,
    /// Tanggal referensi.
    pub reference_date: Option<NaiveDate>,
    /// Tanggal posting.
    pub posting_date: Option<NaiveDate>,
    /// Mode of Payment.
    pub mode_of_payment: Option<String>,
    /// Cost center.
    pub cost_center: Option<String>,
}

/// `create_payment_entry_bts` (satu mata uang): buat, submit, lalu rekonsiliasi Payment Entry.
pub fn create_payment_entry(ctx: &mut Ctx<'_>, transaction: &str, args: &PaymentArgs) -> Result<String> {
    let bank = row_of(ctx, BankTransaction::DOCTYPE, transaction)?;
    let receive = num(&bank, "deposit") > 0.0;
    let bank_gl = gl_account_of(ctx, text(&bank, "bank_account"))?;
    let company = text(&row_of(ctx, "Account", &bank_gl)?, "company").to_string();
    let party_gl = party_account(ctx, &args.party_type, &args.party, &company)?;
    let amount = num(&bank, "unallocated_amount");
    let (paid_from, paid_to) = if receive {
        (party_gl, bank_gl)
    } else {
        (bank_gl, party_gl)
    };
    let mut entry: PaymentEntry = frappe_core::meta::serde_json::from_value(json!({
        "payment_type": if receive { "Receive" } else { "Pay" },
        "company": company,
        "naming_series": "ACC-PAY-.YYYY.-",
        "posting_date": date_value(args.posting_date),
        "reference_no": args.reference_number,
        "reference_date": date_value(args.reference_date),
        "party_type": args.party_type,
        "party": args.party,
        "paid_from": paid_from,
        "paid_to": paid_to,
        "paid_amount": number(amount),
        "received_amount": number(amount),
        "mode_of_payment": args.mode_of_payment,
        "cost_center": args.cost_center,
    }))?;
    document::insert(ctx, &mut entry)?;
    document::submit(ctx, &mut entry)?;
    reconcile_vouchers(
        ctx,
        transaction,
        &[(PaymentEntry::DOCTYPE.to_string(), entry.base.name.clone())],
        true,
    )?;
    Ok(entry.base.name.clone())
}

/// `get_older_unreconciled_transactions`: (jumlah, tanggal tertua) sebelum `from_date`.
pub fn get_older_unreconciled_transactions(
    ctx: &mut Ctx<'_>,
    bank_account: &str,
    from: NaiveDate,
) -> Result<(usize, Option<NaiveDate>)> {
    let older: Vec<Row> = get_bank_transactions(ctx, bank_account, None, None, false)?
        .into_iter()
        .filter(|r| date_of(r, "date").is_some_and(|d| d < from))
        .collect();
    Ok((older.len(), older.iter().filter_map(|r| date_of(r, "date")).min()))
}

/// `update_clearance_date` Bank Reconciliation Tool.
pub fn update_voucher_clearance_date(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
    account: &str,
    clearance: Option<NaiveDate>,
) -> Result<()> {
    if !RECONCILIATION_DOCTYPES.contains(&doctype) {
        return throw(format!("{doctype} is not a voucher this tool can clear"));
    }
    validate_clearance_date(ctx, doctype, name, clearance, Some(account), None, None)?;
    set_clearance_date(ctx, doctype, name, clearance, Some(account))
}

/// `clear_clearing_date`.
pub fn clear_clearing_date(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<()> {
    if !RECONCILIATION_DOCTYPES.contains(&doctype) {
        return throw(format!("{doctype} is not a voucher this tool can clear"));
    }
    validate_clearance_date(ctx, doctype, name, None, None, None, None)?;
    set_clearance_date(ctx, doctype, name, None, None)
}

// ---------------------------------------------------------------------------------------------------------
// Bank Account

/// `get_party_bank_account`.
pub fn get_party_bank_account(ctx: &mut Ctx<'_>, party_type: &str, party: &str) -> Result<Option<String>> {
    Ok(ctx
        .store
        .find(
            "Bank Account",
            &[
                ("party_type", Value::from(party_type)),
                ("party", Value::from(party)),
                ("is_default", Value::from(1)),
                ("disabled", Value::from(0)),
            ],
        )?
        .first()
        .and_then(|r| optional(text(r, "name"))))
}

/// `get_default_company_bank_account`: rekening pilihan pihak, lalu rekening default company.
pub fn get_default_company_bank_account(
    ctx: &mut Ctx<'_>,
    company: &str,
    party_type: &str,
    party: &str,
) -> Result<Option<String>> {
    if ctx.registry.has(party_type) {
        let preferred = text(&row_of(ctx, party_type, party)?, "default_bank_account").to_string();
        if !preferred.is_empty() {
            let row = row_of(ctx, "Bank Account", &preferred)?;
            if text(&row, "company") == company && !flag(&row, "disabled") {
                return Ok(Some(preferred));
            }
        }
    }
    Ok(ctx
        .store
        .find(
            "Bank Account",
            &[
                ("company", Value::from(company)),
                ("is_company_account", Value::from(1)),
                ("is_default", Value::from(1)),
                ("disabled", Value::from(0)),
            ],
        )?
        .first()
        .and_then(|r| optional(text(r, "name"))))
}

/// `get_list`: rekening bank company beserta mata uang akunnya; default lebih dulu.
pub fn bank_account_list(ctx: &mut Ctx<'_>, company: &str, show_disabled: bool) -> Result<Vec<Row>> {
    let mut rows: Vec<Row> = ctx
        .store
        .find(
            "Bank Account",
            &[
                ("company", Value::from(company)),
                ("is_company_account", Value::from(1)),
            ],
        )?
        .into_iter()
        .filter(|r| show_disabled || !flag(r, "disabled"))
        .collect();
    rows.sort_by_key(|r| !flag(r, "is_default"));
    for row in &mut rows {
        let account = text(row, "account").to_string();
        let currency = text(&row_of(ctx, "Account", &account)?, "account_currency").to_string();
        row.insert("account_currency".into(), Value::from(currency));
    }
    Ok(rows)
}

/// `get_closing_balance_as_per_statement`: (saldo, tanggal) rekening koran terakhir sampai `date`.
pub fn closing_balance_as_per_statement(
    ctx: &mut Ctx<'_>,
    bank_account: &str,
    date: NaiveDate,
) -> Result<(f64, Option<NaiveDate>)> {
    let latest = ctx
        .store
        .find(
            "Bank Account Balance",
            &[("bank_account", Value::from(bank_account))],
        )?
        .into_iter()
        .filter(|r| date_of(r, "date").is_some_and(|d| d <= date))
        .max_by_key(|r| date_of(r, "date"));
    Ok(latest.map_or((0.0, None), |r| (num(&r, "balance"), date_of(&r, "date"))))
}

/// `set_closing_balance_as_per_statement`.
pub fn set_closing_balance_as_per_statement(
    ctx: &mut Ctx<'_>,
    bank_account: &str,
    date: NaiveDate,
    balance: f64,
) -> Result<()> {
    let existing = ctx
        .store
        .find(
            "Bank Account Balance",
            &[("bank_account", Value::from(bank_account))],
        )?
        .into_iter()
        .find(|r| date_of(r, "date") == Some(date));
    if let Some(existing) = existing {
        let mut doc: erp_accounts_core::BankAccountBalance = document::get(ctx, text(&existing, "name"))?;
        doc.balance = decimal(balance);
        return document::save(ctx, &mut doc);
    }
    let mut doc: erp_accounts_core::BankAccountBalance = frappe_core::meta::serde_json::from_value(json!({
        "bank_account": bank_account,
        "date": date.to_string(),
        "balance": number(balance),
    }))?;
    document::insert(ctx, &mut doc)
}

// ---------------------------------------------------------------------------------------------------------
// Endpoint

fn arg<'r>(args: &'r Row, key: &str) -> &'r str {
    args.get(key).and_then(Value::as_str).unwrap_or("")
}

fn required_date(args: &Row, key: &str) -> Result<NaiveDate> {
    match date_of(args, key) {
        Some(date) => Ok(date),
        None => throw(format!("{key} is required")),
    }
}

const TOOL: &str = "erpnext.accounts.doctype.bank_reconciliation_tool.bank_reconciliation_tool";
const BANK_ACCOUNT: &str = "erpnext.accounts.doctype.bank_account.bank_account";
const TRANSACTION: &str = "erpnext.accounts.doctype.bank_transaction.bank_transaction";

/// Argumen daftar: array atau teks JSON (`frappe.parse_json`).
fn list_arg(args: &Row, key: &str) -> Result<Vec<Value>> {
    match args.get(key) {
        Some(Value::Array(items)) => Ok(items.clone()),
        Some(Value::String(text)) if !text.is_empty() => Ok(frappe_core::meta::serde_json::from_str(text)?),
        _ => Ok(Vec::new()),
    }
}

/// Voucher baru dari transaksi bank: tulis transaksinya dan baca pihaknya (`require_party_permission`).
fn require_new_voucher(ctx: &mut Ctx<'_>, transaction: &str, args: &Row) -> Result<()> {
    require(ctx, BankTransaction::DOCTYPE, Perm::Write, transaction)?;
    let (party_type, party) = (arg(args, "party_type"), arg(args, "party"));
    if !party.is_empty() && ctx.registry.has(party_type) {
        require(ctx, party_type, Perm::Read, party)?;
    }
    if flag(args, "allow_edit") {
        return throw("Editing the voucher before submission is not supported yet");
    }
    Ok(())
}

fn match_json(m: &Match) -> Value {
    json!({
        "rank": m.rank,
        "doctype": m.doctype,
        "name": m.name,
        "paid_amount": number(m.paid_amount),
        "reference_no": m.reference_no,
        "reference_date": date_value(m.reference_date),
        "party": m.party,
        "party_type": m.party_type,
        "posting_date": date_value(m.posting_date),
        "currency": m.currency,
    })
}

/// Endpoint whitelist Bank Transaction, Bank Reconciliation Tool, dan Bank Account, dengan cek permission yang
/// sama dengan Python (tingkat baris pada daftar belum disaring User Permission).
pub fn register(reg: &mut Registry) {
    reg.whitelist(
        &format!("{TRANSACTION}.get_doctypes_for_bank_reconciliation"),
        Method::new(|_: &mut Ctx<'_>, _: Row| Ok(RECONCILIATION_DOCTYPES.to_vec())),
    );
    reg.whitelist(
        &format!("{TRANSACTION}.unreconcile_transaction"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let name = arg(&args, "transaction_name");
            require(ctx, BankTransaction::DOCTYPE, Perm::Write, name)?;
            unreconcile_transaction(ctx, name)
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{TRANSACTION}.unreconcile_transaction_entry"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let name = arg(&args, "bank_transaction_id");
            require(ctx, BankTransaction::DOCTYPE, Perm::Write, name)?;
            unreconcile_transaction_entry(ctx, name, arg(&args, "voucher_type"), arg(&args, "voucher_id"))?;
            Ok(json!({"success": true}))
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{TOOL}.get_bank_transactions"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, BankTransaction::DOCTYPE, Perm::Read, "")?;
            get_bank_transactions(
                ctx,
                arg(&args, "bank_account"),
                date_of(&args, "from_date"),
                date_of(&args, "to_date"),
                flag(&args, "all_transactions"),
            )
        }),
    );
    reg.whitelist(
        &format!("{TOOL}.get_account_balance"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let account = arg(&args, "bank_account");
            require(ctx, "Bank Account", Perm::Read, account)?;
            let till = required_date(&args, "till_date")?;
            get_account_balance(ctx, account, till, arg(&args, "company"))
        }),
    );
    reg.whitelist(
        &format!("{TOOL}.get_account_opening_balance"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let account = arg(&args, "bank_account");
            require(ctx, "Bank Account", Perm::Read, account)?;
            let till = required_date(&args, "till_date")?;
            get_account_opening_balance(ctx, account, till)
        }),
    );
    reg.whitelist(
        &format!("{TOOL}.update_bank_transaction"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let name = arg(&args, "bank_transaction_name");
            require(ctx, BankTransaction::DOCTYPE, Perm::Write, name)?;
            update_bank_transaction(
                ctx,
                name,
                arg(&args, "reference_number"),
                Some(arg(&args, "party_type")),
                Some(arg(&args, "party")),
            )?;
            Ok(vec![row_of(ctx, BankTransaction::DOCTYPE, name)?])
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{TOOL}.get_linked_payments"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let name = arg(&args, "bank_transaction_name");
            require(ctx, BankTransaction::DOCTYPE, Perm::Read, name)?;
            let filter = MatchFilter {
                document_types: list_arg(&args, "document_types")?
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect(),
                from_date: date_of(&args, "from_date"),
                to_date: date_of(&args, "to_date"),
                filter_by_reference_date: flag(&args, "filter_by_reference_date"),
                from_reference_date: date_of(&args, "from_reference_date"),
                to_reference_date: date_of(&args, "to_reference_date"),
                require_reference: false,
            };
            Ok(get_linked_payments(ctx, name, &filter)?
                .iter()
                .map(match_json)
                .collect::<Vec<_>>())
        }),
    );
    reg.whitelist(
        &format!("{TOOL}.reconcile_vouchers"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let name = arg(&args, "bank_transaction_name");
            require(ctx, BankTransaction::DOCTYPE, Perm::Write, name)?;
            let mut vouchers = Vec::new();
            for voucher in list_arg(&args, "vouchers")? {
                let of = |key: &str| voucher.get(key).and_then(Value::as_str).unwrap_or("").to_string();
                let (doctype, document) = (of("payment_doctype"), of("payment_name"));
                if RECONCILIATION_DOCTYPES.contains(&doctype.as_str()) || doctype == BankTransaction::DOCTYPE
                {
                    require(ctx, &doctype, Perm::Write, &document)?;
                }
                vouchers.push((doctype, document));
            }
            reconcile_vouchers(ctx, name, &vouchers, flag(&args, "is_new_voucher"))
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{TOOL}.create_journal_entry_bts"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let name = arg(&args, "bank_transaction_name");
            require_new_voucher(ctx, name, &args)?;
            let journal = JournalArgs {
                second_account: arg(&args, "second_account").to_string(),
                reference_number: optional(arg(&args, "reference_number")),
                reference_date: date_of(&args, "reference_date"),
                posting_date: date_of(&args, "posting_date"),
                entry_type: optional(arg(&args, "entry_type")),
                mode_of_payment: optional(arg(&args, "mode_of_payment")),
                party_type: optional(arg(&args, "party_type")),
                party: optional(arg(&args, "party")),
            };
            create_journal_entry(ctx, name, &journal)?;
            row_of(ctx, BankTransaction::DOCTYPE, name)
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{TOOL}.create_payment_entry_bts"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let name = arg(&args, "bank_transaction_name");
            require_new_voucher(ctx, name, &args)?;
            let payment = PaymentArgs {
                party_type: arg(&args, "party_type").to_string(),
                party: arg(&args, "party").to_string(),
                reference_number: optional(arg(&args, "reference_number")),
                reference_date: date_of(&args, "reference_date"),
                posting_date: date_of(&args, "posting_date"),
                mode_of_payment: optional(arg(&args, "mode_of_payment")),
                cost_center: optional(arg(&args, "cost_center")),
            };
            create_payment_entry(ctx, name, &payment)?;
            row_of(ctx, BankTransaction::DOCTYPE, name)
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{TOOL}.get_older_unreconciled_transactions"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let account = arg(&args, "bank_account");
            require(ctx, BankTransaction::DOCTYPE, Perm::Read, "")?;
            let from = required_date(&args, "from_date")?;
            let (count, oldest) = get_older_unreconciled_transactions(ctx, account, from)?;
            Ok(json!({"count": count, "oldest_date": date_value(oldest)}))
        })
        .methods(&["GET"]),
    );
    reg.whitelist(
        &format!("{TOOL}.update_clearance_date"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, "Bank Clearance", Perm::Write, "")?;
            let doctype = arg(&args, "payment_document");
            let name = arg(&args, "payment_entry");
            if RECONCILIATION_DOCTYPES.contains(&doctype) {
                require(ctx, doctype, Perm::Write, name)?;
            }
            let account = arg(&args, "account");
            require(ctx, "Account", Perm::Read, account)?;
            let clearance = date_of(&args, "clearance_date");
            update_voucher_clearance_date(ctx, doctype, name, account, clearance)
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{TOOL}.clear_clearing_date"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, "Bank Clearance", Perm::Write, "")?;
            clear_clearing_date(ctx, arg(&args, "voucher_type"), arg(&args, "voucher_name"))
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{BANK_ACCOUNT}.get_list"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, "Bank Account", Perm::Read, "")?;
            bank_account_list(ctx, arg(&args, "company"), flag(&args, "show_disabled"))
        })
        .methods(&["GET"]),
    );
    reg.whitelist(
        &format!("{BANK_ACCOUNT}.get_bank_account_details"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let account = arg(&args, "bank_account");
            require(ctx, "Bank Account", Perm::Read, account)?;
            let row = row_of(ctx, "Bank Account", account)?;
            Ok(json!({
                "account": row.get("account"),
                "bank": row.get("bank"),
                "bank_account_no": row.get("bank_account_no"),
            }))
        }),
    );
    reg.whitelist(
        &format!("{BANK_ACCOUNT}.get_closing_balance_as_per_statement"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, "Bank Account Balance", Perm::Read, "")?;
            let date = required_date(&args, "date")?;
            let (balance, date) = closing_balance_as_per_statement(ctx, arg(&args, "bank_account"), date)?;
            Ok(json!({"balance": number(balance), "date": date_value(date)}))
        })
        .methods(&["GET"]),
    );
    reg.whitelist(
        &format!("{BANK_ACCOUNT}.set_closing_balance_as_per_statement"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let account = arg(&args, "bank_account");
            require(ctx, "Bank Account", Perm::Write, account)?;
            let date = required_date(&args, "date")?;
            set_closing_balance_as_per_statement(ctx, account, date, num(&args, "balance"))
        })
        .methods(&["POST"]),
    );
}
