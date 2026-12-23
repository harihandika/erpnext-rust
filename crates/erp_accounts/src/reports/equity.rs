//! Share Ledger (ACC-07-050), Share Balance (ACC-07-049), Sales Partners Commission (ACC-07-046), dan Cheques
//! and Deposits Incorrectly Cleared (ACC-07-015).

use std::collections::BTreeMap;

use frappe_core::meta::serde_json::Value;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Result};

use super::{company_currency, date, get, num, number, on, throw, validate_date_range};
use crate::common::permitted;

/// Kolom dari `(fieldname, label, fieldtype, options, width)`.
fn columns(specs: &[(&str, &str, &str, &str, u32)]) -> Vec<Column> {
    specs
        .iter()
        .map(|(fieldname, label, fieldtype, options, width)| Column {
            fieldname: (*fieldname).into(),
            label: (*label).into(),
            fieldtype: (*fieldtype).into(),
            options: Some((*options).to_string()).filter(|o| !o.is_empty()),
            width: Some(*width),
            ..Column::default()
        })
        .collect()
}

fn row(values: Vec<(&str, Value)>) -> Row {
    values.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

fn text_value(source: &Row, key: &str) -> Value {
    Value::from(get(source, key))
}

/// Share Transfer tersubmit sampai `date` yang melibatkan pemegang saham, urut tanggal lalu waktu buat.
fn transfers(ctx: &mut Ctx<'_>, filters: &Row, involved: impl Fn(&Row) -> bool) -> Result<Vec<Row>> {
    let until = date(filters, "date");
    let mut rows: Vec<Row> = ctx
        .store
        .find("Share Transfer", &[("docstatus", Value::from(1))])?
        .into_iter()
        .filter(|r| date(r, "date") <= until && involved(r))
        .collect();
    rows.sort_by(|a, b| (date(a, "date"), get(a, "creation")).cmp(&(date(b, "date"), get(b, "creation"))));
    Ok(rows)
}

pub fn share_ledger(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    if get(filters, "date").is_empty() {
        return throw("Please select date");
    }
    let columns = columns(&[
        ("shareholder", "Shareholder", "Link", "Shareholder", 150),
        ("date", "Date", "Date", "", 100),
        ("transfer_type", "Transfer Type", "Data", "", 140),
        ("share_type", "Share Type", "Data", "", 90),
        ("no_of_shares", "No of Shares", "Data", "", 90),
        ("rate", "Rate", "Currency", "", 90),
        ("amount", "Amount", "Currency", "", 90),
        ("company", "Company", "Data", "", 150),
        ("share_transfer", "Share Transfer", "Link", "Share Transfer", 90),
    ]);
    let holder = get(filters, "shareholder").to_string();
    let mut result = Vec::new();
    if !holder.is_empty() {
        let found = transfers(ctx, filters, |r| {
            get(r, "from_shareholder") == holder || get(r, "to_shareholder") == holder
        })?;
        for t in found {
            let mut kind = get(&t, "transfer_type").to_string();
            if kind == "Transfer" {
                if get(&t, "from_shareholder") == holder {
                    kind.push_str(&format!(" to {}", get(&t, "to_shareholder")));
                } else {
                    kind.push_str(&format!(" from {}", get(&t, "from_shareholder")));
                }
            }
            result.push(row(vec![
                ("shareholder", Value::from(holder.as_str())),
                ("date", text_value(&t, "date")),
                ("transfer_type", Value::from(kind)),
                ("share_type", text_value(&t, "share_type")),
                ("no_of_shares", number(num(&t, "no_of_shares"))),
                ("rate", number(num(&t, "rate"))),
                ("amount", number(num(&t, "amount"))),
                ("company", text_value(&t, "company")),
                ("share_transfer", text_value(&t, "name")),
            ]));
        }
    }
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}

pub fn share_balance(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    if get(filters, "date").is_empty() {
        return throw("Please select date");
    }
    let columns = columns(&[
        ("shareholder", "Shareholder", "Link", "Shareholder", 150),
        ("share_type", "Share Type", "Data", "", 90),
        ("no_of_shares", "No of Shares", "Data", "", 90),
        ("average_rate", "Average Rate", "Currency", "", 90),
        ("amount", "Amount", "Currency", "", 90),
    ]);
    let name = get(filters, "shareholder").to_string();
    let holder = if name.is_empty() {
        None
    } else {
        frappe_core::store::get(ctx.store, "Shareholder", &name)?
    };
    let mut result = Vec::new();
    if let Some(holder) = holder {
        for (share_type, shares, rate, amount) in held_shares(ctx, filters, &name, &holder)? {
            result.push(row(vec![
                ("shareholder", Value::from(name.as_str())),
                ("share_type", Value::from(share_type)),
                ("no_of_shares", number(shares)),
                ("average_rate", number(rate)),
                ("amount", number(amount)),
            ]));
        }
    }
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}

/// `get_all_shares` + penggabungan per jenis saham: `(jenis, jumlah, rata-rata harga, nilai)`. Nomor saham
/// dipegang bila diterima lebih sering daripada dikirim, sehingga tidak bergantung urutan simpan.
fn held_shares(
    ctx: &mut Ctx<'_>,
    filters: &Row,
    name: &str,
    holder: &Row,
) -> Result<Vec<(String, f64, f64, f64)>> {
    let is_company = on(holder, "is_company");
    let owner_company = get(holder, "company").to_string();
    let company = get(filters, "company").to_string();
    let found = transfers(ctx, filters, |r| {
        let own = get(r, "to_shareholder") == name
            || get(r, "from_shareholder") == name
            || (is_company
                && matches!(get(r, "transfer_type"), "Issue" | "Purchase")
                && get(r, "company") == owner_company);
        own && (company.is_empty() || get(r, "company") == company)
    })?;
    let is_received =
        |r: &Row| (is_company && get(r, "transfer_type") == "Issue") || get(r, "to_shareholder") == name;
    let bounds = |r: &Row| (num(r, "from_no") as i64, num(r, "to_no") as i64);

    let mut changes: BTreeMap<(String, i64), i64> = BTreeMap::new();
    for t in &found {
        let sign = if is_received(t) { 1 } else { -1 };
        let (from, to) = bounds(t);
        let share_type = get(t, "share_type").to_string();
        *changes.entry((share_type.clone(), from)).or_default() += sign;
        *changes.entry((share_type, to + 1)).or_default() -= sign;
    }

    let points: Vec<((String, i64), i64)> = changes.into_iter().collect();
    let mut held = 0;
    let mut totals: Vec<(String, f64, f64, f64)> = Vec::new();
    for pair in points.windows(2) {
        let [((share_type, from), change), ((next_type, next), _)] = pair else {
            continue;
        };
        held += change;
        if held <= 0 || share_type != next_type {
            continue;
        }
        let to = next - 1;
        let Some(receipt) = found.iter().rev().find(|t| {
            let (low, high) = bounds(t);
            is_received(t) && get(t, "share_type") == share_type && low <= *from && high >= to
        }) else {
            continue;
        };
        let shares = (to - from + 1) as f64;
        let rate = num(receipt, "rate");
        let amount = shares * rate;
        match totals.iter_mut().find(|(t, ..)| t == share_type) {
            Some(total) => {
                total.1 += shares;
                total.3 += amount;
                total.2 = if total.1 == 0.0 { 0.0 } else { total.3 / total.1 };
            }
            None => totals.push((share_type.clone(), shares, rate, amount)),
        }
    }
    Ok(totals)
}

pub fn sales_partners_commission(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let company = get(filters, "company").to_string();
    let (from, to) = (date(filters, "from_date"), date(filters, "to_date"));
    let mut totals: BTreeMap<String, (f64, f64, f64)> = BTreeMap::new();
    for doctype in ["Sales Invoice", "POS Invoice"] {
        if !ctx.registry.has(doctype) {
            continue;
        }
        let selected = [
            ("docstatus", Value::from(1)),
            ("company", Value::from(company.as_str())),
        ];
        for invoice in ctx.store.find(doctype, &selected)? {
            let posted = date(&invoice, "posting_date");
            if num(&invoice, "total_commission") == 0.0
                || from.is_some_and(|f| posted < Some(f))
                || to.is_some_and(|t| posted > Some(t))
                || !permitted(ctx, doctype, Perm::Read, get(&invoice, "name"))?
            {
                continue;
            }
            let entry = totals
                .entry(get(&invoice, "sales_partner").to_string())
                .or_default();
            entry.0 += num(&invoice, "base_net_total");
            entry.1 += num(&invoice, "amount_eligible_for_commission");
            entry.2 += num(&invoice, "total_commission");
        }
    }
    let currency = company_currency(ctx, &company)?;
    let result = totals
        .into_iter()
        .map(|(partner, (invoiced, eligible, commission))| {
            let average = if eligible == 0.0 {
                Value::Null
            } else {
                number(commission * 100.0 / eligible)
            };
            row(vec![
                ("sales_partner", Value::from(partner)),
                ("invoiced_amount", number(invoiced)),
                ("amount_eligible_for_commission", number(eligible)),
                ("total_commission", number(commission)),
                ("average_commission_rate", average),
                ("currency", Value::from(currency.as_str())),
            ])
        })
        .collect();
    Ok(ReportResult {
        columns: columns(&[
            ("sales_partner", "Sales Partner", "Link", "Sales Partner", 220),
            (
                "invoiced_amount",
                "Invoiced Amount (Excl. Tax)",
                "Currency",
                "currency",
                220,
            ),
            (
                "amount_eligible_for_commission",
                "Amount Eligible for Commission",
                "Currency",
                "currency",
                220,
            ),
            (
                "total_commission",
                "Total Commission",
                "Currency",
                "currency",
                170,
            ),
            (
                "average_commission_rate",
                "Average Commission Rate",
                "Percent",
                "",
                220,
            ),
        ]),
        result,
        ..ReportResult::default()
    })
}

/// Voucher yang diposting sesudah tanggal laporan tetapi sudah di-clearance sebelum atau pada tanggal itu.
pub fn incorrectly_cleared(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let account = get(filters, "account").to_string();
    if !account.is_empty() && !permitted(ctx, "Account", Perm::Read, &account)? {
        return throw(format!("No permission for Account {account}"));
    }
    let report = date(filters, "report_date");
    let wrong = |voucher: &Row| {
        num(voucher, "docstatus") == 1.0
            && date(voucher, "posting_date") > report
            && date(voucher, "clearance_date").is_some_and(|d| Some(d) <= report)
    };
    let line = |doctype: &str, voucher: &Row, debit: f64, credit: f64| {
        row(vec![
            ("payment_document", Value::from(doctype)),
            ("payment_entry", text_value(voucher, "name")),
            ("posting_date", text_value(voucher, "posting_date")),
            ("clearance_date", text_value(voucher, "clearance_date")),
            ("debit", number(debit)),
            ("credit", number(credit)),
        ])
    };
    let mut result = Vec::new();
    let lines = ctx.store.find(
        "Journal Entry Account",
        &[("account", Value::from(account.as_str()))],
    )?;
    for item in lines {
        let Some(entry) = frappe_core::store::get(ctx.store, "Journal Entry", get(&item, "parent"))? else {
            continue;
        };
        if wrong(&entry) && matches!(get(&entry, "is_opening"), "No" | "") {
            let debit = num(&item, "debit_in_account_currency");
            let credit = num(&item, "credit_in_account_currency");
            result.push(line("Journal Entry", &entry, debit, credit));
        }
    }
    for payment in ctx
        .store
        .find("Payment Entry", &[("docstatus", Value::from(1))])?
    {
        let (to, from) = (
            get(&payment, "paid_to") == account,
            get(&payment, "paid_from") == account,
        );
        if (to || from) && wrong(&payment) {
            let debit = if to {
                num(&payment, "received_amount_after_tax")
            } else {
                0.0
            };
            let credit = if from {
                num(&payment, "paid_amount_after_tax")
            } else {
                0.0
            };
            result.push(line("Payment Entry", &payment, debit, credit));
        }
    }
    if ctx.registry.has("Purchase Invoice") {
        let currency = frappe_core::store::get(ctx.store, "Account", &account)?
            .map(|r| get(&r, "account_currency").to_string())
            .unwrap_or_default();
        let paid = [("cash_bank_account", Value::from(account.as_str()))];
        for invoice in ctx.store.find("Purchase Invoice", &paid)? {
            if !on(&invoice, "is_paid") || !wrong(&invoice) {
                continue;
            }
            let amount = if get(&invoice, "currency") == currency {
                num(&invoice, "paid_amount")
            } else {
                num(&invoice, "base_paid_amount")
            };
            result.push(line(
                "Purchase Invoice",
                &invoice,
                (-amount).max(0.0),
                amount.max(0.0),
            ));
        }
    }
    Ok(ReportResult {
        columns: columns(&[
            (
                "payment_document",
                "Payment Document Type",
                "Link",
                "DocType",
                220,
            ),
            (
                "payment_entry",
                "Payment Document",
                "Dynamic Link",
                "payment_document",
                220,
            ),
            ("debit", "Debit", "Currency", "account_currency", 120),
            ("credit", "Credit", "Currency", "account_currency", 120),
            ("posting_date", "Posting Date", "Date", "", 110),
            ("clearance_date", "Clearance Date", "Date", "", 110),
        ]),
        result,
        ..ReportResult::default()
    })
}
