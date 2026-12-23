//! Bank Clearance Summary (ACC-07-009): voucher yang diposting ke satu akun kas/bank dalam satu periode beserta
//! tanggal clearance-nya. Port `report/bank_clearance_summary/bank_clearance_summary.py`.

use std::cmp::Reverse;

use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::Value;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Result};

use super::{date, get, num, number, on, throw, validate_date_range};
use crate::common::{require, row_of};
use crate::{JournalEntry, PaymentEntry};

struct Entry {
    doctype: &'static str,
    name: String,
    posting_date: Option<NaiveDate>,
    cheque_no: String,
    clearance_date: Option<NaiveDate>,
    against: String,
    amount: f64,
}

struct Period {
    account: String,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
}

impl Period {
    fn includes(&self, voucher: &Row) -> bool {
        num(voucher, "docstatus") == 1.0
            && date(voucher, "posting_date")
                .is_some_and(|d| self.from.is_none_or(|f| d >= f) && self.to.is_none_or(|t| d <= t))
    }
}

/// Urutan per jenis voucher: tanggal posting lalu nama, keduanya menurun.
fn newest_first(entries: &mut [Entry]) {
    entries.sort_by(|a, b| Reverse((a.posting_date, &a.name)).cmp(&Reverse((b.posting_date, &b.name))));
}

fn journals(ctx: &mut Ctx<'_>, period: &Period) -> Result<Vec<Entry>> {
    let lines = ctx.store.find(
        "Journal Entry Account",
        &[("account", Value::from(period.account.as_str()))],
    )?;
    let mut out = Vec::new();
    for line in lines {
        let entry = row_of(ctx, JournalEntry::DOCTYPE, get(&line, "parent"))?;
        if !period.includes(&entry) || !matches!(get(&entry, "is_opening"), "No" | "") {
            continue;
        }
        out.push(Entry {
            doctype: JournalEntry::DOCTYPE,
            name: get(&entry, "name").into(),
            posting_date: date(&entry, "posting_date"),
            cheque_no: get(&entry, "cheque_no").into(),
            clearance_date: date(&entry, "clearance_date"),
            against: get(&line, "against_account").into(),
            amount: num(&line, "debit_in_account_currency") - num(&line, "credit_in_account_currency"),
        });
    }
    Ok(out)
}

fn payments(ctx: &mut Ctx<'_>, period: &Period) -> Result<Vec<Entry>> {
    let mut out = Vec::new();
    for r in ctx
        .store
        .find(PaymentEntry::DOCTYPE, &[("docstatus", Value::from(1))])?
    {
        let paid_from = get(&r, "paid_from") == period.account;
        if (!paid_from && get(&r, "paid_to") != period.account) || !period.includes(&r) {
            continue;
        }
        out.push(Entry {
            doctype: PaymentEntry::DOCTYPE,
            name: get(&r, "name").into(),
            posting_date: date(&r, "posting_date"),
            cheque_no: get(&r, "reference_no").into(),
            clearance_date: date(&r, "clearance_date"),
            against: get(&r, "party").into(),
            amount: if paid_from {
                -num(&r, "paid_amount_after_tax")
            } else {
                num(&r, "received_amount_after_tax")
            },
        });
    }
    Ok(out)
}

/// `get_amount_in_bank_currency`.
fn bank_amount(invoice: &Row, currency: &str, amount: f64, base_amount: f64) -> f64 {
    if get(invoice, "currency") == currency {
        amount
    } else {
        base_amount
    }
}

fn purchase_invoices(ctx: &mut Ctx<'_>, period: &Period, currency: &str) -> Result<Vec<Entry>> {
    if !ctx.registry.has("Purchase Invoice") {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for r in ctx.store.find(
        "Purchase Invoice",
        &[("cash_bank_account", Value::from(period.account.as_str()))],
    )? {
        if !on(&r, "is_paid") || !period.includes(&r) {
            continue;
        }
        out.push(Entry {
            doctype: "Purchase Invoice",
            name: get(&r, "name").into(),
            posting_date: date(&r, "posting_date"),
            cheque_no: get(&r, "bill_no").into(),
            clearance_date: date(&r, "clearance_date"),
            against: get(&r, "supplier").into(),
            amount: -bank_amount(&r, currency, num(&r, "paid_amount"), num(&r, "base_paid_amount")),
        });
    }
    Ok(out)
}

fn pos_payments(ctx: &mut Ctx<'_>, period: &Period, currency: &str) -> Result<Vec<Entry>> {
    if !ctx.registry.has("Sales Invoice Payment") {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for line in ctx.store.find(
        "Sales Invoice Payment",
        &[("account", Value::from(period.account.as_str()))],
    )? {
        let invoice = row_of(ctx, "Sales Invoice", get(&line, "parent"))?;
        if !period.includes(&invoice) {
            continue;
        }
        out.push(Entry {
            doctype: "Sales Invoice",
            name: get(&invoice, "name").into(),
            posting_date: date(&invoice, "posting_date"),
            cheque_no: get(&line, "reference_no").into(),
            clearance_date: date(&line, "clearance_date"),
            against: get(&invoice, "customer").into(),
            amount: bank_amount(
                &invoice,
                currency,
                num(&line, "amount"),
                num(&line, "base_amount"),
            ),
        });
    }
    Ok(out)
}

fn columns() -> Vec<Column> {
    [
        (
            "payment_document_type",
            "Payment Document Type",
            "Link",
            "DocType",
            130,
        ),
        (
            "payment_entry",
            "Payment Entry",
            "Dynamic Link",
            "payment_document_type",
            140,
        ),
        ("posting_date", "Posting Date", "Date", "", 120),
        ("cheque_no", "Cheque/Reference No", "Data", "", 120),
        ("clearance_date", "Clearance Date", "Date", "", 120),
        ("against", "Against Account", "Link", "Account", 200),
        ("amount", "Amount", "Currency", "", 120),
    ]
    .into_iter()
    .map(|(fieldname, label, fieldtype, options, width)| Column {
        fieldname: fieldname.into(),
        label: label.into(),
        fieldtype: fieldtype.into(),
        options: Some(options.to_string()).filter(|o| !o.is_empty()),
        width: Some(width),
        ..Column::default()
    })
    .collect()
}

/// `execute`.
pub fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let account = get(filters, "account").to_string();
    let mut currency = String::new();
    if !account.is_empty() {
        require(ctx, "Account", Perm::Read, &account)?;
        let row = row_of(ctx, "Account", &account)?;
        if !matches!(get(&row, "account_type"), "Bank" | "Cash") || on(&row, "is_group") {
            return throw(format!(
                "{account} must be a Bank or Cash account that is not a group"
            ));
        }
        currency = get(&row, "account_currency").to_string();
    }
    let period = Period {
        account,
        from: date(filters, "from_date"),
        to: date(filters, "to_date"),
    };
    let mut entries = Vec::new();
    for mut group in [
        journals(ctx, &period)?,
        payments(ctx, &period)?,
        purchase_invoices(ctx, &period, &currency)?,
        pos_payments(ctx, &period, &currency)?,
    ] {
        newest_first(&mut group);
        entries.append(&mut group);
    }
    // Urut tanggal (stabil): pada tanggal sama urutan jenis voucher dipertahankan.
    entries.sort_by_key(|e| e.posting_date);
    let day = |d: Option<NaiveDate>| d.map_or(Value::Null, |d| Value::from(d.to_string()));
    let result = entries
        .into_iter()
        .map(|e| {
            let mut row = Row::new();
            row.insert("payment_document_type".into(), Value::from(e.doctype));
            row.insert("payment_entry".into(), Value::from(e.name));
            row.insert("posting_date".into(), day(e.posting_date));
            row.insert("cheque_no".into(), Value::from(e.cheque_no));
            row.insert("clearance_date".into(), day(e.clearance_date));
            row.insert("against".into(), Value::from(e.against));
            row.insert("amount".into(), number(e.amount));
            row
        })
        .collect();
    Ok(ReportResult {
        columns: columns(),
        result,
        ..ReportResult::default()
    })
}
