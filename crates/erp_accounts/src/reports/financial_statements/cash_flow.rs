//! Cash Flow (ACC-07-014).
//!
//! Belum: Financial Report Template, group by dimension, presentation currency, dan chart.

use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use super::{LedgerFilter, Period, currency, get_data, period_list, prepare, single_flag};
use crate::reports::{date, get, num, number, on};

const PCV: &str = "Period Closing Voucher";
const OTHER: &str = "Other Balance Sheet Accounts";
/// Tipe akun yang punya barisnya sendiri.
const MAPPED: [&str; 6] = [
    "Depreciation",
    "Receivable",
    "Payable",
    "Stock",
    "Fixed Asset",
    "Equity",
];

/// (judul bagian, judul total, [(tipe akun, judul baris)]).
type Section = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

const SECTIONS: [Section; 3] = [
    (
        "Cash Flow from Operations",
        "Net Cash from Operations",
        &[
            ("Depreciation", "Depreciation"),
            ("Receivable", "Net Change in Accounts Receivable"),
            ("Payable", "Net Change in Accounts Payable"),
            ("Stock", "Net Change in Inventory"),
            (OTHER, "Net Change in Other Balance Sheet Accounts"),
        ],
    ),
    (
        "Cash Flow from Investing",
        "Net Cash from Investing",
        &[("Fixed Asset", "Net Change in Fixed Asset")],
    ),
    (
        "Cash Flow from Financing",
        "Net Cash from Financing",
        &[("Equity", "Net Change in Equity")],
    ),
];

/// Akun bukan grup yang memenuhi `keep`.
fn accounts(ctx: &mut Ctx<'_>, company: &str, keep: impl Fn(&Row) -> bool) -> Result<Vec<String>> {
    Ok(ctx
        .store
        .find("Account", &[("company", Value::from(company))])?
        .iter()
        .filter(|r| !on(r, "is_group") && keep(r))
        .map(|r| get(r, "name").to_string())
        .collect())
}

fn row_accounts(ctx: &mut Ctx<'_>, company: &str, account_type: &str) -> Result<Vec<String>> {
    accounts(ctx, company, |r| {
        let kind = get(r, "account_type");
        if account_type != OTHER {
            return kind == account_type;
        }
        kind == "Depreciation"
            || (matches!(get(r, "root_type"), "Asset" | "Liability" | "Equity")
                && !MAPPED.contains(&kind)
                && !matches!(kind, "Cash" | "Bank"))
    })
}

/// GL Entry satu Company yang lolos saringan laporan (`apply_gl_filters`).
fn entries(ctx: &mut Ctx<'_>, filters: &Row) -> Result<Vec<Row>> {
    let mut ledger = LedgerFilter::new(ctx, filters)?;
    ledger.finance_books.get_or_insert_with(Vec::new);
    let rows = ctx
        .store
        .find("GL Entry", &[("company", Value::from(ledger.company.as_str()))])?;
    Ok(rows.into_iter().filter(|r| ledger.matches(r)).collect())
}

fn start_date(period: &Period, accumulated: bool) -> NaiveDate {
    if accumulated {
        period
            .year_start_date
            .max(period.from_date_fiscal_year_start_date)
    } else {
        period.from_date
    }
}

/// Kunci periode yang dijumlahkan: bila diakumulasi, periode terakhir tiap tahun buku.
fn summed_keys(periods: &[Period], accumulated: bool) -> Vec<String> {
    periods
        .iter()
        .enumerate()
        .filter(|(i, p)| {
            !accumulated
                || periods
                    .get(i + 1)
                    .is_none_or(|next| next.to_date_fiscal_year != p.to_date_fiscal_year)
        })
        .map(|(_, p)| p.key.clone())
        .collect()
}

fn line(name: &str, title: &str, currency: &str) -> Row {
    let mut row = Row::new();
    row.insert(format!("{name}_name"), Value::from(title));
    row.insert(name.into(), Value::from(title));
    row.insert("currency".into(), Value::from(currency));
    row
}

struct Totals<'a> {
    periods: &'a [Period],
    summed: Vec<String>,
    currency: &'a str,
    summary: Vec<Value>,
}

impl Totals<'_> {
    /// `add_total_row_account`: jumlah baris yang punya bagian induk.
    fn row(&mut self, rows: &[Row], label: &str) -> Row {
        let mut total = line("section", &format!("'{label}'"), self.currency);
        total.insert("is_total_row".into(), Value::from(1));
        let children: Vec<&Row> = rows
            .iter()
            .filter(|r| !get(r, "parent_section").is_empty())
            .collect();
        if !children.is_empty() {
            let sum = |key: &str| number(children.iter().map(|r| num(r, key)).sum());
            for period in self.periods {
                total.insert(period.key.clone(), sum(&period.key));
            }
            total.insert("total".into(), sum("total"));
        }
        let value: f64 = self.summed.iter().map(|k| num(&total, k)).sum();
        self.summary.push(json!({"value": number(value), "label": label,
            "datatype": "Currency", "currency": self.currency}));
        total
    }
}

fn columns(periods: &[Period], periodicity: &str, accumulated: bool) -> Vec<Column> {
    let width = |mut c: Column, w: u32| {
        c.width = Some(w);
        c
    };
    let mut out = vec![
        width(Column::new("section", "Section", "Link").options("Account"), 300),
        Column::new("currency", "Currency", "Link").options("Currency"),
    ];
    let money = |key: &str, label: &str| width(Column::new(key, label, "Currency").options("currency"), 150);
    for period in periods {
        out.push(money(&period.key, &period.label));
    }
    if periodicity != "Yearly" && !accumulated {
        out.push(money("total", "Total"));
    }
    out
}

pub fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let filters = prepare(filters)?;
    let accumulated = on(&filters, "accumulated_values");
    let periods = period_list(ctx, &filters, accumulated, accumulated)?;
    if periods.is_empty() {
        return Ok(ReportResult::default());
    }
    let company = get(&filters, "company").to_string();
    let currency = currency(ctx, &filters)?;
    let income = get_data(ctx, &filters, "Income", "Credit", &periods, true, true, true)?;
    let expense = get_data(ctx, &filters, "Expense", "Debit", &periods, true, true, true)?;
    let mut totals = Totals {
        periods: &periods,
        summed: summed_keys(&periods, accumulated),
        currency: &currency,
        summary: Vec::new(),
    };

    // get_net_profit_loss
    let title = "'Profit for the year'";
    let mut net = line("account", title, &currency);
    net.insert("warn_if_negative".into(), Value::from(true));
    let rounding = ctx.numbers.rounding;
    let second_last = |rows: &[Row], key: &str| {
        if rows.len() >= 2 {
            frappe_core::float::rounded(num(&rows[rows.len() - 2], key), 3, rounding)
        } else {
            0.0
        }
    };
    let mut has_value = false;
    for period in &periods {
        let value = second_last(&income, &period.key) - second_last(&expense, &period.key);
        net.insert(period.key.clone(), number(value));
        has_value |= value != 0.0;
    }
    let value: f64 = totals.summed.iter().map(|k| num(&net, k)).sum();
    net.insert("total".into(), number(value));

    let ignore_opening = !single_flag(ctx, "Accounts Settings", "ignore_is_opening_check_for_reporting")?;
    let ledger = entries(ctx, &filters)?;
    let mut data: Vec<Row> = Vec::new();
    for (index, (header, footer, rows)) in SECTIONS.into_iter().enumerate() {
        let mut head = line("section", header, &currency);
        head.insert("section_name".into(), Value::from(format!("'{header}'")));
        head.insert("parent_section".into(), Value::Null);
        head.insert("indent".into(), Value::from(0));
        data.push(head);
        let mut members: Vec<Row> = Vec::new();
        if index == 0 && has_value {
            let mut row = net.clone();
            row.insert("indent".into(), Value::from(1));
            row.insert("parent_section".into(), Value::from(header));
            row.insert("section".into(), Value::from(title));
            data.push(row.clone());
            members.push(row);
        }
        for &(account_type, label) in rows {
            let wanted = row_accounts(ctx, &company, account_type)?;
            let mut row = line("section", label, &currency);
            for period in &periods {
                let (from, to) = (start_date(period, accumulated), period.to_date);
                let mut amount: f64 = ledger
                    .iter()
                    .filter(|r| {
                        date(r, "posting_date").is_some_and(|d| d >= from && d <= to)
                            && get(r, "voucher_type") != PCV
                            && !(ignore_opening && get(r, "is_opening") == "Yes")
                            && wanted.iter().any(|a| a == get(r, "account"))
                    })
                    .map(|r| num(r, "credit") - num(r, "debit"))
                    .sum();
                if account_type == "Depreciation" && amount != 0.0 {
                    amount = -amount;
                }
                row.insert(period.key.clone(), number(amount));
            }
            let total: f64 = totals.summed.iter().map(|k| num(&row, k)).sum();
            row.insert("total".into(), number(total));
            row.insert("indent".into(), Value::from(1));
            row.insert("accounts".into(), json!(wanted));
            row.insert("parent_section".into(), Value::from(header));
            data.push(row.clone());
            members.push(row);
        }
        let total = totals.row(&members, footer);
        data.push(total);
        data.push(Row::new());
    }
    let change = totals.row(&data, "Net Change in Cash");
    data.push(change.clone());

    if on(&filters, "show_opening_and_closing_balance") {
        let cash = accounts(ctx, &company, |r| {
            matches!(get(r, "account_type"), "Cash" | "Bank")
        })?;
        let first = periods.first().map(|p| p.from_date);
        let mut opening: f64 = ledger
            .iter()
            .filter(|r| {
                !on(r, "is_cancelled")
                    && wanted_opening(r, first, ignore_opening)
                    && cash.iter().any(|a| a == get(r, "account"))
            })
            .map(|r| num(r, "debit") - num(r, "credit"))
            .sum();
        let mut closing = opening;
        let mut start: Option<NaiveDate> = None;
        let mut head = line("section", "Opening", &currency);
        let mut tail = line("section", "Closing (Opening + Total)", &currency);
        for (i, period) in periods.iter().enumerate() {
            let at = start_date(period, accumulated);
            if start != Some(at) {
                opening = closing;
                start = Some(at);
            }
            closing = opening + num(&change, &period.key);
            head.insert(period.key.clone(), number(opening));
            tail.insert(period.key.clone(), number(closing));
            if i == 0 {
                head.insert("total".into(), number(opening));
            }
            tail.insert("total".into(), number(closing));
        }
        head.insert("is_total_row".into(), Value::from(1));
        tail.insert("is_total_row".into(), Value::from(1));
        data.extend([head, change, tail, Row::new()]);
    }

    Ok(ReportResult {
        columns: columns(&periods, get(&filters, "periodicity"), accumulated),
        result: data,
        report_summary: Some(Value::Array(totals.summary)),
        ..ReportResult::default()
    })
}

/// Entri pembentuk saldo kas awal: sebelum periode pertama, atau bertanda opening.
fn wanted_opening(r: &Row, first: Option<NaiveDate>, opening_flag: bool) -> bool {
    date(r, "posting_date") < first || (opening_flag && get(r, "is_opening") == "Yes")
}
