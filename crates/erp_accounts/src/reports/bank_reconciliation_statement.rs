//! Laporan Bank Reconciliation Statement (ACC-07-010). Port `bank_reconciliation_statement.py`: entri bank yang
//! belum (atau sesudah tanggal laporan baru) clearance, dan saldo rekening koran menurut perhitungan.

use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::Value;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use crate::bank::{date_of, date_value, num, submitted, submitted_with};
use crate::bank_reconciliation::balance_on;
use crate::common::{flag, json, row_of, text, throw};

/// Satu entri yang belum tercermin di rekening koran.
#[derive(Debug, Clone, Default)]
struct Entry {
    document: &'static str,
    name: String,
    posting_date: Option<NaiveDate>,
    debit: f64,
    credit: f64,
    against: String,
    reference_no: String,
    ref_date: Option<NaiveDate>,
    clearance_date: Option<NaiveDate>,
    currency: String,
}

struct Scope<'a> {
    account: &'a str,
    company: &'a str,
    report_date: NaiveDate,
    finance_book: &'a str,
    bank_in_company_currency: bool,
}

impl Scope<'_> {
    /// Diposting sampai tanggal laporan dan belum clearance pada tanggal itu.
    fn outstanding(&self, posting: &Row, clearance: &Row) -> bool {
        date_of(posting, "posting_date").is_some_and(|d| d <= self.report_date)
            && date_of(clearance, "clearance_date").is_none_or(|d| d > self.report_date)
    }

    /// Clearance sudah lewat padahal posting sesudah tanggal laporan.
    fn wrongly_cleared(&self, posting: &Row) -> bool {
        date_of(posting, "posting_date").is_some_and(|d| d > self.report_date)
            && date_of(posting, "clearance_date").is_some_and(|d| d <= self.report_date)
    }

    fn book_matches(&self, row: &Row) -> bool {
        let book = text(row, "finance_book");
        book.is_empty() || book == self.finance_book
    }

    fn invoice_amount(&self, row: &Row) -> f64 {
        num(
            row,
            if self.bank_in_company_currency {
                "base_paid_amount"
            } else {
                "paid_amount"
            },
        )
    }
}

fn pe_after_tax(row: &Row, after_tax: &str, plain: &str) -> f64 {
    if num(row, after_tax) != 0.0 {
        num(row, after_tax)
    } else {
        num(row, plain)
    }
}

fn entries(ctx: &mut Ctx<'_>, scope: &Scope<'_>, include_pos: bool) -> Result<(Vec<Entry>, f64)> {
    let mut out = Vec::new();
    let mut not_reflected = 0.0;
    // Journal Entry
    for line in ctx.store.find(
        "Journal Entry Account",
        &[("account", Value::from(scope.account))],
    )? {
        let entry = row_of(ctx, "Journal Entry", text(&line, "parent"))?;
        if !submitted(&entry)
            || text(&entry, "company") != scope.company
            || !scope.book_matches(&entry)
            || text(&entry, "is_opening") == "Yes"
        {
            continue;
        }
        let debit = num(&line, "debit_in_account_currency");
        let credit = num(&line, "credit_in_account_currency");
        if scope.wrongly_cleared(&entry) {
            not_reflected += debit - credit;
        }
        if scope.outstanding(&entry, &entry) {
            out.push(Entry {
                document: "Journal Entry",
                name: text(&entry, "name").into(),
                posting_date: date_of(&entry, "posting_date"),
                debit,
                credit,
                against: text(&line, "against_account").into(),
                reference_no: text(&entry, "cheque_no").into(),
                ref_date: date_of(&entry, "cheque_date"),
                clearance_date: date_of(&entry, "clearance_date"),
                currency: text(&line, "account_currency").into(),
            });
        }
    }
    // Payment Entry
    for entry in submitted_with(ctx, "Payment Entry", &["paid_from", "paid_to"], scope.account)? {
        if text(&entry, "company") != scope.company {
            continue;
        }
        let to = text(&entry, "paid_to") == scope.account;
        let received = pe_after_tax(&entry, "received_amount_after_tax", "received_amount");
        let paid = pe_after_tax(&entry, "paid_amount_after_tax", "paid_amount");
        if scope.wrongly_cleared(&entry) {
            not_reflected += if to { received } else { -paid };
        }
        if scope.outstanding(&entry, &entry) {
            let party = text(&entry, "party");
            let from = text(&entry, "paid_from") == scope.account;
            out.push(Entry {
                document: "Payment Entry",
                name: text(&entry, "name").into(),
                posting_date: date_of(&entry, "posting_date"),
                debit: if to { received } else { 0.0 },
                credit: if from { paid } else { 0.0 },
                against: if party.is_empty() {
                    text(&entry, if from { "paid_to" } else { "paid_from" }).into()
                } else {
                    party.into()
                },
                reference_no: text(&entry, "reference_no").into(),
                ref_date: date_of(&entry, "reference_date"),
                clearance_date: date_of(&entry, "clearance_date"),
                currency: text(
                    &entry,
                    if to {
                        "paid_to_account_currency"
                    } else {
                        "paid_from_account_currency"
                    },
                )
                .into(),
            });
        }
    }
    let currency = text(&row_of(ctx, "Account", scope.account)?, "account_currency").to_string();
    // Pembayaran POS
    if include_pos && ctx.registry.has("Sales Invoice Payment") {
        for line in ctx.store.find(
            "Sales Invoice Payment",
            &[("account", Value::from(scope.account))],
        )? {
            let invoice = row_of(ctx, "Sales Invoice", text(&line, "parent"))?;
            if !submitted(&invoice)
                || text(&invoice, "company") != scope.company
                || !scope.outstanding(&invoice, &line)
            {
                continue;
            }
            let field = if scope.bank_in_company_currency {
                "base_amount"
            } else {
                "amount"
            };
            out.push(Entry {
                document: "Sales Invoice",
                name: text(&invoice, "name").into(),
                posting_date: date_of(&invoice, "posting_date"),
                debit: num(&line, field),
                against: text(&invoice, "debit_to").into(),
                clearance_date: date_of(&line, "clearance_date"),
                currency: currency.clone(),
                ..Entry::default()
            });
        }
    }
    // Purchase Invoice lunas
    for invoice in submitted_with(ctx, "Purchase Invoice", &["cash_bank_account"], scope.account)? {
        if !flag(&invoice, "is_paid") || text(&invoice, "company") != scope.company {
            continue;
        }
        let amount = scope.invoice_amount(&invoice);
        if scope.wrongly_cleared(&invoice) {
            not_reflected -= amount;
        }
        if scope.outstanding(&invoice, &invoice) {
            out.push(Entry {
                document: "Purchase Invoice",
                name: text(&invoice, "name").into(),
                posting_date: date_of(&invoice, "posting_date"),
                debit: (-amount).max(0.0),
                credit: amount.max(0.0),
                against: text(&invoice, "supplier").into(),
                reference_no: text(&invoice, "bill_no").into(),
                ref_date: date_of(&invoice, "posting_date"),
                clearance_date: date_of(&invoice, "clearance_date"),
                currency: currency.clone(),
            });
        }
    }
    out.sort_by_key(|e| e.posting_date);
    Ok((out, not_reflected))
}

fn scope_of<'a>(
    ctx: &mut Ctx<'_>,
    account: &'a str,
    company: &'a str,
    report_date: NaiveDate,
    finance_book: &'a str,
) -> Result<Scope<'a>> {
    let bank = text(&row_of(ctx, "Account", account)?, "account_currency").to_string();
    let base = text(&row_of(ctx, "Company", company)?, "default_currency").to_string();
    Ok(Scope {
        account,
        company,
        report_date,
        finance_book,
        bank_in_company_currency: bank == base,
    })
}

/// Saldo rekening koran: saldo GL dikurangi debit dan ditambah kredit yang belum clearance, ditambah entri yang
/// salah clearance.
pub(crate) fn statement_balance(
    ctx: &mut Ctx<'_>,
    account: &str,
    report_date: NaiveDate,
    company: &str,
    balance_as_per_system: f64,
) -> Result<f64> {
    let scope = scope_of(ctx, account, company, report_date, "")?;
    let (rows, not_reflected) = entries(ctx, &scope, true)?;
    let debit: f64 = rows.iter().map(|e| e.debit).sum();
    let credit: f64 = rows.iter().map(|e| e.credit).sum();
    Ok(balance_as_per_system - debit + credit + not_reflected)
}

fn columns() -> Vec<Column> {
    let column = |fieldname: &str, label: &str, fieldtype: &str, options: Option<&str>, width: u32| {
        let mut c = Column::new(fieldname, label, fieldtype);
        c.options = options.map(str::to_string);
        c.width = Some(width);
        c
    };
    vec![
        column("posting_date", "Posting Date", "Date", None, 90),
        column(
            "payment_document",
            "Payment Document Type",
            "Link",
            Some("DocType"),
            220,
        ),
        column(
            "payment_entry",
            "Payment Document",
            "Dynamic Link",
            Some("payment_document"),
            220,
        ),
        column("debit", "Debit", "Currency", Some("account_currency"), 120),
        column("credit", "Credit", "Currency", Some("account_currency"), 120),
        column("against_account", "Against Account", "Link", Some("Account"), 200),
        column("reference_no", "Reference", "Data", None, 100),
        column("ref_date", "Ref Date", "Date", None, 110),
        column("clearance_date", "Clearance Date", "Date", None, 110),
        column("account_currency", "Currency", "Link", Some("Currency"), 100),
    ]
}

fn balance_row(label: &str, amount: f64, currency: &str) -> Row {
    let mut row = Row::new();
    row.insert("payment_entry".into(), Value::from(label));
    row.insert("debit".into(), json(if amount > 0.0 { amount } else { 0.0 }));
    row.insert(
        "credit".into(),
        json(if amount > 0.0 { 0.0 } else { amount.abs() }),
    );
    row.insert("account_currency".into(), Value::from(currency));
    row
}

/// `execute(filters)`.
pub fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let account = text(filters, "account").to_string();
    let mut result = ReportResult {
        columns: columns(),
        ..ReportResult::default()
    };
    if account.is_empty() {
        return Ok(result);
    }
    let row = row_of(ctx, "Account", &account)?;
    let company = text(filters, "company").to_string();
    if !matches!(text(&row, "account_type"), "Bank" | "Cash")
        || flag(&row, "is_group")
        || flag(&row, "disabled")
        || (!company.is_empty() && text(&row, "company") != company)
    {
        let shown = if company.is_empty() {
            text(&row, "company")
        } else {
            company.as_str()
        };
        return throw(format!(
            "<strong>{account}</strong> must be an enabled Bank or Cash account of Company <strong>{shown}</strong> that is not a group"
        ));
    }
    let Some(report_date) = date_of(filters, "report_date") else {
        return throw("Report Date is required");
    };
    let currency = text(&row, "account_currency").to_string();
    let finance_book = text(filters, "finance_book").to_string();
    let scope = scope_of(ctx, &account, &company, report_date, &finance_book)?;
    let (rows, not_reflected) = entries(ctx, &scope, flag(filters, "include_pos_transactions"))?;
    let book = Some(finance_book.as_str()).filter(|b| !b.is_empty());
    let balance = balance_on(ctx, &account, report_date, book)?;
    let debit: f64 = rows.iter().map(|e| e.debit).sum();
    let credit: f64 = rows.iter().map(|e| e.credit).sum();
    for e in rows {
        let mut row = Row::new();
        let value = |v: &str| if v.is_empty() { Value::Null } else { Value::from(v) };
        row.insert("payment_document".into(), Value::from(e.document));
        row.insert("payment_entry".into(), Value::from(e.name.as_str()));
        row.insert("posting_date".into(), date_value(e.posting_date));
        row.insert("debit".into(), json(e.debit));
        row.insert("credit".into(), json(e.credit));
        row.insert("against_account".into(), value(&e.against));
        row.insert("reference_no".into(), value(&e.reference_no));
        row.insert("ref_date".into(), date_value(e.ref_date));
        row.insert("clearance_date".into(), date_value(e.clearance_date));
        row.insert("account_currency".into(), value(&e.currency));
        result.result.push(row);
    }
    result.result.push(balance_row(
        "Bank Statement balance as per General Ledger",
        balance,
        &currency,
    ));
    result.result.push(Row::new());
    let mut outstanding = Row::new();
    outstanding.insert(
        "payment_entry".into(),
        Value::from("Outstanding Cheques and Deposits to clear"),
    );
    outstanding.insert("debit".into(), json(debit));
    outstanding.insert("credit".into(), json(credit));
    outstanding.insert("account_currency".into(), Value::from(currency.as_str()));
    result.result.push(outstanding);
    result.result.push(balance_row(
        "Cheques and Deposits incorrectly cleared",
        not_reflected,
        &currency,
    ));
    result.result.push(Row::new());
    result.result.push(balance_row(
        "Calculated Bank Statement balance",
        balance - debit + credit + not_reflected,
        &currency,
    ));
    Ok(result)
}
