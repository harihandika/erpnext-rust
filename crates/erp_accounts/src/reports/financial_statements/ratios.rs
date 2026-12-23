//! Financial Ratios (ACC-07-028).

use std::collections::{HashMap, HashSet};

use erp_accounts_core::controllers::get_fiscal_year;
use frappe_core::meta::chrono::{Duration, NaiveDate};
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result, single};

use super::{Period, get_data, get_period_list, prepare};
use crate::common::Money;
use crate::reports::{date, get, num, number, on};

/// Buku besar pembentuk kelompok rasio bila tidak ada akun grup bertipe itu (`GroupLedgers`).
struct Ledgers {
    categories: &'static [&'static str],
    account_types: &'static [&'static str],
    whole_root_if_none: bool,
}

fn ledgers_of(group: &str) -> Option<Ledgers> {
    let (categories, account_types, whole_root_if_none): (&[&str], &[&str], bool) = match group {
        "Current Asset" => (
            &[
                "Cash and Cash Equivalents",
                "Trade Receivables",
                "Other Receivables",
                "Stock Assets",
                "Short-term Investments",
                "Other Current Assets",
            ],
            &[
                "Bank",
                "Cash",
                "Receivable",
                "Stock",
                "Stock Delivered But Not Billed",
                "Tax",
            ],
            false,
        ),
        "Fixed Asset" => (
            &["Tangible Assets", "Intangible Assets"],
            &[
                "Fixed Asset",
                "Accumulated Depreciation",
                "Capital Work in Progress",
            ],
            false,
        ),
        "Current Liability" => (
            &[
                "Trade Payables",
                "Other Payables",
                "Short-term Borrowings",
                "Current Tax Liabilities",
                "Short-term Provisions",
                "Other Current Liabilities",
            ],
            &[
                "Payable",
                "Tax",
                "Stock Received But Not Billed",
                "Asset Received But Not Billed",
                "Service Received But Not Billed",
            ],
            false,
        ),
        "Direct Expense" => (
            &["Cost of Goods Sold", "Other Direct Costs"],
            &[
                "Cost of Goods Sold",
                "Expenses Included In Valuation",
                "Stock Adjustment",
            ],
            false,
        ),
        "Direct Income" => (&["Revenue from Operations"], &[], true),
        _ => return None,
    };
    Some(Ledgers {
        categories,
        account_types,
        whole_root_if_none,
    })
}

/// Kelompok terluar bertipe `kind`, atau buku besarnya.
fn group_accounts(kind: &str, rows: &[Row], categories: &HashMap<String, String>) -> HashSet<String> {
    let by_name: HashMap<&str, &Row> = rows
        .iter()
        .filter(|r| !get(r, "account").is_empty())
        .map(|r| (get(r, "account"), r))
        .collect();
    let typed = |r: &Row| on(r, "is_group") && get(r, "account_type") == kind;
    let outermost: HashSet<String> = by_name
        .iter()
        .filter(|(_, r)| {
            let mut parent = by_name.get(get(r, "parent_account"));
            while let Some(p) = parent {
                if typed(p) {
                    return false;
                }
                parent = by_name.get(get(p, "parent_account"));
            }
            typed(r)
        })
        .map(|(name, _)| (*name).to_string())
        .collect();
    if !outermost.is_empty() {
        return outermost;
    }
    let Some(wanted) = ledgers_of(kind) else {
        return outermost;
    };
    let inherited = |name: &str| {
        let mut current = name;
        while !current.is_empty() {
            if let Some(category) = categories.get(current) {
                return Some(category.as_str());
            }
            current = by_name.get(current).map_or("", |r| get(r, "parent_account"));
        }
        None
    };
    if wanted.whole_root_if_none
        && !categories
            .values()
            .any(|c| wanted.categories.contains(&c.as_str()))
    {
        return by_name
            .iter()
            .filter(|(_, r)| on(r, "is_group") && get(r, "parent_account").is_empty())
            .map(|(name, _)| (*name).to_string())
            .collect();
    }
    by_name
        .iter()
        .filter(|(name, r)| {
            !on(r, "is_group")
                && inherited(name).map_or_else(
                    || wanted.account_types.contains(&get(r, "account_type")),
                    |c| wanted.categories.contains(&c),
                )
        })
        .map(|(name, _)| (*name).to_string())
        .collect()
}

#[derive(Default, Clone, Copy)]
struct Year {
    current_asset: f64,
    quick_asset: f64,
    fixed_asset: f64,
    current_liability: f64,
    cogs: f64,
    direct_expense: f64,
    net_sales: f64,
    total_asset: f64,
    total_liability: f64,
    total_income: f64,
    total_expense: f64,
}

/// Jumlah akun kelompok pada satu periode.
fn group_total(rows: &[Row], group: &HashSet<String>, key: &str) -> f64 {
    rows.iter()
        .filter(|r| group.contains(get(r, "account")))
        .map(|r| num(r, key))
        .sum()
}

/// Saldo akun grup teratas (yang terakhir).
fn root_total(rows: &[Row], key: &str) -> f64 {
    rows.iter()
        .rfind(|r| get(r, "parent_account").is_empty() && on(r, "is_group"))
        .map_or(0.0, |r| num(r, key))
}

/// `get_balance_on` untuk satu `account_type`.
fn balance_on(
    ctx: &mut Ctx<'_>,
    company: &str,
    (accounts, entries): (&HashSet<String>, &[Row]),
    at: NaiveDate,
) -> f64 {
    if get_fiscal_year(ctx, at, Some(company)).is_err() && at <= ctx.now().date() {
        return 0.0;
    }
    let money = Money::of(ctx);
    entries
        .iter()
        .filter(|r| accounts.contains(get(r, "account")) && date(r, "posting_date").is_some_and(|d| d <= at))
        .map(|r| money.flt(num(r, "debit")) - money.flt(num(r, "credit")))
        .sum()
}

/// Rata-rata saldo awal dan akhir tiap periode.
fn average_balances(
    ctx: &mut Ctx<'_>,
    company: &str,
    kind: &str,
    periods: &[Period],
    entries: &[Row],
) -> Result<Vec<f64>> {
    let accounts: HashSet<String> = ctx
        .store
        .find("Account", &[("company", Value::from(company))])?
        .iter()
        .filter(|r| !on(r, "is_group") && get(r, "account_type") == kind)
        .map(|r| get(r, "name").to_string())
        .collect();
    Ok(periods
        .iter()
        .map(|period| {
            let opening = period.from_date - Duration::days(1);
            let closing = balance_on(ctx, company, (&accounts, entries), period.to_date);
            (closing + balance_on(ctx, company, (&accounts, entries), opening)) / 2.0
        })
        .collect())
}

pub fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let mut filters = prepare(filters)?;
    filters.insert("filter_based_on".into(), Value::from("Fiscal Year"));
    for (key, year, field) in [
        ("period_start_date", "from_fiscal_year", "year_start_date"),
        ("period_end_date", "to_fiscal_year", "year_end_date"),
    ] {
        if get(&filters, key).is_empty() {
            let row = frappe_core::store::get(ctx.store, "Fiscal Year", get(&filters, year))?;
            let value = row.and_then(|r| r.get(field).cloned()).unwrap_or(Value::Null);
            filters.insert(key.into(), value);
        }
    }
    let periods = get_period_list(ctx, &filters, false)?;
    let company = get(&filters, "company").to_string();
    let mut sheet = filters.clone();
    sheet.insert("accumulated_values".into(), Value::from(1));
    let assets = get_data(ctx, &sheet, "Asset", "Debit", &periods, false, false, false)?;
    let liabilities = get_data(ctx, &sheet, "Liability", "Credit", &periods, false, false, false)?;
    let mut flows = filters.clone();
    flows.insert("accumulated_values".into(), Value::from(0));
    let income = get_data(ctx, &flows, "Income", "Credit", &periods, true, true, false)?;
    let expense = get_data(ctx, &flows, "Expense", "Debit", &periods, true, true, false)?;

    let categories: HashMap<String, String> = ctx
        .store
        .find("Account", &[("company", Value::from(company.as_str()))])?
        .iter()
        .filter(|r| !get(r, "account_category").is_empty())
        .map(|r| (get(r, "name").to_string(), get(r, "account_category").to_string()))
        .collect();
    let current_asset = group_accounts("Current Asset", &assets, &categories);
    let fixed_asset = group_accounts("Fixed Asset", &assets, &categories);
    let current_liability = group_accounts("Current Liability", &liabilities, &categories);
    let direct_expense = group_accounts("Direct Expense", &expense, &categories);
    let direct_income = group_accounts("Direct Income", &income, &categories);

    let years: Vec<Year> = periods
        .iter()
        .map(|period| {
            let key = period.key.as_str();
            Year {
                current_asset: group_total(&assets, &current_asset, key),
                quick_asset: assets
                    .iter()
                    .filter(|r| {
                        !on(r, "is_group") && matches!(get(r, "account_type"), "Bank" | "Cash" | "Receivable")
                    })
                    .map(|r| num(r, key))
                    .sum(),
                fixed_asset: group_total(&assets, &fixed_asset, key),
                current_liability: group_total(&liabilities, &current_liability, key),
                cogs: expense
                    .iter()
                    .filter(|r| get(r, "account_type") == "Cost of Goods Sold")
                    .map(|r| num(r, key))
                    .sum(),
                direct_expense: group_total(&expense, &direct_expense, key),
                net_sales: group_total(&income, &direct_income, key),
                total_asset: root_total(&assets, key),
                total_liability: root_total(&liabilities, key),
                total_income: root_total(&income, key),
                total_expense: root_total(&expense, key),
            }
        })
        .collect();

    let entries = ctx.store.find(
        "GL Entry",
        &[
            ("company", Value::from(company.as_str())),
            ("is_cancelled", Value::from(0)),
        ],
    )?;
    let entries: Vec<Row> = entries
        .into_iter()
        .filter(|r| get(r, "finance_book").is_empty())
        .collect();
    let debtors = average_balances(ctx, &company, "Receivable", &periods, &entries)?;
    let creditors = average_balances(ctx, &company, "Payable", &periods, &entries)?;
    let stock = average_balances(ctx, &company, "Stock", &periods, &entries)?;

    let precision = cint(&single::get_value(ctx, "System Settings", "float_precision")?, 0);
    let rounding = ctx.numbers.rounding;
    let round = |value: f64| match u32::try_from(precision) {
        Ok(p) if p > 0 => frappe_core::float::rounded(value, p, rounding),
        _ => value,
    };
    let ratio = |value: f64, denominator: f64| {
        let denominator = round(denominator);
        if denominator == 0.0 {
            0.0
        } else {
            round(round(value) / denominator)
        }
    };
    let title = |name: &str| {
        let mut row = Row::new();
        row.insert("ratio".into(), Value::from(name));
        row
    };
    let line = |name: &str, value: &dyn Fn(usize, &Year) -> f64| {
        let mut row = title(name);
        for (i, (period, year)) in periods.iter().zip(&years).enumerate() {
            row.insert(period.key.clone(), number(value(i, year)));
        }
        row
    };
    let at = |values: &[f64], i: usize| values.get(i).copied().unwrap_or(0.0);
    let profit = |y: &Year| y.total_income - y.total_expense;
    let equity = |y: &Year| y.total_asset - y.total_liability;
    let result = vec![
        title("Liquidity Ratios"),
        line("Current Ratio", &|_, y| {
            ratio(y.current_asset, y.current_liability)
        }),
        line("Quick Ratio", &|_, y| ratio(y.quick_asset, y.current_liability)),
        title("Solvency Ratios"),
        line("Debt Equity Ratio", &|_, y| ratio(y.total_liability, equity(y))),
        line("Gross Profit Ratio", &|_, y| {
            ratio(y.net_sales - y.cogs, y.net_sales)
        }),
        line("Net Profit Ratio", &|_, y| ratio(profit(y), y.net_sales)),
        line("Return on Asset Ratio", &|_, y| ratio(profit(y), y.total_asset)),
        line("Return on Equity Ratio", &|_, y| ratio(profit(y), equity(y))),
        title("Turnover Ratios"),
        line("Fixed Asset Turnover Ratio", &|_, y| {
            ratio(y.net_sales, y.fixed_asset)
        }),
        line("Debtor Turnover Ratio", &|i, y| {
            ratio(y.net_sales, at(&debtors, i))
        }),
        line("Creditor Turnover Ratio", &|i, y| {
            ratio(y.direct_expense, -at(&creditors, i))
        }),
        line("Inventory Turnover Ratio", &|i, y| ratio(y.cogs, at(&stock, i))),
    ];

    let width = |mut c: Column, w: u32| {
        c.width = Some(w);
        c
    };
    let mut columns = vec![width(Column::new("ratio", "Ratios", "Data"), 200)];
    for period in &periods {
        columns.push(width(Column::new(&period.key, &period.label, "Float"), 150));
    }
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}
