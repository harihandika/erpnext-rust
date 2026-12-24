//! Balance Sheet (ACC-07-008) dan Profit and Loss Statement (ACC-07-040). Port
//! `accounts/report/financial_statements.py`, `balance_sheet.py`, dan `profit_and_loss_statement.py`, plus
//! bantuan pohon akun yang juga dipakai Trial Balance.
//!
//! Belum: `report_template` (Financial Report Template), `group_by_dimension`, `presentation_currency` lain
//! (ditolak "not supported yet"), view Growth/Margin, chart, dan snapshot DuckDB.

pub mod cash_flow;
pub mod gross_net;
pub mod ratios;

use std::collections::{HashMap, HashSet};

use erp_accounts_core::controllers::get_fiscal_year;
use erp_accounts_core::general_ledger::dimension_fields;
use frappe_core::float::rounded;
use frappe_core::meta::chrono::{Datelike, Duration, Months, NaiveDate};
use frappe_core::meta::serde_json::Value;
use frappe_core::num::{Rounding, cint};
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result, single};

use super::{company_currency, date, get, list, num, number, on, text, throw, with_children};

const PCV: &str = "Period Closing Voucher";

// ---------------------------------------------------------------------------------------------------------
// Pohon akun

/// `sort_accounts`: akar urut Neraca lalu Laba Rugi (Asset, Liability, Equity, Income, Expense); bagan bernomor
/// dan anak urut nama. Urutan setara dijaga (sort stabil, sama dengan pembanding Python).
pub(crate) fn sort_accounts(accounts: &mut [Row], is_root: bool) {
    let numbered = |r: &Row| {
        let name = get(r, "name");
        let head: String = name
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        !head.is_empty() && head.chars().all(|c| c.is_ascii_digit())
    };
    let rank = |r: &Row| -> (u8, u8) {
        let report = u8::from(get(r, "report_type") != "Balance Sheet");
        let root = match get(r, "root_type") {
            "Asset" => 0,
            "Liability" => 1,
            "Equity" => 2,
            "Income" => 3,
            "Expense" => 4,
            _ => 5,
        };
        (report, root)
    };
    if accounts.iter().any(numbered) || !is_root {
        // Python memakai nama bila nama baris pertama bernomor; tanpa nomor dan bukan akar juga nama.
        accounts.sort_by(|a, b| get(a, "name").cmp(get(b, "name")));
    } else {
        accounts.sort_by_key(|a| rank(a));
    }
}

/// Hasil `filter_accounts`.
#[derive(Debug, Default)]
pub(crate) struct Tree {
    /// Akun dalam urutan tampil, dengan `indent`.
    pub accounts: Vec<Row>,
    /// `parent_children_map`: induk -> nama anak (`""` = akar).
    pub children: HashMap<String, Vec<String>>,
}

/// `filter_accounts(accounts, depth=20)`.
pub(crate) fn filter_accounts(accounts: Vec<Row>) -> Tree {
    let mut by_parent: HashMap<String, Vec<Row>> = HashMap::new();
    for account in accounts {
        let parent = get(&account, "parent_account").to_string();
        by_parent.entry(parent).or_default().push(account);
    }
    let children: HashMap<String, Vec<String>> = by_parent
        .iter()
        .map(|(p, rows)| {
            (
                p.clone(),
                rows.iter().map(|r| get(r, "name").to_string()).collect(),
            )
        })
        .collect();
    let mut out = Vec::new();
    fn add(by_parent: &mut HashMap<String, Vec<Row>>, parent: &str, level: i64, out: &mut Vec<Row>) {
        if level >= 20 {
            return;
        }
        let Some(mut rows) = by_parent.remove(parent) else {
            return;
        };
        sort_accounts(&mut rows, parent.is_empty());
        for mut row in rows {
            row.insert("indent".into(), Value::from(level));
            let name = get(&row, "name").to_string();
            out.push(row);
            add(by_parent, &name, level + 1, out);
        }
    }
    add(&mut by_parent, "", 0, &mut out);
    Tree {
        accounts: out,
        children,
    }
}

/// `filter_out_zero_value_rows`: baris bernilai beserta semua induknya (walau saldo induk nol). Baris kosong
/// (tanpa `account`) hanya ikut bila `show_zero_values`.
pub(crate) fn filter_out_zero_value_rows(data: Vec<Row>, tree: &Tree, show_zero_values: bool) -> Vec<Row> {
    fn account(d: &Row) -> &str {
        d.get("account").and_then(Value::as_str).unwrap_or("")
    }
    let parents: HashMap<&str, &str> = tree
        .children
        .iter()
        .filter(|(parent, _)| !parent.is_empty())
        .flat_map(|(parent, kids)| kids.iter().map(move |k| (k.as_str(), parent.as_str())))
        .collect();
    let mut shown: HashSet<String> = HashSet::new();
    for d in data.iter().filter(|d| show_zero_values || on(d, "has_value")) {
        let mut name = account(d);
        while shown.insert(name.to_string()) {
            match parents.get(name) {
                Some(parent) => name = parent,
                None => break,
            }
        }
    }
    data.into_iter().filter(|d| shown.contains(account(d))).collect()
}

/// `get_zero_cutoff(currency)`.
pub(crate) fn zero_cutoff(ctx: &mut Ctx<'_>, currency: &str) -> Result<f64> {
    let units = if ctx.registry.has("Currency") {
        frappe_core::store::get(ctx.store, "Currency", currency)?
            .and_then(|r| r.get("fraction_units").cloned())
            .filter(|v| !v.is_null())
            .map_or(100, |v| cint(&v, 0))
    } else {
        100
    };
    Ok(0.5 / if units == 0 { 1.0 } else { units as f64 })
}

// ---------------------------------------------------------------------------------------------------------
// Saringan GL

/// Saringan dimensi dan finance book GL (`apply_additional_conditions`).
#[derive(Debug, Default, Clone)]
pub(crate) struct LedgerFilter {
    pub company: String,
    pub projects: Vec<String>,
    pub cost_centers: Vec<String>,
    /// Nilai finance book yang diterima (selain kosong); `None` = tanpa saringan.
    pub finance_books: Option<Vec<String>>,
    pub dimensions: Vec<(String, Vec<String>)>,
}

impl LedgerFilter {
    pub(crate) fn new(ctx: &mut Ctx<'_>, filters: &Row) -> Result<LedgerFilter> {
        let company = get(filters, "company").to_string();
        let mut books = vec![get(filters, "finance_book").to_string()];
        if on(filters, "include_default_book_entries") {
            let fb = frappe_core::store::get(ctx.store, "Company", &company)?
                .map(|r| get(&r, "default_finance_book").to_string())
                .unwrap_or_default();
            if !books[0].is_empty() && !fb.is_empty() && books[0] != fb {
                return throw("To use a different finance book, please uncheck 'Include Default FB Entries'");
            }
            books.push(fb);
        }
        let mut dimensions = Vec::new();
        for field in dimension_fields(ctx)? {
            let values = list(filters, &field);
            if !values.is_empty() {
                dimensions.push((field, values));
            }
        }
        Ok(LedgerFilter {
            company,
            projects: list(filters, "project"),
            cost_centers: with_children(ctx, "Cost Center", &list(filters, "cost_center"))?,
            finance_books: Some(books),
            dimensions,
        })
    }

    pub(crate) fn matches(&self, r: &Row) -> bool {
        let inside = |values: &[String], v: &str| values.is_empty() || values.iter().any(|x| x == v);
        let fb = get(r, "finance_book");
        get(r, "company") == self.company
            && inside(&self.projects, get(r, "project"))
            && inside(&self.cost_centers, get(r, "cost_center"))
            && self
                .finance_books
                .as_ref()
                .is_none_or(|books| fb.is_empty() || books.iter().any(|b| b == fb))
            && self.dimensions.iter().all(|(f, v)| inside(v, get(r, f)))
    }
}

pub(crate) fn single_flag(ctx: &mut Ctx<'_>, doctype: &str, field: &str) -> Result<bool> {
    if !ctx.registry.has(doctype) {
        return Ok(false);
    }
    Ok(cint(&single::get_value(ctx, doctype, field)?, 0) != 0)
}

// ---------------------------------------------------------------------------------------------------------
// Periode

/// Satu periode laporan (`period_list`).
#[derive(Debug, Clone)]
pub struct Period {
    /// Kunci kolom (`dec_2026`).
    pub key: String,
    /// Judul kolom.
    pub label: String,
    /// Awal periode.
    pub from_date: NaiveDate,
    /// Akhir periode.
    pub to_date: NaiveDate,
    /// Awal rentang laporan.
    pub year_start_date: NaiveDate,
    /// Akhir rentang laporan.
    pub year_end_date: NaiveDate,
    /// Tahun buku `to_date`.
    pub to_date_fiscal_year: String,
    /// Awal tahun buku `from_date`.
    pub from_date_fiscal_year_start_date: NaiveDate,
}

fn add_months(date: NaiveDate, months: u32) -> NaiveDate {
    date.checked_add_months(Months::new(months)).unwrap_or(date)
}

fn month(date: NaiveDate) -> String {
    date.format("%b").to_string()
}

/// `get_label`.
fn label(periodicity: &str, from: NaiveDate, to: NaiveDate) -> String {
    if periodicity == "Yearly" {
        if from.year() == to.year() {
            from.year().to_string()
        } else {
            format!("{}-{}", from.year(), to.year())
        }
    } else {
        format!(
            "{} {:02}-{} {:02}",
            month(from),
            from.year() % 100,
            month(to),
            to.year() % 100
        )
    }
}

/// `get_period_list` (tanpa `split_on_fiscal_year`).
pub fn get_period_list(ctx: &mut Ctx<'_>, filters: &Row, accumulated_values: bool) -> Result<Vec<Period>> {
    period_list(ctx, filters, accumulated_values, false)
}

/// `get_period_list`; `split` memotong periode di akhir tahun buku (`split_on_fiscal_year`).
fn period_list(
    ctx: &mut Ctx<'_>,
    filters: &Row,
    accumulated_values: bool,
    split: bool,
) -> Result<Vec<Period>> {
    let company = get(filters, "company").to_string();
    let (start, end) = if get(filters, "filter_based_on") == "Date Range" {
        let (Some(from), Some(to)) = (
            date(filters, "period_start_date"),
            date(filters, "period_end_date"),
        ) else {
            return throw("From Date and To Date are mandatory");
        };
        if from > to {
            return throw("From Date must be before To Date");
        }
        (from, to)
    } else {
        let row = |ctx: &mut Ctx<'_>, k: &str| -> Result<Row> {
            Ok(frappe_core::store::get(ctx.store, "Fiscal Year", get(filters, k))?.unwrap_or_default())
        };
        let from = date(&row(ctx, "from_fiscal_year")?, "year_start_date");
        let to = date(&row(ctx, "to_fiscal_year")?, "year_end_date");
        // get_fiscal_year_data: min/max tahun buku di antaranya.
        let years: Vec<(NaiveDate, NaiveDate)> = ctx
            .store
            .find("Fiscal Year", &[])?
            .iter()
            .filter_map(|r| Some((date(r, "year_start_date")?, date(r, "year_end_date")?)))
            .filter(|(s, e)| from.is_some_and(|f| *s >= f) && to.is_some_and(|t| *e <= t))
            .collect();
        let (Some(start), Some(end)) = (years.iter().map(|y| y.0).min(), years.iter().map(|y| y.1).max())
        else {
            return throw("Start Year and End Year are mandatory");
        };
        if end < start {
            return throw("End Year cannot be before Start Year");
        }
        (start, end)
    };
    let periodicity = match get(filters, "periodicity") {
        "" => "Yearly",
        p => p,
    };
    let months = match periodicity {
        "Yearly" => 12,
        "Half-Yearly" => 6,
        "Quarterly" => 3,
        "Monthly" => 1,
        other => return throw(format!("Invalid periodicity {other}")),
    };
    let date_range = get(filters, "filter_based_on") == "Date Range";
    let mut periods: Vec<Period> = Vec::new();
    let mut current = start;
    while current <= end {
        let to = if current == start && date_range && periodicity == "Monthly" {
            add_months(current.with_day(1).unwrap_or(current), months)
        } else {
            add_months(current, months)
        } - Duration::days(1);
        let fiscal = get_fiscal_year(ctx, current, Some(&company))?;
        let mut to = to.min(end);
        if split {
            to = to.min(fiscal.2);
        }
        let to_fiscal = get_fiscal_year(ctx, to, Some(&company))?.0;
        periods.push(Period {
            key: String::new(),
            label: String::new(),
            from_date: current,
            to_date: to,
            year_start_date: start,
            year_end_date: end,
            to_date_fiscal_year: to_fiscal,
            from_date_fiscal_year_start_date: fiscal.1,
        });
        current = to + Duration::days(1);
    }
    let mut used: Vec<String> = Vec::new();
    for period in &mut periods {
        let mut key = format!("{}_{}", month(period.to_date), period.to_date.year()).to_lowercase();
        if used.contains(&key) {
            key = format!("{key}_{}", period.to_date.day());
        }
        used.push(key.clone());
        period.label = if periodicity == "Monthly" && !accumulated_values {
            format!("{} {}", month(period.to_date), period.to_date.year())
        } else if !accumulated_values {
            label(periodicity, period.from_date, period.to_date)
        } else {
            label(
                periodicity,
                period.from_date_fiscal_year_start_date.max(start),
                period.to_date,
            )
        };
        period.key = key.replace([' ', '-'], "_");
    }
    Ok(periods)
}

/// `get_period_keys_for_total`.
fn total_keys(periods: &[Period], accumulated_values: bool) -> Vec<String> {
    if accumulated_values {
        periods.last().map(|p| vec![p.key.clone()]).unwrap_or_default()
    } else {
        periods.iter().map(|p| p.key.clone()).collect()
    }
}

// ---------------------------------------------------------------------------------------------------------
// get_data

/// Entri GL ringkas yang dipakai `calculate_values`.
#[derive(Debug, Clone)]
pub struct Entry {
    /// Akun.
    pub account: String,
    /// Tanggal posting (Account Closing Balance: `closing_date`).
    pub posting_date: NaiveDate,
    /// Debit.
    pub debit: f64,
    /// Kredit.
    pub credit: f64,
    /// Tahun buku.
    pub fiscal_year: String,
}

/// Bagian murni `get_data` setelah GL dibaca: nilai per periode, akumulasi ke induk, baris, saringan nol, dan
/// baris total.
#[allow(clippy::too_many_arguments)]
pub fn build_section(
    accounts: Vec<Row>,
    entries: &[Entry],
    periods: &[Period],
    root_type: &str,
    balance_must_be: &str,
    accumulated_values: bool,
    ignore_accumulated_values_for_fy: bool,
    show_zero_values: bool,
    currency: &str,
    cutoff: f64,
    rounding: Rounding,
) -> Vec<Row> {
    if accounts.is_empty() {
        return Vec::new();
    }
    let tree = filter_accounts(accounts);
    let mut accounts = tree.accounts.clone();
    let index: HashMap<String, usize> = accounts
        .iter()
        .enumerate()
        .map(|(i, a)| (get(a, "name").to_string(), i))
        .collect();
    let add = |row: &mut Row, key: &str, value: f64| {
        let total = num(row, key) + value;
        row.insert(key.into(), number(total));
    };
    let year_start = periods.first().map(|p| p.year_start_date);
    for entry in entries {
        let Some(&i) = index.get(&entry.account) else {
            continue;
        };
        let d = &mut accounts[i];
        for period in periods {
            if entry.posting_date <= period.to_date
                && (accumulated_values || entry.posting_date >= period.from_date)
                && (!(accumulated_values && ignore_accumulated_values_for_fy)
                    || entry.fiscal_year == period.to_date_fiscal_year)
            {
                add(d, &period.key, entry.debit - entry.credit);
            }
        }
        if year_start.is_some_and(|s| entry.posting_date < s) {
            add(d, "opening_balance", entry.debit - entry.credit);
        }
    }
    // accumulate_values_into_parents
    for i in (0..accounts.len()).rev() {
        let parent = get(&accounts[i], "parent_account").to_string();
        let Some(&p) = index.get(&parent) else {
            continue;
        };
        let values: Vec<(String, f64)> = periods
            .iter()
            .map(|period| (period.key.clone(), num(&accounts[i], &period.key)))
            .chain([(
                "opening_balance".to_string(),
                num(&accounts[i], "opening_balance"),
            )])
            .collect();
        for (key, value) in values {
            add(&mut accounts[p], &key, value);
        }
    }
    // prepare_data
    let sign = if balance_must_be == "Debit" { 1.0 } else { -1.0 };
    let (year_start, year_end) = (
        periods.first().map(|p| p.year_start_date.to_string()),
        periods.last().map(|p| p.year_end_date.to_string()),
    );
    let keys = total_keys(periods, accumulated_values);
    let mut out = Vec::new();
    for d in &accounts {
        let mut row = Row::new();
        let name = get(d, "name");
        let number_text = text(d.get("account_number"));
        let account_name = get(d, "account_name");
        row.insert("account".into(), Value::from(name));
        row.insert("parent_account".into(), Value::from(get(d, "parent_account")));
        row.insert("indent".into(), number(num(d, "indent")));
        row.insert(
            "year_start_date".into(),
            year_start.clone().map_or(Value::Null, Value::from),
        );
        row.insert(
            "year_end_date".into(),
            year_end.clone().map_or(Value::Null, Value::from),
        );
        row.insert("currency".into(), Value::from(currency));
        for key in ["include_in_gross", "account_type", "is_group"] {
            row.insert(key.into(), d.get(key).cloned().unwrap_or(Value::Null));
        }
        row.insert("opening_balance".into(), number(num(d, "opening_balance") * sign));
        let label = if number_text.is_empty() {
            account_name.to_string()
        } else {
            format!("{number_text} - {account_name}")
        };
        row.insert("account_name".into(), Value::from(label));
        row.insert(
            "acc_name".into(),
            d.get("account_name").cloned().unwrap_or(Value::Null),
        );
        row.insert(
            "acc_number".into(),
            d.get("account_number").cloned().unwrap_or(Value::Null),
        );
        let mut has_value = false;
        for period in periods {
            let mut value = num(d, &period.key);
            if value != 0.0 && balance_must_be == "Credit" {
                value *= -1.0;
            }
            let value = rounded(value, 3, rounding);
            row.insert(period.key.clone(), number(value));
            has_value |= value.abs() >= cutoff;
        }
        row.insert("has_value".into(), Value::from(has_value));
        let total: f64 = keys.iter().map(|k| num(&row, k)).sum();
        row.insert("total".into(), number(rounded(total, 3, rounding)));
        out.push(row);
    }
    let mut out = filter_out_zero_value_rows(out, &tree, show_zero_values);
    if !out.is_empty() {
        // add_total_row
        let title = format!("'Total {root_type} ({balance_must_be})'");
        let mut total = Row::new();
        total.insert("account_name".into(), Value::from(title.as_str()));
        total.insert("account".into(), Value::from(title.as_str()));
        total.insert("currency".into(), Value::from(currency));
        total.insert("opening_balance".into(), number(0.0));
        total.insert("is_total_row".into(), Value::from(1));
        let mut any = false;
        for row in out.iter().filter(|r| get(r, "parent_account").is_empty()) {
            any = true;
            for period in periods {
                add(&mut total, &period.key, num(row, &period.key));
            }
            add(&mut total, "total", num(row, "total"));
            add(&mut total, "opening_balance", num(row, "opening_balance"));
        }
        if any {
            out.push(total);
            out.push(Row::new());
        }
    }
    out
}

/// `get_data(company, root_type, ...)`: baca akun dan GL lalu [`build_section`].
#[allow(clippy::too_many_arguments)]
fn get_data(
    ctx: &mut Ctx<'_>,
    filters: &Row,
    root_type: &str,
    balance_must_be: &str,
    periods: &[Period],
    only_current_fiscal_year: bool,
    ignore_closing_entries: bool,
    ignore_accumulated_values_for_fy: bool,
) -> Result<Vec<Row>> {
    let ledger = LedgerFilter::new(ctx, filters)?;
    let mut accounts: Vec<Row> = ctx.store.find(
        "Account",
        &[
            ("company", Value::from(ledger.company.as_str())),
            ("root_type", Value::from(root_type)),
        ],
    )?;
    accounts.sort_by_key(|a| a.get("lft").map_or(0, |v| cint(v, 0)));
    let leaves: Vec<String> = accounts
        .iter()
        .filter(|a| !on(a, "is_group"))
        .map(|a| get(a, "name").to_string())
        .collect();
    let Some(last) = periods.last() else {
        return Ok(Vec::new());
    };
    let mut from_date = if only_current_fiscal_year {
        periods.first().map(|p| p.year_start_date)
    } else {
        None
    };
    let to_date = last.to_date;
    let mut entries: Vec<Entry> = Vec::new();
    let mut ignore_opening = false;
    let ignore_closing_balances = single_flag(ctx, "Accounts Settings", "ignore_account_closing_balance")?;
    if from_date.is_none() && !ignore_closing_balances {
        let period_start = date(filters, "period_start_date");
        let last_pcv = ctx
            .store
            .find(
                PCV,
                &[
                    ("company", Value::from(ledger.company.as_str())),
                    ("docstatus", Value::from(1)),
                ],
            )?
            .into_iter()
            .filter(|r| date(r, "period_end_date").is_some_and(|d| period_start.is_some_and(|s| d < s)))
            .max_by_key(|r| date(r, "period_end_date"));
        if let Some(pcv) = last_pcv {
            for r in ctx.store.find(
                "Account Closing Balance",
                &[("period_closing_voucher", Value::from(get(&pcv, "name")))],
            )? {
                if !leaves.iter().any(|l| l == get(&r, "account")) || !ledger.matches(&r) {
                    continue;
                }
                if ignore_closing_entries && on(&r, "is_period_closing_voucher_entry") {
                    continue;
                }
                if let Some(d) = date(&r, "closing_date") {
                    entries.push(Entry {
                        account: get(&r, "account").to_string(),
                        posting_date: d,
                        debit: num(&r, "debit"),
                        credit: num(&r, "credit"),
                        fiscal_year: String::new(),
                    });
                }
            }
            from_date = date(&pcv, "period_end_date").map(|d| d + Duration::days(1));
            ignore_opening = true;
        }
    }
    let ignore_is_opening = single_flag(ctx, "Accounts Settings", "ignore_is_opening_check_for_reporting")?;
    for r in ctx.store.find(
        "GL Entry",
        &[
            ("company", Value::from(ledger.company.as_str())),
            ("is_cancelled", Value::from(0)),
        ],
    )? {
        let Some(d) = date(&r, "posting_date") else {
            continue;
        };
        if d > to_date
            || from_date.is_some_and(|f| d < f)
            || (ignore_opening && !ignore_is_opening && get(&r, "is_opening") != "No")
            || (ignore_closing_entries && get(&r, "voucher_type") == PCV)
            || !leaves.iter().any(|l| l == get(&r, "account"))
            || !ledger.matches(&r)
        {
            continue;
        }
        entries.push(Entry {
            account: get(&r, "account").to_string(),
            posting_date: d,
            debit: num(&r, "debit"),
            credit: num(&r, "credit"),
            fiscal_year: get(&r, "fiscal_year").to_string(),
        });
    }
    let currency = currency(ctx, filters)?;
    let cutoff = zero_cutoff(ctx, &currency)?;
    Ok(build_section(
        accounts,
        &entries,
        periods,
        root_type,
        balance_must_be,
        on(filters, "accumulated_values"),
        ignore_accumulated_values_for_fy,
        on(filters, "show_zero_values"),
        &currency,
        cutoff,
        ctx.numbers.rounding,
    ))
}

fn currency(ctx: &mut Ctx<'_>, filters: &Row) -> Result<String> {
    let company = company_currency(ctx, get(filters, "company"))?;
    let presentation = get(filters, "presentation_currency");
    if !presentation.is_empty() && presentation != company {
        return throw(
            "Financial statements in a presentation currency other than the company currency are not supported yet",
        );
    }
    Ok(company)
}

fn prepare(filters: &Row) -> Result<Row> {
    if !get(filters, "report_template").is_empty() || !get(filters, "group_by_dimension").is_empty() {
        return throw("Financial Report Template and Group by Dimension are not supported yet");
    }
    let mut filters = filters.clone();
    if get(&filters, "filter_based_on").is_empty() {
        filters.insert("filter_based_on".into(), Value::from("Fiscal Year"));
    }
    Ok(filters)
}

/// `get_columns` laporan keuangan.
pub(crate) fn columns(periods: &[Period], periodicity: &str, accumulated_values: bool) -> Vec<Column> {
    let width = |mut c: Column, w: u32| {
        c.width = Some(w);
        c
    };
    let mut columns = vec![
        width(Column::new("account", "Account", "Link").options("Account"), 300),
        width(Column::new("acc_name", "Account Name", "Data"), 250),
        width(Column::new("acc_number", "Account Number", "Data"), 120),
        Column::new("currency", "Currency", "Link").options("Currency"),
    ];
    for period in periods {
        columns.push(width(
            Column::new(&period.key, &period.label, "Currency").options("currency"),
            150,
        ));
    }
    if periodicity != "Yearly" && !accumulated_values {
        columns.push(width(
            Column::new("total", "Total", "Currency").options("currency"),
            150,
        ));
    }
    columns
}

fn last_total(rows: &[Row]) -> Option<&Row> {
    // baris total diikuti baris kosong
    if rows.len() > 1 && rows.last().is_some_and(Row::is_empty) {
        rows.get(rows.len() - 2)
    } else {
        rows.last()
    }
}

/// Bagian murni `balance_sheet.execute` sesudah ketiga bagian (Asset, Liability, Equity) dibaca: provisional
/// Profit / Loss, Total (Credit), cek saldo pembuka, dan baris unclosed. Kembalikan (baris, pesan).
pub fn balance_sheet_summary(
    sections: [Vec<Row>; 3],
    periods: &[Period],
    accumulated: bool,
    currency: &str,
    rounding: Rounding,
) -> (Vec<Row>, Option<String>) {
    let [asset, liability, equity] = sections;
    // get_provisional_profit_loss
    let mut provisional = Row::new();
    let mut total_credit = Row::new();
    if !asset.is_empty() {
        let label = |row: &mut Row, title: &str| {
            row.insert("account_name".into(), Value::from(format!("'{title}'")));
            row.insert("account".into(), Value::from(format!("'{title}'")));
            row.insert("warn_if_negative".into(), Value::from(true));
            row.insert("currency".into(), Value::from(currency));
        };
        label(&mut total_credit, "Total (Credit)");
        let mut has_value = false;
        for period in periods {
            let key = &period.key;
            let assets = last_total(&asset).map_or(0.0, |r| num(r, key));
            let mut effective = 0.0;
            for section in [&liability, &equity] {
                if section.last().is_some_and(Row::is_empty) {
                    effective += last_total(section).map_or(0.0, |r| num(r, key));
                }
            }
            let value = assets - effective;
            provisional.insert(key.clone(), number(value));
            total_credit.insert(key.clone(), number(value + effective));
            has_value |= value != 0.0;
        }
        let keys = total_keys(periods, accumulated);
        let sum = |row: &Row| keys.iter().map(|k| num(row, k)).sum::<f64>();
        provisional.insert("total".into(), number(sum(&provisional)));
        total_credit.insert("total".into(), number(sum(&total_credit)));
        if has_value {
            label(&mut provisional, "Provisional Profit / Loss (Credit)");
        }
    }
    // check_opening_balance
    let precision = 2;
    let opening_of = |rows: &[Row]| {
        rounded(
            last_total(rows).map_or(0.0, |r| num(r, "opening_balance")),
            precision,
            rounding,
        )
    };
    let mut opening = 0.0;
    if !asset.is_empty() {
        opening = opening_of(&asset);
    }
    if !liability.is_empty() {
        opening -= opening_of(&liability);
    }
    if !equity.is_empty() {
        opening -= opening_of(&equity);
    }
    let opening = rounded(opening, precision, rounding);
    let message = (opening != 0.0).then(|| "Previous Financial Year is not closed".to_string());
    let mut data: Vec<Row> = Vec::new();
    data.extend(asset);
    data.extend(liability);
    data.extend(equity);
    if opening != 0.0 && accumulated {
        // get_unclosed_profit_loss
        let title = "'Unclosed Fiscal Years Profit / Loss (Credit)'";
        let mut unclosed = Row::new();
        unclosed.insert("account_name".into(), Value::from(title));
        unclosed.insert("account".into(), Value::from(title));
        unclosed.insert("warn_if_negative".into(), Value::from(true));
        unclosed.insert("currency".into(), Value::from(currency));
        unclosed.insert("total".into(), number(opening));
        for period in periods {
            unclosed.insert(period.key.clone(), number(opening));
            if !provisional.is_empty() {
                let value = num(&provisional, &period.key) - opening;
                provisional.insert(period.key.clone(), number(value));
            }
        }
        if !provisional.is_empty() {
            let value = num(&provisional, "total") - opening;
            provisional.insert("total".into(), number(value));
            provisional.insert(
                "account_name".into(),
                Value::from("'Provisional Profit / Loss (Credit)'"),
            );
            provisional.insert(
                "account".into(),
                Value::from("'Provisional Profit / Loss (Credit)'"),
            );
            provisional.insert("warn_if_negative".into(), Value::from(true));
            provisional.insert("currency".into(), Value::from(currency));
        }
        data.push(unclosed);
    }
    if !provisional.is_empty() {
        data.push(provisional);
    }
    if !total_credit.is_empty() {
        data.push(total_credit);
    }
    (data, message)
}

/// `balance_sheet.execute`.
pub fn balance_sheet(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let mut filters = prepare(filters)?;
    let accumulated = on(&filters, "accumulated_values");
    let periods = get_period_list(ctx, &filters, false)?;
    let Some(first) = periods.first() else {
        return Ok(ReportResult::default());
    };
    filters.insert(
        "period_start_date".into(),
        Value::from(first.year_start_date.to_string()),
    );
    let currency = currency(ctx, &filters)?;
    let asset = get_data(ctx, &filters, "Asset", "Debit", &periods, false, false, false)?;
    let liability = get_data(
        ctx,
        &filters,
        "Liability",
        "Credit",
        &periods,
        false,
        false,
        false,
    )?;
    let equity = get_data(ctx, &filters, "Equity", "Credit", &periods, false, false, false)?;
    let rounding = ctx.numbers.rounding;
    let (data, message) = balance_sheet_summary(
        [asset, liability, equity],
        &periods,
        accumulated,
        &currency,
        rounding,
    );
    Ok(ReportResult {
        columns: columns(&periods, get(&filters, "periodicity"), accumulated),
        result: data,
        message,
        ..ReportResult::default()
    })
}

/// `primitive_summary` kedua laporan: (laba bersih P&L, aset - liabilitas + ekuitas). Dipakai Bisect
/// Accounting Statements.
pub(crate) fn primitive_summaries(ctx: &mut Ctx<'_>, filters: &Row) -> Result<(f64, f64)> {
    let mut filters = prepare(filters)?;
    let periods = get_period_list(ctx, &filters, false)?;
    let Some(first) = periods.first() else {
        return Ok((0.0, 0.0));
    };
    let start = first.year_start_date.to_string();
    let total = |rows: &[Row]| {
        let row = last_total(rows);
        periods
            .iter()
            .map(|p| row.map_or(0.0, |r| num(r, &p.key)))
            .sum::<f64>()
    };
    let income = get_data(ctx, &filters, "Income", "Credit", &periods, true, true, false)?;
    let expense = get_data(ctx, &filters, "Expense", "Debit", &periods, true, true, false)?;
    let profit = total(&income) - total(&expense);
    filters.insert("period_start_date".into(), Value::from(start));
    let mut sheet = [0.0; 3];
    for (value, (root, side)) in
        sheet
            .iter_mut()
            .zip([("Asset", "Debit"), ("Liability", "Credit"), ("Equity", "Credit")])
    {
        let rows = get_data(ctx, &filters, root, side, &periods, false, false, false)?;
        // tanpa baris pemisah berarti tidak ada baris total
        if root == "Asset" || rows.last().is_some_and(Row::is_empty) {
            *value = total(&rows);
        }
    }
    Ok((profit, sheet[0] - sheet[1] + sheet[2]))
}

/// `profit_and_loss_statement.execute`.
pub fn profit_and_loss(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let filters = prepare(filters)?;
    let accumulated = on(&filters, "accumulated_values");
    let periods = get_period_list(ctx, &filters, false)?;
    if periods.is_empty() {
        return Ok(ReportResult::default());
    }
    let currency = currency(ctx, &filters)?;
    let income = get_data(ctx, &filters, "Income", "Credit", &periods, true, true, false)?;
    let expense = get_data(ctx, &filters, "Expense", "Debit", &periods, true, true, false)?;
    let rounding = ctx.numbers.rounding;
    // get_net_profit_loss
    let title = "'Profit for the year'";
    let mut net = Row::new();
    net.insert("account_name".into(), Value::from(title));
    net.insert("account".into(), Value::from(title));
    net.insert("warn_if_negative".into(), Value::from(true));
    net.insert("currency".into(), Value::from(currency.as_str()));
    let mut has_value = false;
    let second_last = |rows: &[Row], key: &str| {
        if rows.len() >= 2 {
            rounded(num(&rows[rows.len() - 2], key), 3, rounding)
        } else {
            0.0
        }
    };
    for period in &periods {
        let value = second_last(&income, &period.key) - second_last(&expense, &period.key);
        net.insert(period.key.clone(), number(value));
        has_value |= value != 0.0;
    }
    let total: f64 = total_keys(&periods, accumulated)
        .iter()
        .map(|k| num(&net, k))
        .sum();
    net.insert("total".into(), number(total));
    let mut data = income;
    data.extend(expense);
    if has_value {
        data.push(net);
    }
    Ok(ReportResult {
        columns: columns(&periods, get(&filters, "periodicity"), accumulated),
        result: data,
        ..ReportResult::default()
    })
}
