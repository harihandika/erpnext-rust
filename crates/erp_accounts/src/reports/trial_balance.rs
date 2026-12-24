//! Laporan Trial Balance (ACC-07-054). Port `accounts/report/trial_balance/trial_balance.py`.
//!
//! Saldo pembuka diambil dari Account Closing Balance PCV terakhir sebelum `from_date` (ditambah GL sesudahnya)
//! atau langsung dari GL; mutasi periode dari GL. [`build`] adalah perhitungan murni yang dibandingkan dengan
//! Python (`tools/golden/trial_balance.py`).
//!
//! Belum: `presentation_currency`/reporting currency lain, snapshot DuckDB, dan cek permission Company.

use std::collections::HashMap;

use frappe_core::meta::chrono::{Duration, NaiveDate};
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use super::financial_statements::{
    LedgerFilter, Tree, filter_accounts, filter_out_zero_value_rows, single_flag, zero_cutoff,
};
use super::{company_currency, date, get, num, number, on, text, throw};

const VALUE_FIELDS: [&str; 6] = [
    "opening_debit",
    "opening_credit",
    "debit",
    "credit",
    "closing_debit",
    "closing_credit",
];

const PCV: &str = "Period Closing Voucher";

/// `prepare_opening_closing`: debit/kredit pembuka dan penutup dinetokan menurut sisi normal akun.
pub(crate) fn prepare_opening_closing(row: &mut Row) {
    let side = if matches!(get(row, "root_type"), "Asset" | "Equity" | "Expense") {
        "debit"
    } else {
        "credit"
    };
    let reverse = if side == "debit" { "credit" } else { "debit" };
    for kind in ["opening", "closing"] {
        let (valid, rev) = (format!("{kind}_{side}"), format!("{kind}_{reverse}"));
        let value = num(row, &valid) - num(row, &rev);
        if value < 0.0 {
            row.insert(rev, number(value.abs()));
            row.insert(valid, number(0.0));
        } else {
            row.insert(valid, number(value));
            row.insert(rev, number(0.0));
        }
    }
}

/// Saldo (debit, kredit) per akun.
pub type Balances = HashMap<String, (f64, f64)>;

/// Bagian murni laporan: `calculate_values`, `accumulate_values_into_parents`, `prepare_data`, dan
/// `filter_out_zero_value_rows`. `accounts` urut `lft`.
pub fn build(
    filters: &Row,
    accounts: Vec<Row>,
    opening: &Balances,
    period: &Balances,
    currency: &str,
    cutoff: f64,
) -> Vec<Row> {
    if accounts.is_empty() {
        return Vec::new();
    }
    let tree = filter_accounts(accounts);
    let net = on(filters, "show_net_values");
    let mut data = account_rows(filters, &tree, (opening, period), currency, cutoff, net);
    let show_groups = on(filters, "show_group_accounts");
    if !show_groups {
        data = hide_group_accounts(data);
    }
    let total = total_row(&data, show_groups, currency);
    data.push(Row::new());
    data.push(total);
    filter_out_zero_value_rows(data, &tree, on(filters, "show_zero_values"))
}

/// `calculate_values`, `accumulate_values_into_parents`, dan baris per akun. `net_again`: `prepare_data` Trial
/// Balance menetokan sekali lagi bila `show_net_values` (`parent_children_map.get(d.account)` selalu memakai
/// kunci akar), sedangkan versi konsolidasi tidak.
pub(crate) fn account_rows(
    filters: &Row,
    tree: &Tree,
    (opening, period): (&Balances, &Balances),
    currency: &str,
    cutoff: f64,
    net_again: bool,
) -> Vec<Row> {
    let mut accounts = tree.accounts.clone();
    let show_net_values = on(filters, "show_net_values");
    for d in &mut accounts {
        let name = get(d, "name").to_string();
        let (od, oc) = opening.get(&name).copied().unwrap_or((0.0, 0.0));
        let (pd, pc) = period.get(&name).copied().unwrap_or((0.0, 0.0));
        for (key, value) in [
            ("opening_debit", od),
            ("opening_credit", oc),
            ("debit", pd),
            ("credit", pc),
            ("closing_debit", od + pd),
            ("closing_credit", oc + pc),
        ] {
            d.insert(key.into(), number(value));
        }
        if show_net_values {
            prepare_opening_closing(d);
        }
    }
    let index: HashMap<String, usize> = accounts
        .iter()
        .enumerate()
        .map(|(i, a)| (get(a, "name").to_string(), i))
        .collect();
    for i in (0..accounts.len()).rev() {
        let Some(&p) = index.get(get(&accounts[i], "parent_account")) else {
            continue;
        };
        for key in VALUE_FIELDS {
            let value = num(&accounts[p], key) + num(&accounts[i], key);
            accounts[p].insert(key.into(), number(value));
        }
    }
    let mut data = Vec::new();
    for d in &mut accounts {
        if net_again {
            prepare_opening_closing(d);
        }
        let number_text = text(d.get("account_number"));
        let name = get(d, "account_name");
        let mut row = Row::new();
        row.insert("account".into(), d.get("name").cloned().unwrap_or(Value::Null));
        row.insert(
            "parent_account".into(),
            d.get("parent_account").cloned().unwrap_or(Value::Null),
        );
        row.insert("indent".into(), d.get("indent").cloned().unwrap_or(Value::Null));
        row.insert(
            "from_date".into(),
            filters.get("from_date").cloned().unwrap_or(Value::Null),
        );
        row.insert(
            "to_date".into(),
            filters.get("to_date").cloned().unwrap_or(Value::Null),
        );
        row.insert("currency".into(), Value::from(currency));
        row.insert(
            "is_group_account".into(),
            d.get("is_group").cloned().unwrap_or(Value::Null),
        );
        row.insert(
            "acc_name".into(),
            d.get("account_name").cloned().unwrap_or(Value::Null),
        );
        row.insert(
            "acc_number".into(),
            d.get("account_number").cloned().unwrap_or(Value::Null),
        );
        let label = if number_text.is_empty() {
            name.to_string()
        } else {
            format!("{number_text} - {name}")
        };
        row.insert("account_name".into(), Value::from(label));
        let mut has_value = false;
        for key in VALUE_FIELDS {
            let value = num(d, key);
            row.insert(key.into(), number(value));
            has_value |= value.abs() >= cutoff;
        }
        row.insert("has_value".into(), Value::from(has_value));
        data.push(row);
    }
    data
}

pub(crate) fn hide_group_accounts(data: Vec<Row>) -> Vec<Row> {
    data.into_iter()
        .filter(|d| !on(d, "is_group_account"))
        .map(|mut d| {
            d.insert("indent".into(), Value::from(0));
            d
        })
        .collect()
}

/// `calculate_total_row`.
pub(crate) fn total_row(data: &[Row], show_groups: bool, currency: &str) -> Row {
    let mut total = Row::new();
    total.insert("account".into(), Value::from("'Total'"));
    total.insert("account_name".into(), Value::from("'Total'"));
    total.insert("warn_if_negative".into(), Value::from(true));
    for key in VALUE_FIELDS {
        let sum: f64 = data
            .iter()
            .filter(|d| !show_groups || get(d, "parent_account").is_empty())
            .map(|d| num(d, key))
            .sum();
        total.insert(key.into(), number(sum));
    }
    total.insert("parent_account".into(), Value::Null);
    total.insert("indent".into(), Value::from(0));
    total.insert("has_value".into(), Value::from(true));
    total.insert("currency".into(), Value::from(currency));
    total.insert("is_total_row".into(), Value::from(1));
    total
}

/// Jumlah (debit, kredit) per akun (`SUM ... GROUP BY account`).
fn sums<'a>(rows: impl Iterator<Item = &'a Row>) -> Balances {
    let mut out = Balances::new();
    for r in rows {
        let entry = out.entry(get(r, "account").to_string()).or_insert((0.0, 0.0));
        entry.0 += num(r, "debit");
        entry.1 += num(r, "credit");
    }
    out
}

/// `get_opening_balances`: saldo pembuka akun Neraca dan Laba Rugi.
fn opening_balances(
    ctx: &mut Ctx<'_>,
    filters: &Row,
    ledger: &LedgerFilter,
    report_types: &HashMap<String, String>,
    ignore_is_opening: bool,
) -> Result<Balances> {
    let (Some(from), Some(year_start)) = (date(filters, "from_date"), date(filters, "year_start_date"))
    else {
        return Ok(Balances::new());
    };
    let with_pcv = on(filters, "with_period_closing_entry_for_opening");
    let ignore_closing_balances = single_flag(ctx, "Accounts Settings", "ignore_account_closing_balance")?;
    let last_pcv = if ignore_closing_balances {
        None
    } else {
        ctx.store
            .find(
                PCV,
                &[
                    ("company", Value::from(ledger.company.as_str())),
                    ("docstatus", Value::from(1)),
                ],
            )?
            .into_iter()
            .filter(|r| date(r, "period_end_date").is_some_and(|d| d < from))
            .max_by_key(|r| date(r, "period_end_date"))
    };
    let gl = ctx.store.find(
        "GL Entry",
        &[
            ("company", Value::from(ledger.company.as_str())),
            ("is_cancelled", Value::from(0)),
        ],
    )?;
    let acb = match &last_pcv {
        Some(pcv) => ctx.store.find(
            "Account Closing Balance",
            &[("period_closing_voucher", Value::from(get(pcv, "name")))],
        )?,
        None => Vec::new(),
    };
    let mut out = Balances::new();
    for report_type in ["Balance Sheet", "Profit and Loss"] {
        let of_type = |r: &Row| report_types.get(get(r, "account")).map(String::as_str) == Some(report_type);
        // Hanya baris GL: saldo Laba Rugi di Account Closing Balance tetap dibawa (seperti Python).
        let pl_limit = |r: &Row| {
            on(filters, "show_unclosed_fy_pl_balances")
                || report_type != "Profit and Loss"
                || date(r, "posting_date").is_some_and(|d| d >= year_start)
        };
        let mut rows: Vec<&Row> = Vec::new();
        if let Some(pcv) = &last_pcv {
            rows.extend(acb.iter().filter(|r| {
                of_type(r) && ledger.matches(r) && (with_pcv || !on(r, "is_period_closing_voucher_entry"))
            }));
            let end = date(pcv, "period_end_date");
            if end.is_some_and(|e| e < from - Duration::days(1)) {
                let start = end.map(|e| e + Duration::days(1));
                rows.extend(gl.iter().filter(|r| {
                    let d = date(r, "posting_date");
                    of_type(r)
                        && ledger.matches(r)
                        && d >= start
                        && d < Some(from)
                        && (ignore_is_opening || get(r, "is_opening") == "No")
                        && pl_limit(r)
                        && (with_pcv || get(r, "voucher_type") != PCV)
                }));
            }
        } else {
            rows.extend(gl.iter().filter(|r| {
                let d = date(r, "posting_date");
                let before = d < Some(from) && d.is_some();
                of_type(r)
                    && ledger.matches(r)
                    && (before || (!ignore_is_opening && get(r, "is_opening") == "Yes"))
                    && pl_limit(r)
                    && (with_pcv || get(r, "voucher_type") != PCV)
            }));
        }
        for (account, (debit, credit)) in sums(rows.into_iter()) {
            let entry = out.entry(account).or_insert((0.0, 0.0));
            entry.0 += debit;
            entry.1 += credit;
        }
    }
    Ok(out)
}

pub(crate) fn columns() -> Vec<Column> {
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
    for (field, label) in [
        ("opening_debit", "Opening (Dr)"),
        ("opening_credit", "Opening (Cr)"),
        ("debit", "Debit"),
        ("credit", "Credit"),
        ("closing_debit", "Closing (Dr)"),
        ("closing_credit", "Closing (Cr)"),
    ] {
        columns.push(width(
            Column::new(field, label, "Currency").options("currency"),
            120,
        ));
    }
    columns
}

/// `validate_filters`: tanggal diisi dari tahun buku dan dibatasi ke dalamnya.
pub(crate) fn validate_filters(ctx: &mut Ctx<'_>, filters: &Row) -> Result<(Row, Option<String>)> {
    let year = get(filters, "fiscal_year");
    if year.is_empty() {
        // `_("Fiscal Year {0} is required").format(filters.fiscal_year)`: None ditulis apa adanya.
        let shown = if filters.get("fiscal_year").is_none_or(Value::is_null) {
            "None"
        } else {
            year
        };
        return throw(format!("Fiscal Year {shown} is required"));
    }
    let Some(fy) = frappe_core::store::get(ctx.store, "Fiscal Year", year)? else {
        return throw(format!("Fiscal Year {year} does not exist"));
    };
    let (Some(start), Some(end)) = (date(&fy, "year_start_date"), date(&fy, "year_end_date")) else {
        return throw(format!("Fiscal Year {year} does not exist"));
    };
    let mut filters = filters.clone();
    let mut from = date(&filters, "from_date").unwrap_or(start);
    let mut to = date(&filters, "to_date").unwrap_or(end);
    let set = |f: &mut Row, k: &str, d: NaiveDate| {
        f.insert(k.into(), Value::from(d.to_string()));
    };
    set(&mut filters, "from_date", from);
    set(&mut filters, "to_date", to);
    if from > to {
        return throw("From Date cannot be greater than To Date");
    }
    let mut message = None;
    if from < start || from > end {
        message = Some(format!(
            "From Date should be within the Fiscal Year. Assuming From Date = {}",
            start.format("%d-%m-%Y")
        ));
        from = start;
    }
    if to < start || to > end {
        message = Some(format!(
            "To Date should be within the Fiscal Year. Assuming To Date = {}",
            end.format("%d-%m-%Y")
        ));
        to = end;
    }
    set(&mut filters, "from_date", from);
    set(&mut filters, "to_date", to);
    set(&mut filters, "year_start_date", start);
    set(&mut filters, "year_end_date", end);
    Ok((filters, message))
}

/// Akun company urut `lft`, saldo pembuka, dan mutasi periode. `filters` sudah divalidasi dan memuat
/// `company` yang sama.
pub(crate) fn ledger_balances(
    ctx: &mut Ctx<'_>,
    filters: &Row,
    company: &str,
) -> Result<(Vec<Row>, Balances, Balances)> {
    let mut accounts = ctx.store.find("Account", &[("company", Value::from(company))])?;
    accounts.sort_by_key(|a| a.get("lft").map_or(0, |v| cint(v, 0)));
    if accounts.is_empty() {
        return Ok((accounts, Balances::new(), Balances::new()));
    }
    let report_types: HashMap<String, String> = ctx
        .store
        .find("Account", &[])?
        .iter()
        .map(|a| (get(a, "name").to_string(), get(a, "report_type").to_string()))
        .collect();
    let ignore_is_opening = single_flag(ctx, "Accounts Settings", "ignore_is_opening_check_for_reporting")?;
    let mut ledger = LedgerFilter::new(ctx, filters)?;
    // Saldo pembuka menyaring finance book hanya bila ada Finance Book.
    let has_books = ctx.registry.has("Finance Book") && !ctx.store.find("Finance Book", &[])?.is_empty();
    let period_ledger = ledger.clone();
    if !has_books {
        ledger.finance_books = None;
    }
    let opening = opening_balances(ctx, filters, &ledger, &report_types, ignore_is_opening)?;
    let (from, to) = (date(filters, "from_date"), date(filters, "to_date"));
    let with_current_pcv = on(filters, "with_period_closing_entry_for_current_period");
    let leaves: Vec<String> = accounts.iter().map(|a| get(a, "name").to_string()).collect();
    let gl = ctx.store.find(
        "GL Entry",
        &[
            ("company", Value::from(company)),
            ("is_cancelled", Value::from(0)),
        ],
    )?;
    let rows = gl.iter().filter(|r| {
        let d = date(r, "posting_date");
        d.is_some()
            && d >= from
            && d <= to
            && (ignore_is_opening || get(r, "is_opening") == "No")
            && (with_current_pcv || get(r, "voucher_type") != PCV)
            && leaves.iter().any(|l| l == get(r, "account"))
            && period_ledger.matches(r)
    });
    let period = sums(rows);
    Ok((accounts, opening, period))
}

/// `execute(filters)`.
pub fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let (filters, message) = validate_filters(ctx, filters)?;
    let company = get(&filters, "company").to_string();
    let currency = company_currency(ctx, &company)?;
    let presentation = get(&filters, "presentation_currency");
    if !presentation.is_empty() && presentation != currency {
        return throw(
            "Trial Balance in a presentation currency other than the company currency is not supported yet",
        );
    }
    let (accounts, opening, period) = ledger_balances(ctx, &filters, &company)?;
    if accounts.is_empty() {
        return Ok(ReportResult {
            columns: columns(),
            message,
            ..ReportResult::default()
        });
    }
    let cutoff = zero_cutoff(ctx, &currency)?;
    let result = build(&filters, accounts, &opening, &period, &currency, cutoff);
    Ok(ReportResult {
        columns: columns(),
        result,
        message,
        ..ReportResult::default()
    })
}
