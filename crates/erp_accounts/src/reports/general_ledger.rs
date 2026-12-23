//! Laporan General Ledger (ACC-07-029). Port `accounts/report/general_ledger/general_ledger.py`.
//!
//! [`execute`] membaca GL Entry lalu menyusun baris pembuka, entri, total, dan penutup per kelompok (akun,
//! pihak, voucher, atau voucher digabung) dengan saldo berjalan. [`build`] adalah bagian perhitungan murni yang
//! dibandingkan langsung dengan Python (`tools/golden/gl_report.py`).
//!
//! Belum: konversi ke `presentation_currency` lain (`convert_to_presentation_currency`; ditolak bila mata uang
//! akun berbeda dari mata uang company), snapshot DuckDB, nilai `__blank__>` pada filter dimensi, dan match
//! condition permission di SQL (baris tetap disaring User Permission oleh kerangka laporan).

use std::collections::{HashMap, HashSet};

use erp_accounts_core::general_ledger::dimension_fields;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{Map, Value};
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result, single};

use super::{
    company_currency, date, get, list, name_map, num, number, on, throw, validate_date_range, with_children,
};
use erp_accounts_core::controllers::get_fiscal_year;

const AMOUNTS: [&str; 4] = [
    "debit",
    "credit",
    "debit_in_account_currency",
    "credit_in_account_currency",
];

/// Data pendukung [`build`] yang dibaca dari database.
#[derive(Debug, Default, Clone)]
pub struct Context {
    /// Akun Laba Rugi company (tidak dihitung dalam saldo pembuka sebelum awal tahun buku).
    pub pl_accounts: HashSet<String>,
    /// Awal tahun buku `from_date`.
    pub year_start: Option<NaiveDate>,
    /// `account_type` per akun (untuk `show_net_values_in_party_account`).
    pub account_types: HashMap<String, String>,
    /// Accounts Settings `enable_immutable_ledger`.
    pub immutable_ledger: bool,
    /// `accounting_dimensions` bila `include_dimensions`.
    pub dimensions: Vec<String>,
}

fn totals_dict() -> Row {
    let mut row = Row::new();
    for key in AMOUNTS {
        row.insert(key.into(), number(0.0));
    }
    row.insert("debit_in_transaction_currency".into(), Value::Null);
    row.insert("credit_in_transaction_currency".into(), Value::Null);
    row
}

#[derive(Debug, Clone)]
struct Totals {
    opening: Row,
    total: Row,
    closing: Row,
}

impl Totals {
    fn new() -> Totals {
        Totals {
            opening: totals_dict(),
            total: totals_dict(),
            closing: totals_dict(),
        }
    }

    fn get(&mut self, key: &str) -> &mut Row {
        match key {
            "opening" => &mut self.opening,
            "total" => &mut self.total,
            _ => &mut self.closing,
        }
    }
}

fn group_by_fields(categorize_by: &str) -> &'static [&'static str] {
    match categorize_by {
        "Categorize by Party" => &["party_type", "party"],
        "Categorize by Voucher (Consolidated)" | "Categorize by Account" => &["account"],
        _ => &["voucher_type", "voucher_no"],
    }
}

fn group_value(gle: &Row, fields: &[&str]) -> Vec<Value> {
    fields
        .iter()
        .map(|f| gle.get(*f).cloned().unwrap_or(Value::Null))
        .collect()
}

/// `update_value_in_dict`.
fn update(filters: &Row, info: &Context, data: &mut Row, total_key: bool, gle: &Row, show_net_values: bool) {
    for key in AMOUNTS {
        let value = num(data, key) + num(gle, key);
        data.insert(key.into(), number(value));
    }
    if on(filters, "add_values_in_transaction_currency") && !total_key {
        for key in ["debit_in_transaction_currency", "credit_in_transaction_currency"] {
            let value = num(data, key) + num(gle, key);
            data.insert(key.into(), number(value));
        }
    }
    let party_account = on(filters, "show_net_values_in_party_account")
        && matches!(
            info.account_types.get(get(data, "account")).map(String::as_str),
            Some("Receivable" | "Payable")
        );
    if party_account || show_net_values {
        let net = num(data, "debit") - num(data, "credit");
        let net_account = num(data, "debit_in_account_currency") - num(data, "credit_in_account_currency");
        let (side, other) = if net < 0.0 {
            ("credit", "debit")
        } else {
            ("debit", "credit")
        };
        data.insert(side.into(), number(net.abs()));
        data.insert(format!("{side}_in_account_currency"), number(net_account.abs()));
        data.insert(other.into(), number(0.0));
        data.insert(format!("{other}_in_account_currency"), number(0.0));
    }
    let current = get(data, "against_voucher");
    let extra = get(gle, "against_voucher");
    if !current.is_empty() && !extra.is_empty() {
        let joined = format!("{current}, {extra}");
        data.insert("against_voucher".into(), Value::from(joined));
    }
}

fn total_row(mut row: Row, label: &str) -> Row {
    row.insert("account".into(), Value::from(format!("'{label}'")));
    row.insert("is_total_row".into(), Value::from(1));
    row
}

fn blank() -> Row {
    let mut row = Row::new();
    row.insert("debit_in_transaction_currency".into(), Value::Null);
    row.insert("credit_in_transaction_currency".into(), Value::Null);
    row
}

/// `get_data_with_opening_closing` + `get_result_as_list`: baris laporan dari GL Entry terurut.
pub fn build(filters: &Row, entries: Vec<Row>, info: &Context) -> Vec<Row> {
    let categorize_by = get(filters, "categorize_by");
    let fields = group_by_fields(categorize_by);
    let consolidated = categorize_by == "Categorize by Voucher (Consolidated)";
    // initialize_gle_map: urutan kelompok mengikuti entri pertama.
    let mut groups: Vec<(Vec<Value>, Totals, Vec<Row>)> = Vec::new();
    for gle in &entries {
        let key = group_value(gle, fields);
        if !groups.iter().any(|(k, _, _)| *k == key) {
            groups.push((key, Totals::new(), Vec::new()));
        }
    }
    let (from_date, to_date) = (date(filters, "from_date"), date(filters, "to_date"));
    let show_opening = on(filters, "show_opening_entries");
    let disable_opening = on(filters, "disable_opening_balance_calculation");
    let mut totals = Totals::new();
    let mut merged: Vec<(Vec<Value>, Row)> = Vec::new();
    for gle in entries {
        let posting_date = date(&gle, "posting_date");
        if let Some(start) = info.year_start {
            if posting_date.is_some_and(|d| d < start) && info.pl_accounts.contains(get(&gle, "account")) {
                continue;
            }
        }
        let key = group_value(&gle, fields);
        let index = groups.iter().position(|(k, _, _)| *k == key).unwrap_or(0);
        let opening = get(&gle, "is_opening") == "Yes";
        if posting_date < from_date || (opening && !show_opening && !disable_opening) {
            if !consolidated {
                let group = &mut groups[index].1;
                update(filters, info, group.get("opening"), true, &gle, true);
                update(filters, info, group.get("closing"), true, &gle, true);
            }
            update(filters, info, totals.get("opening"), true, &gle, true);
            update(filters, info, totals.get("closing"), true, &gle, true);
        } else if posting_date <= to_date || (opening && show_opening) {
            if !consolidated {
                let group = &mut groups[index].1;
                update(filters, info, group.get("total"), true, &gle, false);
                update(filters, info, group.get("closing"), true, &gle, false);
                update(filters, info, totals.get("total"), true, &gle, false);
                update(filters, info, totals.get("closing"), true, &gle, false);
                groups[index].2.push(gle);
            } else {
                let mut key: Vec<Value> = [
                    "posting_date",
                    "voucher_type",
                    "voucher_no",
                    "account",
                    "party_type",
                    "party",
                ]
                .iter()
                .map(|f| gle.get(*f).cloned().unwrap_or(Value::Null))
                .collect();
                if info.immutable_ledger {
                    key.push(gle.get("creation").cloned().unwrap_or(Value::Null));
                }
                if on(filters, "include_dimensions") {
                    for f in info
                        .dimensions
                        .iter()
                        .map(String::as_str)
                        .chain(["cost_center", "project"])
                    {
                        key.push(gle.get(f).cloned().unwrap_or(Value::Null));
                    }
                }
                match merged.iter_mut().find(|(k, _)| *k == key) {
                    Some((_, row)) => update(filters, info, row, false, &gle, false),
                    None => merged.push((key, gle)),
                }
            }
        }
    }
    let mut consolidated_rows = Vec::new();
    for (_, value) in merged {
        update(filters, info, totals.get("total"), true, &value, false);
        update(filters, info, totals.get("closing"), true, &value, false);
        consolidated_rows.push(value);
    }

    let mut data: Vec<Row> = vec![total_row(totals.opening.clone(), "Opening")];
    if categorize_by.is_empty() {
        for (_, _, rows) in groups {
            data.extend(rows);
        }
    } else if !consolidated {
        let voucher = categorize_by == "Categorize by Voucher";
        let set_opening_closing = !voucher;
        for (_, group, rows) in groups {
            if rows.is_empty() {
                continue;
            }
            data.push(blank());
            if set_opening_closing {
                data.push(total_row(group.opening.clone(), "Opening"));
            }
            data.extend(rows);
            data.push(total_row(group.total.clone(), "Total"));
            if set_opening_closing {
                data.push(total_row(group.closing.clone(), "Closing (Opening + Total)"));
            }
        }
        data.push(blank());
    } else {
        data.extend(consolidated_rows);
    }
    data.push(total_row(totals.total, "Total"));
    data.push(total_row(totals.closing, "Closing (Opening + Total)"));

    let account_currency = filters.get("account_currency").cloned().unwrap_or(Value::Null);
    let presentation = filters
        .get("presentation_currency")
        .cloned()
        .unwrap_or(Value::Null);
    let mut balance = 0.0;
    for row in &mut data {
        if get(row, "posting_date").is_empty() {
            balance = 0.0;
        }
        balance += num(row, "debit") - num(row, "credit");
        row.insert("balance".into(), number(balance));
        row.insert("account_currency".into(), account_currency.clone());
        row.insert("presentation_currency".into(), presentation.clone());
    }
    data
}

/// `validate_filters`, `validate_party`, `set_account_currency`.
fn prepare(ctx: &mut Ctx<'_>, mut filters: Row) -> Result<Row> {
    if on(&filters, "print_in_account_currency") && list(&filters, "account").is_empty() {
        return throw("Select an account to print in account currency");
    }
    if get(&filters, "company").is_empty() {
        return throw("Company is mandatory");
    }
    if get(&filters, "from_date").is_empty() || get(&filters, "to_date").is_empty() {
        return throw("<strong>From Date</strong> and <strong>To Date</strong> are mandatory");
    }
    let accounts = list(&filters, "account");
    let groups = name_map(ctx, "Account", "is_group")?;
    for account in &accounts {
        if !groups.contains_key(account) {
            return throw(format!("Account {account} does not exists"));
        }
    }
    if get(&filters, "categorize_by").is_empty() && !get(&filters, "group_by").is_empty() {
        let value = get(&filters, "group_by").replace("Group by", "Categorize by");
        filters.insert("categorize_by".into(), Value::from(value));
    }
    let categorize_by = get(&filters, "categorize_by").to_string();
    if categorize_by == "Categorize by Account"
        && accounts
            .iter()
            .any(|a| groups.get(a).map(String::as_str) != Some("1"))
    {
        return throw("Can not filter based on Child Account, if grouped by Account");
    }
    if !get(&filters, "voucher_no").is_empty() && categorize_by == "Categorize by Voucher" {
        return throw("Can not filter based on Voucher No, if grouped by Voucher");
    }
    validate_date_range(&filters)?;
    let party_type = get(&filters, "party_type").to_string();
    let parties = list(&filters, "party");
    if !party_type.is_empty() && ctx.registry.has(&party_type) {
        for party in &parties {
            if frappe_core::store::get(ctx.store, &party_type, party)?.is_none() {
                return throw(format!("Invalid {party_type}: {party}"));
            }
        }
    }
    // set_account_currency
    let company = get(&filters, "company").to_string();
    let currency = company_currency(ctx, &company)?;
    if !accounts.is_empty() || parties.len() == 1 {
        let account_currency = |ctx: &mut Ctx<'_>, a: &str| -> Result<String> {
            Ok(frappe_core::store::get(ctx.store, "Account", a)?
                .map(|r| get(&r, "account_currency").to_string())
                .unwrap_or_default())
        };
        let mut chosen = None;
        if !accounts.is_empty() {
            let first = account_currency(ctx, &accounts[0])?;
            let mut same = true;
            for account in &accounts {
                same &= account_currency(ctx, account)? == first;
            }
            if same {
                chosen = Some(first);
            }
        } else if !party_type.is_empty() {
            let gle = ctx
                .store
                .find(
                    "GL Entry",
                    &[
                        ("party_type", Value::from(party_type.as_str())),
                        ("party", Value::from(parties[0].as_str())),
                        ("company", Value::from(company.as_str())),
                    ],
                )?
                .first()
                .map(|r| get(r, "account_currency").to_string())
                .filter(|c| !c.is_empty());
            chosen = match gle {
                Some(c) => Some(c),
                None if matches!(party_type.as_str(), "Employee" | "Shareholder" | "Member") => None,
                None if ctx.registry.has(&party_type) => {
                    frappe_core::store::get(ctx.store, &party_type, &parties[0])?
                        .map(|r| get(&r, "default_currency").to_string())
                }
                None => None,
            };
        }
        let account_currency = chosen
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| currency.clone());
        filters.insert("company_currency".into(), Value::from(currency.as_str()));
        filters.insert("account_currency".into(), Value::from(account_currency.as_str()));
        if account_currency != currency
            && get(&filters, "presentation_currency").is_empty()
            && !on(&filters, "show_amount_in_company_currency")
        {
            filters.insert("presentation_currency".into(), Value::from(account_currency));
        }
    }
    if get(&filters, "presentation_currency").is_empty() {
        filters.insert("presentation_currency".into(), Value::from(currency.as_str()));
    }
    if get(&filters, "presentation_currency") != currency {
        if on(&filters, "show_amount_in_company_currency") {
            return throw(format!(
                "Presentation Currency cannot be <strong>{}</strong>, when <strong>Show Credit / Debit in Company Currency</strong> is enabled.",
                get(&filters, "presentation_currency")
            ));
        }
        return throw(
            "General Ledger in a presentation currency other than the company currency is not supported yet",
        );
    }
    Ok(filters)
}

fn single_value(ctx: &mut Ctx<'_>, doctype: &str, field: &str) -> Result<Value> {
    if !ctx.registry.has(doctype) {
        return Ok(Value::Null);
    }
    single::get_value(ctx, doctype, field)
}

/// `get_gl_entries` + `get_conditions`.
fn gl_entries(ctx: &mut Ctx<'_>, filters: &Row, dimensions: &[String]) -> Result<Vec<Row>> {
    let company = get(filters, "company").to_string();
    let ignore_is_opening = frappe_core::num::cint(
        &single_value(ctx, "Accounts Settings", "ignore_is_opening_check_for_reporting")?,
        0,
    ) != 0;
    let accounts = with_children(ctx, "Account", &list(filters, "account"))?;
    let cost_centers = with_children(ctx, "Cost Center", &list(filters, "cost_center"))?;
    let projects = list(filters, "project");
    let mut dimension_filters: Vec<(String, Vec<String>)> = Vec::new();
    for field in dimension_fields(ctx)? {
        let values = list(filters, &field);
        if !values.is_empty() {
            dimension_filters.push((field, values));
        }
    }
    let mut ignored: Vec<String> = Vec::new();
    let ignore = |types: &[&str], system: bool, ctx: &mut Ctx<'_>| -> Result<Vec<String>> {
        if !ctx.registry.has("Journal Entry") {
            return Ok(Vec::new());
        }
        Ok(ctx
            .store
            .find(
                "Journal Entry",
                &[
                    ("company", Value::from(company.as_str())),
                    ("docstatus", Value::from(1)),
                ],
            )?
            .iter()
            .filter(|r| types.contains(&get(r, "voucher_type")))
            .filter(|r| !system || on(r, "is_system_generated"))
            .map(|r| get(r, "name").to_string())
            .collect())
    };
    if on(filters, "ignore_err") {
        ignored.extend(ignore(
            &["Exchange Rate Revaluation", "Exchange Gain Or Loss"],
            false,
            ctx,
        )?);
    }
    if on(filters, "ignore_cr_dr_notes") {
        ignored.extend(ignore(&["Credit Note", "Debit Note"], true, ctx)?);
    }
    let categorize_by = get(filters, "categorize_by");
    let (party_type, parties) = (get(filters, "party_type"), list(filters, "party"));
    let from_date_filter = on(filters, "disable_opening_balance_calculation")
        || !(!accounts.is_empty()
            || !parties.is_empty()
            || matches!(categorize_by, "Categorize by Account" | "Categorize by Party"));
    let company_fb = if on(filters, "include_default_book_entries") {
        let fb = frappe_core::store::get(ctx.store, "Company", &company)?
            .map(|r| get(&r, "default_finance_book").to_string())
            .unwrap_or_default();
        let chosen = get(filters, "finance_book");
        if !chosen.is_empty() && !fb.is_empty() && chosen != fb {
            return throw("To use a different finance book, please uncheck 'Include Default FB Entries'");
        }
        fb
    } else {
        String::new()
    };
    let finance_book = match get(filters, "finance_book") {
        "" => company_fb,
        fb => fb.to_string(),
    };
    let (from, to) = (date(filters, "from_date"), date(filters, "to_date"));
    let show_cancelled = on(filters, "show_cancelled_entries");
    let rows = ctx
        .store
        .find("GL Entry", &[("company", Value::from(company.as_str()))])?;
    let in_list = |values: &[String], v: &str| values.iter().any(|x| x == v);
    let mut out: Vec<Row> = rows
        .into_iter()
        .filter(|r| {
            let posting = date(r, "posting_date");
            let opening = get(r, "is_opening") == "Yes" && !ignore_is_opening;
            (accounts.is_empty() || in_list(&accounts, get(r, "account")))
                && (cost_centers.is_empty() || in_list(&cost_centers, get(r, "cost_center")))
                && (get(filters, "voucher_no").is_empty()
                    || get(r, "voucher_no") == get(filters, "voucher_no"))
                && (get(filters, "against_voucher_no").is_empty()
                    || get(r, "against_voucher") == get(filters, "against_voucher_no"))
                && !in_list(&ignored, get(r, "voucher_no"))
                && (categorize_by != "Categorize by Party"
                    || !party_type.is_empty()
                    || matches!(get(r, "party_type"), "Customer" | "Supplier"))
                && (party_type.is_empty() || get(r, "party_type") == party_type)
                && (parties.is_empty() || in_list(&parties, get(r, "party")))
                && (!from_date_filter || posting >= from || opening)
                && (posting <= to || opening)
                && (projects.is_empty() || in_list(&projects, get(r, "project")))
                && (get(r, "finance_book").is_empty() || get(r, "finance_book") == finance_book)
                && (show_cancelled || !on(r, "is_cancelled"))
                && dimension_filters
                    .iter()
                    .all(|(f, values)| in_list(values, get(r, f)))
        })
        .collect();
    let key = |r: &Row, f: &str| get(r, f).to_string();
    let order: &[&str] = match categorize_by {
        "Categorize by Voucher" => &["posting_date", "voucher_type", "voucher_no"],
        "Categorize by Account" => &["account", "posting_date", "creation"],
        _ if on(filters, "include_dimensions") => &["posting_date", "creation"],
        _ => &["posting_date", "account", "creation"],
    };
    out.sort_by(|a, b| {
        order
            .iter()
            .map(|f| key(a, f).cmp(&key(b, f)))
            .find(|o| o.is_ne())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    // Kolom yang dipilih Python.
    let mut selected = vec![
        "posting_date",
        "account",
        "party_type",
        "party",
        "voucher_type",
        "voucher_subtype",
        "voucher_no",
        "cost_center",
        "project",
        "against_voucher_type",
        "against_voucher",
        "account_currency",
        "against",
        "is_opening",
        "creation",
        "debit",
        "credit",
        "debit_in_account_currency",
        "credit_in_account_currency",
    ];
    if on(filters, "add_values_in_transaction_currency") {
        selected.extend([
            "debit_in_transaction_currency",
            "credit_in_transaction_currency",
            "transaction_currency",
        ]);
    }
    let remarks_length = frappe_core::num::cint(
        &single_value(ctx, "Accounts Settings", "general_ledger_remarks_length")?,
        0,
    );
    let mut party_names: HashMap<&str, HashMap<String, String>> = HashMap::new();
    for (doctype, field) in [
        ("Customer", "customer_name"),
        ("Supplier", "supplier_name"),
        ("Employee", "employee_name"),
    ] {
        party_names.insert(doctype, name_map(ctx, doctype, field)?);
    }
    let bills: HashMap<String, String> = name_map(ctx, "Purchase Invoice", "bill_no")?;
    let bills: HashMap<String, String> = bills.into_iter().filter(|(_, b)| !b.is_empty()).collect();
    Ok(out
        .into_iter()
        .map(|r| {
            let mut row = Map::new();
            row.insert("gl_entry".into(), r.get("name").cloned().unwrap_or(Value::Null));
            for field in selected
                .iter()
                .copied()
                .chain(dimensions.iter().map(String::as_str))
            {
                let value = r.get(field).cloned().unwrap_or(Value::Null);
                let value = if AMOUNTS.contains(&field) || field.ends_with("_in_transaction_currency") {
                    number(num(&r, field))
                } else {
                    value
                };
                row.insert(field.into(), value);
            }
            if on(filters, "show_remarks") {
                let remarks = get(&r, "remarks");
                let remarks = if remarks_length > 0 {
                    remarks.chars().take(remarks_length as usize).collect()
                } else {
                    remarks.to_string()
                };
                row.insert("remarks".into(), Value::from(remarks));
            }
            let (pt, p) = (get(&r, "party_type"), get(&r, "party"));
            if !pt.is_empty() && !p.is_empty() {
                let name = party_names.get(pt).and_then(|m| m.get(p)).cloned();
                row.insert("party_name".into(), name.map_or(Value::Null, Value::from));
            }
            let bill = bills.get(get(&r, "against_voucher")).cloned().unwrap_or_default();
            row.insert("bill_no".into(), Value::from(bill));
            row
        })
        .collect())
}

fn columns(ctx: &mut Ctx<'_>, filters: &Row, dimensions: &[String]) -> Result<Vec<Column>> {
    let currency = get(filters, "presentation_currency");
    let width = |mut c: Column, w: u32| {
        c.width = Some(w);
        c
    };
    let mut columns = vec![
        Column::new("gl_entry", "GL Entry", "Link").options("GL Entry"),
        width(Column::new("posting_date", "Posting Date", "Date"), 120),
        width(Column::new("account", "Account", "Link").options("Account"), 180),
        width(
            Column::new("debit", &format!("Debit ({currency})"), "Currency").options("presentation_currency"),
            130,
        ),
        width(
            Column::new("credit", &format!("Credit ({currency})"), "Currency")
                .options("presentation_currency"),
            130,
        ),
        width(
            Column::new("balance", &format!("Balance ({currency})"), "Currency")
                .options("presentation_currency"),
            130,
        ),
    ];
    if on(filters, "add_values_in_transaction_currency") {
        columns.extend([
            width(
                Column::new("debit_in_transaction_currency", "Debit (Transaction)", "Currency")
                    .options("transaction_currency"),
                130,
            ),
            width(
                Column::new(
                    "credit_in_transaction_currency",
                    "Credit (Transaction)",
                    "Currency",
                )
                .options("transaction_currency"),
                130,
            ),
            width(
                Column::new("transaction_currency", "Transaction Currency", "Link").options("Currency"),
                70,
            ),
        ]);
    }
    columns.extend([
        width(
            Column::new("voucher_type", "Voucher Type", "Link").options("DocType"),
            120,
        ),
        width(Column::new("voucher_subtype", "Voucher Subtype", "Data"), 180),
        width(
            Column::new("voucher_no", "Voucher No", "Dynamic Link").options("voucher_type"),
            180,
        ),
        width(Column::new("against", "Against Account", ""), 120),
        width(Column::new("party_type", "Party Type", ""), 100),
        width(Column::new("party", "Party", ""), 100),
    ]);
    let supplier = single_value(ctx, "Buying Settings", "supp_master_name")?;
    let customer = single_value(ctx, "Selling Settings", "cust_master_name")?;
    if supplier.as_str() != Some("Supplier Name") || customer.as_str() != Some("Customer Name") {
        columns.push(width(Column::new("party_name", "Party Name", "Data"), 150));
    }
    if on(filters, "include_dimensions") {
        columns.push(width(
            Column::new("project", "Project", "Link").options("Project"),
            100,
        ));
        for field in dimensions {
            let row = ctx.store.find(
                "Accounting Dimension",
                &[("fieldname", Value::from(field.as_str()))],
            )?;
            let (label, doctype) = row
                .first()
                .map(|r| (get(r, "label").to_string(), get(r, "document_type").to_string()))
                .unwrap_or_default();
            columns.push(width(Column::new(field, &label, "Link").options(&doctype), 100));
        }
        columns.push(width(
            Column::new("cost_center", "Cost Center", "Link").options("Cost Center"),
            100,
        ));
    }
    columns.extend([
        width(
            Column::new("against_voucher_type", "Against Voucher Type", "Link").options("DocType"),
            100,
        ),
        width(
            Column::new("against_voucher", "Against Voucher", "Dynamic Link").options("against_voucher_type"),
            100,
        ),
        width(Column::new("bill_no", "Supplier Invoice No", "Data"), 100),
    ]);
    if on(filters, "show_remarks") {
        columns.push(width(Column::new("remarks", "Remarks", ""), 400));
    }
    Ok(columns)
}

/// `execute(filters)`.
pub fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    if filters.is_empty() {
        return Ok(ReportResult::default());
    }
    let filters = prepare(ctx, filters.clone())?;
    let dimensions = if on(&filters, "include_dimensions") {
        dimension_fields(ctx)?
    } else {
        Vec::new()
    };
    let columns = columns(ctx, &filters, &dimensions)?;
    let entries = gl_entries(ctx, &filters, &dimensions)?;
    let company = get(&filters, "company").to_string();
    let mut info = Context {
        dimensions,
        ..Context::default()
    };
    if let Some(from) = date(&filters, "from_date") {
        if let Ok((_, start, _)) = get_fiscal_year(ctx, from, Some(&company)) {
            info.year_start = Some(start);
            info.pl_accounts = ctx
                .store
                .find(
                    "Account",
                    &[
                        ("company", Value::from(company.as_str())),
                        ("report_type", Value::from("Profit and Loss")),
                    ],
                )?
                .iter()
                .map(|r| get(r, "name").to_string())
                .collect();
        }
    }
    if on(&filters, "show_net_values_in_party_account") {
        info.account_types = ctx
            .store
            .find("Account", &[("company", Value::from(company.as_str()))])?
            .iter()
            .map(|r| (get(r, "name").to_string(), get(r, "account_type").to_string()))
            .collect();
    }
    info.immutable_ledger = frappe_core::num::cint(
        &single_value(ctx, "Accounts Settings", "enable_immutable_ledger")?,
        0,
    ) != 0;
    let result = build(&filters, entries, &info);
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}
