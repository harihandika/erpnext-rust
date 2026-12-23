//! Budget Variance Report (ACC-07-012): anggaran per bulan dari Budget Distribution dibandingkan realisasi GL.

use std::collections::HashMap;

use frappe_core::meta::chrono::{Days, Months, NaiveDate};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result, permissions};

use erp_accounts_core::controllers::get_fiscal_year;

use super::ledger::{column, row};
use super::profitability::dimension_field;
use super::{date, get, list, num, number, on, throw, with_children};

/// Tambah satu bulan kalender.
fn next_month(date: NaiveDate) -> NaiveDate {
    date.checked_add_months(Months::new(1)).unwrap_or(NaiveDate::MAX)
}

/// Nama bulan dari `from` sampai `to`.
fn months_between(from: NaiveDate, to: NaiveDate) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = from;
    while current <= to {
        out.push(current.format("%B").to_string());
        current = next_month(current);
    }
    out
}

struct Range {
    year: String,
    from: NaiveDate,
    to: NaiveDate,
    suffix: String,
}

/// `get_period_date_ranges` untuk tiap tahun buku di antara filter.
fn periods(ctx: &mut Ctx<'_>, filters: &Row, period: &str) -> Result<Vec<Range>> {
    let step = match period {
        "Monthly" => 1,
        "Quarterly" => 3,
        "Half-Yearly" => 6,
        "Yearly" => 12,
        other => return throw(format!("Invalid period {other}")),
    };
    let (first, last) = (get(filters, "from_fiscal_year"), get(filters, "to_fiscal_year"));
    let mut years = ctx.store.find("Fiscal Year", &[])?;
    years.retain(|y| get(y, "name") >= first && get(y, "name") <= last);
    years.sort_by(|a, b| get(a, "name").cmp(get(b, "name")));
    let mut out = Vec::new();
    for year in years {
        let (Some(mut start), Some(end)) = (date(&year, "year_start_date"), date(&year, "year_end_date"))
        else {
            continue;
        };
        for _ in (0..12).step_by(step as usize) {
            let to = start
                .checked_add_months(Months::new(step))
                .and_then(|d| d.checked_sub_days(Days::new(1)))
                .unwrap_or(end)
                .min(end);
            let name = get(&year, "name").to_string();
            let suffix = match period {
                "Yearly" => name.clone(),
                "Monthly" => start.format("%b").to_string(),
                _ => format!("{}-{}", start.format("%b"), to.format("%b")),
            };
            out.push(Range {
                year: name,
                from: start,
                to,
                suffix,
            });
            if to == end {
                break;
            }
            start = to.checked_add_days(Days::new(1)).unwrap_or(end);
        }
    }
    Ok(out)
}

fn labels(period: &str, range: &Range) -> [String; 3] {
    ["Budget", "Actual", "Variance"].map(|kind| {
        if period == "Yearly" {
            format!("{kind} {}", range.year)
        } else {
            format!("{kind} ({}) {}", range.suffix, range.year)
        }
    })
}

fn scrub(label: &str) -> String {
    label.replace([' ', '-'], "_").to_lowercase()
}

/// Dimensi yang dilaporkan: filter (pusat biaya beserta turunan) atau semua milik company.
fn dimensions(ctx: &mut Ctx<'_>, filters: &Row, against: &str) -> Result<Vec<String>> {
    let mut chosen = list(filters, "budget_against_filter");
    if !chosen.is_empty() {
        if against == "Cost Center" {
            chosen = with_children(ctx, "Cost Center", &chosen)?;
        }
    } else {
        let meta = ctx.doctype(against)?;
        let company = Value::from(get(filters, "company"));
        let query: Vec<(&str, Value)> = if meta.fields.iter().any(|f| f.fieldname == "company") {
            vec![("company", company)]
        } else {
            Vec::new()
        };
        let mut rows = ctx.store.find(against, &query)?;
        rows.sort_by_key(|r| (num(r, "lft") as i64, get(r, "name").to_string()));
        chosen = rows.iter().map(|r| get(r, "name").to_string()).collect();
    }
    let permitted: Vec<String> = permissions::get_list(ctx, against, &[])?
        .iter()
        .map(|r| get(r, "name").to_string())
        .collect();
    chosen.retain(|d| permitted.contains(d));
    Ok(chosen)
}

/// Realisasi per akun: (bulan, tahun buku) -> debit - kredit.
type Actuals = HashMap<String, HashMap<(String, String), f64>>;

fn actuals(
    ctx: &mut Ctx<'_>,
    filters: &Row,
    against: &str,
    field: &str,
    dimension: &str,
    accounts: &[String],
) -> Result<Actuals> {
    let company = get(filters, "company");
    let book = frappe_core::store::get(ctx.store, "Company", company)?
        .map(|r| get(&r, "default_finance_book").to_string())
        .unwrap_or_default();
    let values = if against == "Cost Center" {
        with_children(ctx, "Cost Center", &[dimension.to_string()])?
    } else {
        vec![dimension.to_string()]
    };
    let (first, last) = (get(filters, "from_fiscal_year"), get(filters, "to_fiscal_year"));
    let mut out = Actuals::new();
    for entry in ctx.store.find("GL Entry", &[("is_cancelled", Value::from(0))])? {
        let account = get(&entry, "account");
        let year = get(&entry, "fiscal_year");
        let finance = get(&entry, "finance_book");
        if !accounts.iter().any(|a| a == account)
            || year < first
            || year > last
            || get(&entry, "voucher_type") == "Period Closing Voucher"
            || !(finance.is_empty() || finance == book)
            || !values.iter().any(|v| v == get(&entry, field))
        {
            continue;
        }
        let Some(day) = date(&entry, "posting_date") else {
            continue;
        };
        let key = (day.format("%B").to_string(), year.to_string());
        *out.entry(account.to_string())
            .or_default()
            .entry(key)
            .or_default() += num(&entry, "debit") - num(&entry, "credit");
    }
    Ok(out)
}

/// Anggaran dan realisasi satu akun pada satu dimensi: (tahun buku, bulan) -> (budget, actual).
#[derive(Default)]
struct Line {
    dimension: String,
    account: String,
    months: HashMap<(String, String), (f64, f64)>,
}

pub fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let against = get(filters, "budget_against").to_string();
    if against.is_empty() {
        return throw("Budget Against is mandatory");
    }
    let field = dimension_field(ctx, &against)?;
    let period = match get(filters, "period") {
        "" => "Yearly",
        p => p,
    }
    .to_string();
    let ranges = periods(ctx, filters, &period)?;
    let mut columns: Vec<Column> = vec![
        column("budget_against", &against, "Link", &against, 150),
        column("account", "Account", "Link", "Account", 150),
    ];
    for range in &ranges {
        for label in labels(&period, range) {
            columns.push(column(&scrub(&label), &label, "Float", "", 150));
        }
    }
    if period != "Yearly" {
        for label in ["Total Budget", "Total Actual", "Total Variance"] {
            columns.push(column(&scrub(label), label, "Float", "", 150));
        }
    }
    let empty = |columns| {
        Ok(ReportResult {
            columns,
            ..ReportResult::default()
        })
    };
    let dimensions = dimensions(ctx, filters, &against)?;
    if dimensions.is_empty() {
        return empty(columns);
    }
    let (first, last) = (get(filters, "from_fiscal_year"), get(filters, "to_fiscal_year"));
    let budgets: Vec<Row> = ctx
        .store
        .find(
            "Budget",
            &[
                ("company", Value::from(get(filters, "company"))),
                ("docstatus", Value::from(1)),
                ("budget_against", Value::from(against.as_str())),
            ],
        )?
        .into_iter()
        .filter(|b| {
            dimensions.iter().any(|d| d == get(b, &field))
                && get(b, "from_fiscal_year") <= last
                && get(b, "to_fiscal_year") >= first
        })
        .collect();

    let mut lines: Vec<Line> = Vec::new();
    let mut spent: HashMap<String, Actuals> = HashMap::new();
    for budget in &budgets {
        let dimension = get(budget, &field).to_string();
        let account = get(budget, "account").to_string();
        if !spent.contains_key(&dimension) {
            let accounts: Vec<String> = budgets
                .iter()
                .filter(|b| get(b, &field) == dimension)
                .map(|b| get(b, "account").to_string())
                .collect();
            let found = actuals(ctx, filters, &against, &field, &dimension, &accounts)?;
            spent.insert(dimension.clone(), found);
        }
        let position = lines
            .iter()
            .position(|l| l.dimension == dimension && l.account == account);
        let index = position.unwrap_or_else(|| {
            lines.push(Line {
                dimension: dimension.clone(),
                account: account.clone(),
                ..Line::default()
            });
            lines.len() - 1
        });
        let mut distribution = ctx.store.find(
            "Budget Distribution",
            &[("parent", Value::from(get(budget, "name")))],
        )?;
        distribution.sort_by_key(|r| date(r, "start_date"));
        for part in distribution {
            let (Some(start), Some(end)) = (date(&part, "start_date"), date(&part, "end_date")) else {
                continue;
            };
            let mut months = Vec::new();
            let mut current = start;
            while current <= end {
                months.push(current);
                current = next_month(current);
            }
            if months.is_empty() {
                continue;
            }
            let monthly = num(&part, "amount") / months.len() as f64;
            for month in months {
                let year = get_fiscal_year(ctx, month, None)?.0;
                let name = month.format("%B").to_string();
                let actual = spent
                    .get(&dimension)
                    .and_then(|a| a.get(&account))
                    .and_then(|m| m.get(&(name.clone(), year.clone())))
                    .copied()
                    .unwrap_or(0.0);
                let cell = lines[index].months.entry((year, name)).or_default();
                cell.0 += monthly;
                cell.1 += actual;
            }
        }
    }

    let cumulative = on(filters, "show_cumulative") && period != "Yearly";
    let mut data = Vec::new();
    let mut budget_totals = vec![0.0; ranges.len()];
    let mut actual_totals = vec![0.0; ranges.len()];
    for line in lines {
        let mut out = row([
            ("budget_against", Value::from(line.dimension)),
            ("account", Value::from(line.account)),
        ]);
        let (mut running, mut total) = ((0.0, 0.0), (0.0, 0.0));
        for (i, range) in ranges.iter().enumerate() {
            let mut sum = (0.0, 0.0);
            for month in months_between(range.from, range.to) {
                if let Some(cell) = line.months.get(&(range.year.clone(), month)) {
                    sum.0 += cell.0;
                    sum.1 += cell.1;
                }
            }
            running = (running.0 + sum.0, running.1 + sum.1);
            total = (total.0 + sum.0, total.1 + sum.1);
            let shown = if cumulative { running } else { sum };
            budget_totals[i] += shown.0;
            actual_totals[i] += shown.1;
            let [budget_label, actual_label, variance_label] = labels(&period, range);
            out.insert(scrub(&budget_label), number(shown.0));
            out.insert(scrub(&actual_label), number(shown.1));
            out.insert(scrub(&variance_label), number(shown.0 - shown.1));
        }
        if period != "Yearly" {
            out.insert("total_budget".into(), number(total.0));
            out.insert("total_actual".into(), number(total.1));
            out.insert("total_variance".into(), number(total.0 - total.1));
        }
        data.push(out);
    }
    let chart = (!data.is_empty() && !ranges.is_empty()).then(|| {
        let names: Vec<String> = ranges
            .iter()
            .map(|r| labels(&period, r)[0].replace("Budget", "").trim().to_string())
            .collect();
        json!({"data": {"labels": names, "datasets": [
            {"name": "Budget", "chartType": "bar", "values": budget_totals},
            {"name": "Actual Expense", "chartType": "bar", "values": actual_totals},
        ]}, "type": "bar"})
    });
    Ok(ReportResult {
        columns,
        result: data,
        chart,
        ..ReportResult::default()
    })
}
