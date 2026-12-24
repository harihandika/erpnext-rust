//! Consolidated Trial Balance: Trial Balance per company digabung menurut nama akun, dengan cadangan selisih
//! kurs penjabaran.
//!
//! Belum: company bermata uang berbeda dan `presentation_currency` lain (keduanya butuh nilai mata uang
//! pelaporan pada GL Entry); ditolak.

use frappe_core::meta::serde_json::Value;
use frappe_core::report::ReportResult;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Result};

use super::financial_statements::{filter_accounts, filter_out_zero_value_rows, zero_cutoff};
use super::trial_balance::{
    account_rows, columns, hide_group_accounts, ledger_balances, prepare_opening_closing, total_row,
    validate_filters,
};
use super::{company_currency, get, list, num, number, on, text, throw, with_children};

const VALUE_FIELDS: [&str; 6] = [
    "opening_debit",
    "opening_credit",
    "debit",
    "credit",
    "closing_debit",
    "closing_credit",
];

fn parent_company(ctx: &mut Ctx<'_>, company: &str) -> Result<String> {
    Ok(frappe_core::store::get(ctx.store, "Company", company)?
        .map(|r| get(&r, "parent_company").to_string())
        .unwrap_or_default())
}

/// `validate_companies`: grup diperluas, semua harus satu akar, urut pohon.
fn companies(ctx: &mut Ctx<'_>, filters: &Row) -> Result<Vec<String>> {
    let selected = list(filters, "company");
    let mut out = with_children(ctx, "Company", &selected)?;
    if out.is_empty() {
        return Ok(out);
    }
    let mut roots = Vec::new();
    let mut order = Vec::new();
    for name in &out {
        crate::common::require(ctx, "Company", Perm::Read, name)?;
        let mut root = name.clone();
        for _ in 0..20 {
            let parent = parent_company(ctx, &root)?;
            if parent.is_empty() {
                break;
            }
            root = parent;
        }
        roots.push(root);
        let lft = frappe_core::store::get(ctx.store, "Company", name)?
            .map_or(0, |r| r.get("lft").map_or(0, |v| frappe_core::num::cint(v, 0)));
        order.push((lft, name.clone()));
    }
    if roots.iter().any(|r| *r != roots[0]) {
        return throw("Consolidated Trial Balance can be generated for Companies having same root Company.");
    }
    order.sort();
    out = order.into_iter().map(|(_, name)| name).collect();
    Ok(out)
}

/// `consolidate_gle_data`: akun bernama sama dijumlahkan; akun baru diletakkan di bawah induk bernama sama.
fn merge(data: &mut Vec<Row>, rows: &[Row]) {
    if data.is_empty() {
        data.extend_from_slice(rows);
        return;
    }
    for entry in rows {
        let mut found = false;
        for line in data.iter_mut() {
            if get(line, "account_name") != get(entry, "account_name") {
                continue;
            }
            found = true;
            for key in VALUE_FIELDS {
                let value = num(line, key) + num(entry, key);
                line.insert(key.into(), number(value));
            }
            line.insert("has_value".into(), Value::from(true));
        }
        if found {
            continue;
        }
        let parent = rows
            .iter()
            .find(|r| get(r, "account") == get(entry, "parent_account"));
        let position = parent.and_then(|p| {
            data.iter()
                .position(|d| get(d, "account_name") == get(p, "account_name"))
        });
        let mut entry = entry.clone();
        match position {
            Some(i) => {
                let account = data[i].get("account").cloned().unwrap_or(Value::Null);
                let indent = data[i].get("indent").map_or(0, |v| frappe_core::num::cint(v, 0));
                entry.insert("parent_account".into(), account);
                entry.insert("indent".into(), Value::from(indent + 1));
                data.insert(i + 1, entry);
            }
            None => {
                entry.insert("parent_account".into(), Value::Null);
                entry.insert("indent".into(), Value::from(0));
                data.push(entry);
            }
        }
    }
}

/// `calculate_foreign_currency_translation_reserve`.
fn add_translation_reserve(total: &mut Row, data: &mut Vec<Row>, show_groups: bool, net: bool) {
    let position = data
        .iter()
        .position(|d| get(d, "root_type") == "Equity")
        .or_else(|| data.iter().position(|d| get(d, "root_type") == "Liability"));
    let Some(i) = position else {
        return;
    };
    let opening = num(total, "opening_debit") - num(total, "opening_credit");
    let period = num(total, "debit") - num(total, "credit");
    let label = "Foreign Currency Translation Reserve";
    let mut row = Row::new();
    row.insert("account".into(), Value::from(label));
    row.insert("account_name".into(), Value::from(label));
    row.insert("warn_if_negative".into(), Value::from(true));
    for (kind, difference) in [("opening", opening), ("period", period)] {
        let (debit, credit) = if kind == "opening" {
            ("opening_debit", "opening_credit")
        } else {
            ("debit", "credit")
        };
        row.insert(debit.into(), number((-difference).max(0.0)));
        row.insert(credit.into(), number(difference.max(0.0)));
    }
    for side in ["debit", "credit"] {
        let closing = num(&row, &format!("opening_{side}")) + num(&row, side);
        row.insert(format!("closing_{side}"), number(closing));
    }
    let indent = if show_groups {
        data[i].get("indent").map_or(0, |v| frappe_core::num::cint(v, 0)) + 1
    } else {
        0
    };
    for key in ["root_type", "currency"] {
        row.insert(key.into(), data[i].get(key).cloned().unwrap_or(Value::Null));
    }
    row.insert("account_type".into(), Value::from("Equity"));
    row.insert(
        "parent_account".into(),
        data[i].get("account").cloned().unwrap_or(Value::Null),
    );
    row.insert("indent".into(), Value::from(indent));
    row.insert("has_value".into(), Value::from(true));
    if net {
        prepare_opening_closing(&mut row);
    }
    for key in VALUE_FIELDS {
        let value = num(total, key) + num(&row, key);
        total.insert(key.into(), number(value));
    }
    data.insert(i + 1, row);
}

/// `execute(filters)`.
pub fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let companies = companies(ctx, filters)?;
    let (filters, message) = validate_filters(ctx, filters)?;
    let empty = |message| {
        Ok(ReportResult {
            columns: columns(),
            message,
            ..ReportResult::default()
        })
    };
    let Some(first) = companies.first() else {
        return empty(message);
    };
    let currency = company_currency(ctx, first)?;
    for company in &companies {
        if company_currency(ctx, company)? != currency {
            return throw("Consolidating companies with different currencies is not supported yet");
        }
    }
    let presentation = text(filters.get("presentation_currency"));
    if !presentation.is_empty() && presentation != currency {
        return throw("A presentation currency other than the company currency is not supported yet");
    }
    let cutoff = zero_cutoff(ctx, &currency)?;
    let net = on(&filters, "show_net_values");
    let mut data: Vec<Row> = Vec::new();
    for company in &companies {
        let mut own = filters.clone();
        own.insert("company".into(), Value::from(company.as_str()));
        let (accounts, opening, period) = ledger_balances(ctx, &own, company)?;
        if accounts.is_empty() {
            continue;
        }
        let tree = filter_accounts(accounts);
        let mut rows = account_rows(&own, &tree, (&opening, &period), &currency, cutoff, false);
        for row in &mut rows {
            let account = tree.accounts.iter().find(|a| a.get("name") == row.get("account"));
            for key in ["root_type", "account_type"] {
                let value = account.and_then(|a| a.get(key)).cloned();
                row.insert(key.into(), value.unwrap_or(Value::Null));
            }
        }
        let rows = filter_out_zero_value_rows(rows, &tree, on(&own, "show_zero_values"));
        merge(&mut data, &rows);
    }
    if data.is_empty() {
        return empty(message);
    }
    if net {
        data.iter_mut().for_each(prepare_opening_closing);
    }
    let show_groups = on(&filters, "show_group_accounts");
    if !show_groups {
        data = hide_group_accounts(data);
    }
    let mut total = total_row(&data, show_groups, &currency);
    add_translation_reserve(&mut total, &mut data, show_groups, net);
    data.push(total);
    Ok(ReportResult {
        columns: columns(),
        result: data,
        message,
        ..ReportResult::default()
    })
}
