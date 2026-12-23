//! Payment Schedule invoice: port bagian `accounts/services/payment_schedule.py` yang dipakai Sales Invoice dan
//! Purchase Invoice. Dipakai Dunning dan laporan AR/AP per payment term.
//!
//! Belum: termin dari Sales/Purchase Order (`automatically_fetch_payment_terms`), uang muka, pembaruan
//! `paid_amount` termin saat pembayaran, dan `validate_due_date` terhadap template.

use std::collections::HashSet;

use frappe_core::meta::chrono::{Datelike, Days, Months, NaiveDate};
use frappe_core::meta::serde_json::Value;
use frappe_core::num::{cint, flt};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use crate::PaymentSchedule;
use crate::common::{Money, decimal, float, set, text, throw};

/// Nilai invoice yang dibagi ke termin.
pub(crate) struct Totals {
    pub grand_total: f64,
    pub base_grand_total: f64,
    pub conversion_rate: f64,
    /// `bill_date` atau `posting_date`.
    pub posting_date: NaiveDate,
    pub due_date: NaiveDate,
}

fn last_day(date: NaiveDate) -> NaiveDate {
    let next = date
        .with_day(1)
        .and_then(|d| d.checked_add_months(Months::new(1)));
    next.and_then(|d| d.checked_sub_days(Days::new(1)))
        .unwrap_or(date)
}

fn add_days(date: NaiveDate, days: i64) -> NaiveDate {
    let step = Days::new(days.unsigned_abs());
    let moved = if days < 0 {
        date.checked_sub_days(step)
    } else {
        date.checked_add_days(step)
    };
    moved.unwrap_or(date)
}

/// `get_due_date` / `get_discount_date` satu termin.
fn term_date(basis: &str, date: NaiveDate, days_or_months: i64) -> Option<NaiveDate> {
    match basis {
        "Day(s) after invoice date" => Some(add_days(date, days_or_months)),
        "Day(s) after the end of the invoice month" => Some(add_days(last_day(date), days_or_months)),
        "Month(s) after the end of the invoice month" => date
            .checked_add_months(Months::new(u32::try_from(days_or_months).unwrap_or(0)))
            .map(last_day),
        _ => None,
    }
}

/// `_get_payment_terms`: termin dari Payment Terms Template.
fn from_template(ctx: &mut Ctx<'_>, template: &str, totals: &Totals) -> Result<Vec<PaymentSchedule>> {
    let mut terms: Vec<Row> = ctx.store.find(
        "Payment Terms Template Detail",
        &[("parent", Value::from(template))],
    )?;
    terms.sort_by_key(|r| r.get("idx").map_or(0, |v| cint(v, 0)));
    if terms.is_empty() {
        return throw(format!("Payment Terms Template {template} has no terms"));
    }
    let mut out = Vec::new();
    for term in terms {
        let value = |key: &str| Some(text(&term, key).to_string()).filter(|v| !v.is_empty());
        let whole = |key: &str| term.get(key).map_or(0, |v| cint(v, 0));
        let number = |key: &str| term.get(key).map_or(0.0, |v| float(flt(v)));
        let basis = text(&term, "due_date_based_on");
        let amount = if basis.starts_with("Month") {
            whole("credit_months")
        } else {
            whole("credit_days")
        };
        let due = term_date(basis, totals.posting_date, amount)
            .unwrap_or(totals.posting_date)
            .max(totals.posting_date);
        let discount = number("discount");
        let validity = text(&term, "discount_validity_based_on");
        let discount_date = if discount == 0.0 {
            None
        } else {
            term_date(validity, totals.posting_date, whole("discount_validity"))
        };
        out.push(PaymentSchedule {
            payment_term: value("payment_term"),
            description: value("description"),
            mode_of_payment: value("mode_of_payment"),
            due_date_based_on: value("due_date_based_on"),
            discount_validity_based_on: value("discount_validity_based_on"),
            discount_type: value("discount_type"),
            discount: decimal(discount),
            discount_date,
            discount_validity: whole("discount_validity"),
            credit_days: whole("credit_days"),
            credit_months: whole("credit_months"),
            invoice_portion: decimal(number("invoice_portion")),
            due_date: Some(due),
            ..PaymentSchedule::default()
        });
    }
    Ok(out)
}

fn validate_dates(rows: &[PaymentSchedule]) -> Result<()> {
    let mut seen = HashSet::new();
    let mut duplicates = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let idx = i + 1;
        if let (Some(discount), Some(due)) = (row.discount_date, row.due_date) {
            if !row.discount.is_zero() && discount > due {
                return throw(format!("Row {idx}: Discount Date cannot be after Due Date"));
            }
        }
        if let Some(due) = row.due_date {
            if !seen.insert(due) {
                duplicates.push(format!("{due} in row {idx}"));
            }
        }
    }
    if duplicates.is_empty() {
        return Ok(());
    }
    throw(format!(
        "Rows with duplicate due dates in other rows were found: <br>{}",
        duplicates.join("<br>")
    ))
}

/// `validate_invoice_documents_schedule`: isi termin bila kosong, hitung nilainya, dan kembalikan due date invoice.
pub(crate) fn apply(
    ctx: &mut Ctx<'_>,
    rows: &mut Vec<PaymentSchedule>,
    template: Option<&str>,
    totals: &Totals,
) -> Result<NaiveDate> {
    validate_dates(rows)?;
    if rows.is_empty() {
        match template.filter(|t| !t.is_empty()) {
            Some(template) => *rows = from_template(ctx, template, totals)?,
            None => rows.push(PaymentSchedule {
                due_date: Some(totals.due_date.max(totals.posting_date)),
                invoice_portion: 100.into(),
                ..PaymentSchedule::default()
            }),
        }
        validate_dates(rows)?;
    }
    let money = Money::of(ctx);
    let (mut total, mut base_total) = (0.0, 0.0);
    for row in rows.iter_mut() {
        let portion = float(row.invoice_portion);
        if portion != 0.0 {
            row.payment_amount = decimal(money.flt(totals.grand_total * portion / 100.0));
            row.base_payment_amount = decimal(money.flt(totals.base_grand_total * portion / 100.0));
        } else {
            row.base_payment_amount = decimal(money.flt(float(row.payment_amount) * totals.conversion_rate));
        }
        row.outstanding = row.payment_amount;
        row.base_outstanding = row.base_payment_amount;
        if set(&row.discount_type).is_none() {
            row.discount_type = Some("Percentage".into());
        }
        total += float(row.payment_amount);
        base_total += float(row.base_payment_amount);
    }
    if (money.flt(total) - money.flt(totals.grand_total)).abs() > 0.1
        || (money.flt(base_total) - money.flt(totals.base_grand_total)).abs() > 0.1
    {
        return throw("Total Payment Amount in Payment Schedule must be equal to Grand / Rounded Total");
    }
    Ok(rows
        .iter()
        .filter_map(|r| r.due_date)
        .max()
        .unwrap_or(totals.due_date))
}
