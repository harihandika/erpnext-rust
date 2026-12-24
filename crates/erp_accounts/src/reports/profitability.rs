//! Profitability Analysis (ACC-07-041) dan Dimension-wise Accounts Balance Report (ACC-07-027): saldo GL per
//! pusat biaya, proyek, atau dimensi akuntansi.

use std::collections::HashMap;

use frappe_core::meta::serde_json::Value;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result, permissions};

use super::financial_statements::{filter_accounts, filter_out_zero_value_rows, zero_cutoff};
use super::ledger::{column, company_permitted, row, visible};
use super::{company_currency, date, get, num, number, on, throw, trial_balance};

/// Nama kolom GL untuk sebuah DocType dimensi.
pub(super) fn dimension_field(ctx: &mut Ctx<'_>, doctype: &str) -> Result<String> {
    Ok(match doctype {
        "Cost Center" => "cost_center".into(),
        "Project" => "project".into(),
        other => {
            let found = if ctx.registry.has("Accounting Dimension") {
                ctx.store
                    .find("Accounting Dimension", &[("document_type", Value::from(other))])?
            } else {
                Vec::new()
            };
            match found.first().map(|r| get(r, "fieldname")) {
                Some(field) if !field.is_empty() => field.into(),
                _ => return throw(format!("{other} is not a valid Accounting Dimension.")),
            }
        }
    })
}

/// Dokumen dimensi milik company (bila DocType punya field company), sesuai izin pengguna.
pub(super) fn dimension_rows(ctx: &mut Ctx<'_>, doctype: &str, company: &str) -> Result<Vec<Row>> {
    let meta = ctx.doctype(doctype)?;
    let filters: Vec<(&str, Value)> = if meta.fields.iter().any(|f| f.fieldname == "company") {
        vec![("company", Value::from(company))]
    } else {
        Vec::new()
    };
    let mut rows = permissions::get_list(ctx, doctype, &filters)?;
    rows.sort_by(|a, b| get(a, "name").cmp(get(b, "name")));
    Ok(rows)
}

fn accumulate(rows: &mut [Row], keys: &[String]) {
    let index: HashMap<String, usize> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (get(r, "name").to_string(), i))
        .collect();
    for i in (0..rows.len()).rev() {
        let Some(&parent) = index.get(get(&rows[i], "parent_account")) else {
            continue;
        };
        for key in keys {
            let total = num(&rows[parent], key) + num(&rows[i], key);
            rows[parent].insert(key.clone(), number(total));
        }
    }
}

fn scrub(text: &str) -> String {
    text.replace([' ', '-'], "_").to_lowercase()
}

/// GL Entry company dalam rentang tanggal filter (tanpa jurnal penutup bila diminta).
fn ledger_rows(ctx: &mut Ctx<'_>, filters: &Row, books: &[String], closing: bool) -> Result<Vec<Row>> {
    let rows = ctx.store.find(
        "GL Entry",
        &[
            ("company", Value::from(get(filters, "company"))),
            ("is_cancelled", Value::from(0)),
        ],
    )?;
    let (from, to) = (date(filters, "from_date"), date(filters, "to_date"));
    let rows = rows
        .into_iter()
        .filter(|r| {
            let day = date(r, "posting_date");
            let book = get(r, "finance_book");
            from.is_none_or(|f| day.is_some_and(|d| d >= f))
                && to.is_none_or(|t| day.is_some_and(|d| d <= t))
                && (closing || get(r, "voucher_type") != "Period Closing Voucher")
                && (book.is_empty() || books.iter().any(|b| b == book))
        })
        .collect();
    visible(ctx, "GL Entry", rows)
}

pub fn profitability_analysis(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let mut based_on = get(filters, "based_on").to_string();
    if based_on == "Accounting Dimension" {
        based_on = get(filters, "accounting_dimension").to_string();
        if based_on.is_empty() {
            return throw("Select Accounting Dimension.");
        }
    }
    let (filters, message) = trial_balance::validate_filters(ctx, filters)?;
    let company = get(&filters, "company").to_string();
    company_permitted(ctx, &company)?;
    let currency = company_currency(ctx, &company)?;
    let field = dimension_field(ctx, &based_on)?;

    let mut centers = dimension_rows(ctx, &based_on, &company)?;
    if based_on == "Cost Center" {
        let names: Vec<String> = centers.iter().map(|r| get(r, "name").to_string()).collect();
        for center in &mut centers {
            let parent = get(center, "parent_cost_center").to_string();
            let parent = if names.contains(&parent) {
                parent
            } else {
                String::new()
            };
            let title = get(center, "cost_center_name").to_string();
            center.insert("parent_account".into(), Value::from(parent));
            center.insert("account_name".into(), Value::from(title));
        }
    }
    let columns = vec![
        column("account", &based_on, "Link", &based_on, 300),
        Column::new("currency", "Currency", "Link").options("Currency"),
        column("income", "Income", "Currency", "currency", 305),
        column("expense", "Expense", "Currency", "currency", 305),
        column(
            "gross_profit_loss",
            "Gross Profit / Loss",
            "Currency",
            "currency",
            307,
        ),
    ];
    if centers.is_empty() {
        return Ok(ReportResult {
            columns,
            message,
            ..ReportResult::default()
        });
    }
    let tree = filter_accounts(centers);
    let mut centers = tree.accounts.clone();

    let mut books = vec![get(&filters, "finance_book").to_string()];
    if on(&filters, "include_default_book_entries") {
        let default = frappe_core::store::get(ctx.store, "Company", &company)?
            .map(|r| get(&r, "default_finance_book").to_string())
            .unwrap_or_default();
        if !books[0].is_empty() && !default.is_empty() && books[0] != default {
            return throw("To use a different finance book, please uncheck 'Include Default FB Entries'");
        }
        books.push(default);
    }
    let types: HashMap<String, String> = ctx
        .store
        .find("Account", &[("company", Value::from(company.as_str()))])?
        .iter()
        .map(|r| (get(r, "name").to_string(), get(r, "root_type").to_string()))
        .collect();
    let index: HashMap<String, usize> = centers
        .iter()
        .enumerate()
        .map(|(i, r)| (get(r, "name").to_string(), i))
        .collect();
    let closing = on(&filters, "with_period_closing_entry");
    let (mut income, mut expense) = (vec![0.0; centers.len()], vec![0.0; centers.len()]);
    let (mut total_income, mut total_expense) = (0.0, 0.0);
    for entry in ledger_rows(ctx, &filters, &books, closing)? {
        let Some(&i) = index.get(get(&entry, &field)) else {
            continue;
        };
        if get(&entry, "is_opening") == "Yes" {
            continue;
        }
        let balance = num(&entry, "debit") - num(&entry, "credit");
        match types.get(get(&entry, "account")).map(String::as_str) {
            Some("Income") => {
                income[i] -= balance;
                total_income -= balance;
            }
            Some("Expense") => {
                expense[i] += balance;
                total_expense += balance;
            }
            _ => {}
        }
    }
    for (i, center) in centers.iter_mut().enumerate() {
        center.insert("income".into(), number(income[i]));
        center.insert("expense".into(), number(expense[i]));
        center.insert("gross_profit_loss".into(), number(income[i] - expense[i]));
    }
    let keys: Vec<String> = ["income", "expense", "gross_profit_loss"]
        .map(String::from)
        .into();
    accumulate(&mut centers, &keys);

    let cutoff = zero_cutoff(ctx, &currency)?;
    let rounding = ctx.numbers.rounding;
    let mut data: Vec<Row> = Vec::new();
    for center in &centers {
        let title = match get(center, "account_name") {
            "" => get(center, "name"),
            title => title,
        };
        let mut line = row([
            ("account_name", Value::from(title)),
            ("account", Value::from(get(center, "name"))),
            ("parent_account", Value::from(get(center, "parent_account"))),
            ("indent", center.get("indent").cloned().unwrap_or(Value::from(0))),
            (
                "fiscal_year",
                filters.get("fiscal_year").cloned().unwrap_or(Value::Null),
            ),
            ("currency", Value::from(currency.as_str())),
            ("based_on", Value::from(based_on.as_str())),
        ]);
        let mut has_value = false;
        for key in &keys {
            let value = frappe_core::float::rounded(num(center, key), 3, rounding);
            line.insert(key.clone(), number(value));
            has_value |= value.abs() >= cutoff;
        }
        line.insert("has_value".into(), Value::from(has_value));
        data.push(line);
    }
    data.push(Row::new());
    data.push(row([
        ("cost_center", Value::Null),
        ("account_name", Value::from("'Total'")),
        ("warn_if_negative", Value::from(true)),
        ("income", number(total_income)),
        ("expense", number(total_expense)),
        ("gross_profit_loss", number(total_income - total_expense)),
        ("account", Value::from("'Total'")),
        ("parent_account", Value::Null),
        ("indent", Value::from(0)),
        ("has_value", Value::from(true)),
    ]));
    let data = filter_out_zero_value_rows(data, &tree, on(&filters, "show_zero_values"));
    Ok(ReportResult {
        columns,
        result: data,
        message,
        ..ReportResult::default()
    })
}

pub fn dimension_balance(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let (filters, message) = trial_balance::validate_filters(ctx, filters)?;
    let company = get(&filters, "company").to_string();
    company_permitted(ctx, &company)?;
    let doctype = get(&filters, "dimension").to_string();
    let field = dimension_field(ctx, &doctype)?;
    let values: Vec<String> = dimension_rows(ctx, &doctype, &company)?
        .iter()
        .map(|r| get(r, "name").to_string())
        .collect();
    if values.is_empty() {
        return Ok(ReportResult::default());
    }
    let mut columns = vec![
        column("account", "Account", "Link", "Account", 300),
        Column::new("currency", "Currency", "Link").options("Currency"),
    ];
    for value in &values {
        columns.push(column(&scrub(value), value, "Currency", "currency", 150));
    }
    columns.push(column("total", "Total", "Currency", "currency", 150));
    let currency = company_currency(ctx, &company)?;
    let accounts = ctx
        .store
        .find("Account", &[("company", Value::from(company.as_str()))])?;
    let tree = filter_accounts(accounts);
    let mut accounts = tree.accounts.clone();
    let index: HashMap<String, usize> = accounts
        .iter()
        .enumerate()
        .map(|(i, r)| (get(r, "name").to_string(), i))
        .collect();
    let books = vec![get(&filters, "finance_book").to_string()];
    for entry in ledger_rows(ctx, &filters, &books, false)? {
        let value = get(&entry, &field).to_string();
        let Some(&i) = index.get(get(&entry, "account")) else {
            continue;
        };
        if values.contains(&value) {
            let key = scrub(&value);
            let total = num(&accounts[i], &key) + num(&entry, "debit") - num(&entry, "credit");
            accounts[i].insert(key, number(total));
        }
    }
    let keys: Vec<String> = values.iter().map(|v| scrub(v)).collect();
    accumulate(&mut accounts, &keys);
    let cutoff = zero_cutoff(ctx, &currency)?;
    let rounding = ctx.numbers.rounding;
    let mut data = Vec::new();
    for account in &accounts {
        let title = get(account, "account_name");
        let title = match get(account, "account_number") {
            "" => title.to_string(),
            code => format!("{code} - {title}"),
        };
        let mut line = row([
            ("account", Value::from(get(account, "name"))),
            (
                "is_group",
                account.get("is_group").cloned().unwrap_or(Value::Null),
            ),
            ("parent_account", Value::from(get(account, "parent_account"))),
            ("indent", account.get("indent").cloned().unwrap_or(Value::from(0))),
            ("from_date", Value::from(get(&filters, "from_date"))),
            ("to_date", Value::from(get(&filters, "to_date"))),
            ("currency", Value::from(currency.as_str())),
            ("account_name", Value::from(title)),
        ]);
        let (mut total, mut has_value) = (0.0, false);
        for key in &keys {
            let value = frappe_core::float::rounded(num(account, key), 3, rounding);
            line.insert(key.clone(), number(value));
            if value.abs() >= cutoff {
                has_value = true;
                total += value;
            }
        }
        line.insert("has_value".into(), Value::from(has_value));
        line.insert("total".into(), number(total));
        data.push(line);
    }
    let data = filter_out_zero_value_rows(data, &tree, false);
    Ok(ReportResult {
        columns,
        result: data,
        message,
        ..ReportResult::default()
    })
}
