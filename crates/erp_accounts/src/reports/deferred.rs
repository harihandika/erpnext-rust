//! Deferred Revenue and Expense (ACC-07-025): nilai yang sudah dibukukan per periode dan perkiraan posting
//! berikutnya untuk baris invoice tangguhan.

use std::collections::BTreeMap;

use frappe_core::float::rounded;
use frappe_core::meta::chrono::{Datelike, Days, Months, NaiveDate};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::num::Rounding;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result, single};

use crate::reports::financial_statements::{Period, get_period_list};
use crate::reports::{date, get, num, number, on, text, throw};

struct Item {
    name: String,
    start: NaiveDate,
    end: NaiveDate,
    amount: f64,
    /// (tanggal, nilai, sudah diposting)
    entries: Vec<(Option<NaiveDate>, f64, bool)>,
}

impl Item {
    fn booked(&self) -> f64 {
        self.entries.iter().map(|e| e.1).sum()
    }
}

fn first_day(date: NaiveDate) -> NaiveDate {
    date.with_day(1).unwrap_or(date)
}

fn last_day(date: NaiveDate) -> NaiveDate {
    first_day(date)
        .checked_add_months(Months::new(1))
        .and_then(|d| d.checked_sub_days(Days::new(1)))
        .unwrap_or(date)
}

fn days(end: NaiveDate, start: NaiveDate) -> f64 {
    f64::from(i32::try_from((end - start).num_days()).unwrap_or(0))
}

/// Periode bulanan sejak `start` sampai `end`, tanpa melihat tahun buku (`ignore_fiscal_year`).
fn forecast_periods(start: NaiveDate, end: NaiveDate) -> Vec<(NaiveDate, NaiveDate)> {
    let mut periods = Vec::new();
    let mut current = start;
    while current <= end {
        let base = if current == start {
            first_day(current)
        } else {
            current
        };
        let Some(to) = base
            .checked_add_months(Months::new(1))
            .and_then(|d| d.checked_sub_days(Days::new(1)))
        else {
            break;
        };
        periods.push((current, to.min(end)));
        let Some(next) = to.checked_add_days(Days::new(1)) else {
            break;
        };
        current = next;
    }
    periods
}

/// `calculate_amount`: perkiraan nilai satu periode (dalam tanda nilai beli, sama seperti Python).
fn estimate(item: &Item, (start, end): (NaiveDate, NaiveDate), by_months: bool, rounding: Rounding) -> f64 {
    let booked = item.booked();
    let mut amount;
    if by_months {
        let months = f64::from((item.end.year() - item.start.year()) * 12) + f64::from(item.end.month())
            - f64::from(item.start.month())
            + 1.0;
        let prorate = days(item.end, item.start) / days(last_day(item.end), first_day(item.start));
        let actual = rounded(months * prorate, 1, rounding);
        if actual == 0.0 {
            return item.amount - booked;
        }
        amount = (item.amount / actual).min(item.amount);
        if first_day(start) != start || last_day(end) != end {
            amount *= (days(end, start) + 1.0) / f64::from(last_day(start).day());
        }
    } else {
        amount = item.amount * (days(end, start) + 1.0) / (days(item.end, item.start) + 1.0);
    }
    if amount + booked > item.amount {
        amount = item.amount - booked;
    }
    amount
}

struct Invoice {
    name: String,
    items: Vec<Item>,
}

fn invoices(ctx: &mut Ctx<'_>, filters: &Row, periods: &[Period], sales: bool) -> Result<Vec<Invoice>> {
    let (doctype, enable, account) = if sales {
        (
            "Sales Invoice",
            "enable_deferred_revenue",
            "deferred_revenue_account",
        )
    } else {
        (
            "Purchase Invoice",
            "enable_deferred_expense",
            "deferred_expense_account",
        )
    };
    let (Some(first), Some(last)) = (periods.first(), periods.last()) else {
        return Ok(Vec::new());
    };
    let company = get(filters, "company");
    let mut rows = ctx
        .store
        .find(&format!("{doctype} Item"), &[(enable, Value::from(1))])?;
    rows.sort_by_key(|r| {
        (
            text(r.get("parent")),
            r.get("idx").map_or(0, |v| frappe_core::num::cint(v, 0)),
        )
    });
    let mut out: BTreeMap<String, Vec<Item>> = BTreeMap::new();
    let mut parents: BTreeMap<String, bool> = BTreeMap::new();
    for row in rows {
        let (Some(start), Some(end)) = (date(&row, "service_start_date"), date(&row, "service_end_date"))
        else {
            continue;
        };
        let running = first.from_date >= start && end >= first.from_date;
        if !(running || (start >= first.from_date && start <= last.to_date)) {
            continue;
        }
        let parent = text(row.get("parent"));
        let known = parents.get(&parent).copied();
        let included = match known {
            Some(included) => included,
            None => {
                let filters = [
                    ("name", Value::from(parent.as_str())),
                    ("docstatus", Value::from(1)),
                ];
                let included = ctx
                    .store
                    .find(doctype, &filters)?
                    .iter()
                    .any(|head| company.is_empty() || get(head, "company") == company);
                parents.insert(parent.clone(), included);
                included
            }
        };
        if !included {
            continue;
        }
        let filters = [
            ("voucher_detail_no", Value::from(get(&row, "name"))),
            ("account", Value::from(get(&row, account))),
            ("is_cancelled", Value::from(0)),
        ];
        let mut by_date: BTreeMap<Option<NaiveDate>, (f64, f64)> = BTreeMap::new();
        for entry in ctx.store.find("GL Entry", &filters)? {
            let sum = by_date.entry(date(&entry, "posting_date")).or_default();
            sum.0 += num(&entry, "debit");
            sum.1 += num(&entry, "credit");
        }
        // Penjualan: debit - kredit. Pembelian: -(kredit - debit), sama.
        let entries = by_date
            .into_iter()
            .map(|(day, (debit, credit))| (day, debit - credit, true))
            .collect();
        out.entry(parent).or_default().push(Item {
            name: text(row.get("item_name")),
            start,
            end,
            amount: num(&row, "base_net_amount"),
            entries,
        });
    }
    Ok(out
        .into_iter()
        .map(|(name, items)| Invoice { name, items })
        .collect())
}

/// `deferred_revenue_and_expense.execute`.
pub fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let mut filters = filters.clone();
    if get(&filters, "filter_based_on").is_empty() {
        filters.insert("filter_based_on".into(), Value::from("Fiscal Year"));
    }
    if get(&filters, "periodicity").is_empty() {
        filters.insert("periodicity".into(), Value::from("Monthly"));
    }
    let sales = match get(&filters, "type") {
        "" | "Revenue" => true,
        "Expense" => false,
        other => return throw(format!("Invalid type {other}")),
    };
    let upcoming = on(&filters, "with_upcoming_postings");
    let by_months = single::get_value(ctx, "Accounts Settings", "book_deferred_entries_based_on")?.as_str()
        == Some("Months");
    let periods = get_period_list(ctx, &filters, false)?;
    let mut invoices = invoices(ctx, &filters, &periods, sales)?;
    let rounding = ctx.numbers.rounding;
    if upcoming {
        for item in invoices.iter_mut().flat_map(|i| i.items.iter_mut()) {
            let last = item
                .entries
                .iter()
                .filter(|e| e.1 != 0.0)
                .filter_map(|e| e.0)
                .last();
            let start = last
                .and_then(|d| d.checked_add_days(Days::new(1)))
                .unwrap_or(item.start);
            if start > item.end {
                continue;
            }
            for period in forecast_periods(start, item.end) {
                let amount = estimate(item, period, by_months, rounding);
                // baris beli menyimpan nilai di kredit, jadi tandanya terbalik
                let signed = if sales { amount } else { -amount };
                item.entries.push((Some(period.1), signed, false));
            }
        }
    }
    let count = periods.len();
    let column = |name: &str, label: &str, fieldtype: &str| Column::new(name, label, fieldtype);
    let mut columns = vec![
        column("name", "Name", "Data"),
        column("service_start_date", "Service Start Date", "Date"),
        column("service_end_date", "Service End Date", "Date"),
        column("amount", "Amount", "Currency"),
    ];
    columns.extend(periods.iter().map(|p| column(&p.key, &p.label, "Currency")));

    let mut data = Vec::new();
    let (mut totals, mut actuals) = (vec![0.0; count], vec![0.0; count]);
    let mut grand = 0.0;
    for invoice in &invoices {
        let mut sums = vec![0.0; count];
        let mut item_rows = Vec::new();
        let mut amount = 0.0;
        for item in &invoice.items {
            let mut row = Row::new();
            row.insert("name".into(), Value::from(item.name.as_str()));
            row.insert("service_start_date".into(), Value::from(item.start.to_string()));
            row.insert("service_end_date".into(), Value::from(item.end.to_string()));
            row.insert("amount".into(), number(item.amount));
            row.insert("indent".into(), Value::from(1));
            for (i, period) in periods.iter().enumerate() {
                let inside = |day: Option<NaiveDate>| {
                    day.is_some_and(|d| period.from_date <= d && d <= period.to_date)
                };
                let (mut total, mut actual) = (0.0, 0.0);
                for entry in item.entries.iter().filter(|e| inside(e.0)) {
                    total += entry.1;
                    if entry.2 {
                        actual += entry.1;
                    }
                }
                row.insert(period.key.clone(), number(total));
                sums[i] += total;
                totals[i] += total;
                actuals[i] += actual;
            }
            amount += item.amount;
            item_rows.push(row);
        }
        grand += amount;
        let mut head = Row::new();
        head.insert("name".into(), Value::from(invoice.name.as_str()));
        head.insert("amount".into(), number(amount));
        head.insert("indent".into(), Value::from(0));
        for (period, sum) in periods.iter().zip(&sums) {
            head.insert(period.key.clone(), number(*sum));
        }
        data.push(head);
        data.extend(item_rows);
    }
    data.push(Row::new());
    let mut total = Row::new();
    let title = if sales {
        "Total Deferred Income"
    } else {
        "Total Deferred Expense"
    };
    total.insert("name".into(), Value::from(title));
    total.insert("amount".into(), number(grand));
    for (period, value) in periods.iter().zip(&totals) {
        total.insert(period.key.clone(), number(*value));
    }
    data.push(total);

    let labels: Vec<&str> = periods.iter().map(|p| p.label.as_str()).collect();
    let mut datasets = vec![json!({"name": "Actual Posting", "chartType": "bar", "values": actuals})];
    if upcoming {
        datasets.push(json!({"name": "Expected", "chartType": "line", "values": totals}));
    }
    let chart = json!({"data": {"labels": labels, "datasets": datasets}, "type": "axis-mixed", "height": 500,
        "axisOptions": {"xAxisMode": "Tick", "xIsSeries": true},
        "barOptions": {"stacked": false, "spaceRatio": 0.5}});
    Ok(ReportResult {
        columns,
        result: data,
        chart: Some(chart),
        ..ReportResult::default()
    })
}
