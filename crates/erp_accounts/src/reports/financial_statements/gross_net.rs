//! Gross and Net Profit Report (ACC-07-032): pendapatan dan beban dipisah menurut `include_in_gross`.

use std::collections::HashMap;

use frappe_core::meta::serde_json::Value;
use frappe_core::report::ReportResult;
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use super::{Period, columns, currency, get_data, period_list, prepare};
use crate::reports::{get, num, number, on};

/// Baris pohon tanpa baris total yang ditambahkan `get_data`.
fn section(
    ctx: &mut Ctx<'_>,
    filters: &Row,
    (root, side): (&str, &str),
    periods: &[Period],
    accumulated: bool,
) -> Result<Vec<Row>> {
    let mut rows = get_data(ctx, filters, root, side, periods, true, true, accumulated)?;
    let n = rows.len();
    if n >= 2 && on(&rows[n - 2], "is_total_row") {
        rows.truncate(n - 2);
    }
    Ok(rows)
}

/// `get_revenue`: baris dengan `include_in_gross` yang diminta, tanpa grup kosong, total grup dihitung ulang.
fn revenue(data: &[Row], periods: &[Period], include: bool) -> Vec<Row> {
    let mut rows: Vec<Row> = data
        .iter()
        .filter(|r| on(r, "include_in_gross") == include || on(r, "is_group"))
        .cloned()
        .collect();
    loop {
        let childless = rows.iter().position(|parent| {
            on(parent, "is_group")
                && !rows
                    .iter()
                    .any(|child| get(child, "parent_account") == get(parent, "account"))
        });
        match childless {
            Some(i) => {
                rows.remove(i);
            }
            None => break,
        }
    }
    let index: HashMap<String, usize> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (get(r, "account").to_string(), i))
        .collect();
    let mut totals: HashMap<usize, f64> = HashMap::new();
    for i in (0..rows.len()).rev() {
        if on(&rows[i], "is_group") {
            let account = get(&rows[i], "account").to_string();
            for period in periods {
                let sum: f64 = rows
                    .iter()
                    .filter(|r| get(r, "parent_account") == account)
                    .map(|r| num(r, &period.key))
                    .sum();
                rows[i].insert(period.key.clone(), number(sum));
            }
        } else {
            let value = num(&rows[i], "total");
            let mut node = Some(i);
            let mut steps = 0;
            while let Some(current) = node {
                *totals.entry(current).or_default() += value;
                node = index.get(get(&rows[current], "parent_account")).copied();
                steps += 1;
                if steps > rows.len() {
                    break;
                }
            }
        }
        let total = totals.get(&i).copied().unwrap_or(0.0);
        rows[i].insert("total".into(), number(total));
    }
    rows
}

fn title_row(title: &str) -> Row {
    let title = format!("'{title}'");
    [
        ("account_name".to_string(), Value::from(title.as_str())),
        ("account".to_string(), Value::from(title)),
    ]
    .into_iter()
    .collect()
}

/// Baris laba dari fungsi nilai per periode; `None` bila semua nol.
fn profit(title: &str, currency: &str, periods: &[Period], value: impl Fn(&str) -> f64) -> Option<Row> {
    let mut row = title_row(title);
    row.insert("warn_if_negative".into(), Value::from(true));
    row.insert("currency".into(), Value::from(currency));
    let mut total = None;
    for period in periods {
        let amount = value(&period.key);
        row.insert(period.key.clone(), number(amount));
        if amount != 0.0 {
            *total.get_or_insert(0.0) += amount;
        }
    }
    row.insert("total".into(), number(total?));
    Some(row)
}

pub fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let filters = prepare(filters)?;
    let accumulated = on(&filters, "accumulated_values");
    let periods = period_list(ctx, &filters, accumulated, accumulated)?;
    if periods.is_empty() {
        return Ok(ReportResult::default());
    }
    let currency = currency(ctx, &filters)?;
    let income = section(ctx, &filters, ("Income", "Credit"), &periods, accumulated)?;
    let expense = section(ctx, &filters, ("Expense", "Debit"), &periods, accumulated)?;
    let gross_income = revenue(&income, &periods, true);
    let gross_expense = revenue(&expense, &periods, true);
    let other_income = revenue(&income, &periods, false);
    let other_expense = revenue(&expense, &periods, false);

    let mut data = Vec::new();
    if gross_income.is_empty() && gross_expense.is_empty() {
        data.push(title_row("Nothing is included in gross"));
    } else {
        let first = |rows: &[Row], key: &str| rows.first().map_or(0.0, |r| num(r, key));
        data.push(title_row("Included in Gross Profit"));
        for rows in [&gross_income, &gross_expense] {
            data.push(Row::new());
            if rows.is_empty() {
                data.push(Row::new());
            }
            data.extend(rows.iter().cloned());
        }
        data.push(Row::new());
        data.extend(profit("Gross Profit", &currency, &periods, |key| {
            first(&gross_income, key) - first(&gross_expense, key)
        }));
    }
    data.push(Row::new());
    data.extend(other_income.iter().cloned());
    data.push(Row::new());
    data.extend(other_expense.iter().cloned());
    let roots = |rows: &[Row], key: &str| -> f64 {
        rows.iter()
            .filter(|r| num(r, "indent") == 0.0)
            .map(|r| num(r, key))
            .sum()
    };
    let net = profit("Net Profit", &currency, &periods, |key| {
        roots(&gross_income, key) + roots(&other_income, key)
            - roots(&gross_expense, key)
            - roots(&other_expense, key)
    });
    if let Some(net) = net {
        data.push(Row::new());
        data.push(net);
    }
    Ok(ReportResult {
        columns: columns(&periods, get(&filters, "periodicity"), accumulated),
        result: data,
        ..ReportResult::default()
    })
}
