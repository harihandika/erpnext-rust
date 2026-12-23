//! Consolidated Accounts Receivable/Payable dan Summary-nya (ACC-07-016 sampai 019): laporan per company
//! dijalankan lalu dikumpulkan per pihak atau per company.

use frappe_core::meta::serde_json::Value;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use super::ledger::column;
use super::{get, list, num, number, on, receivable, summary, throw, with_children};

type Engine = fn(&mut Ctx<'_>, &Row) -> Result<ReportResult>;

/// `get_consolidated_companies`: company terpilih beserta anaknya, urut pohon.
fn companies(ctx: &mut Ctx<'_>, filters: &Row) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for selected in list(filters, "companies") {
        let mut tree = with_children(ctx, "Company", std::slice::from_ref(&selected))?;
        let mut bounds = Vec::new();
        for name in tree.drain(..) {
            let lft = frappe_core::store::get(ctx.store, "Company", &name)?.map_or(0.0, |r| num(&r, "lft"));
            bounds.push((lft as i64, name));
        }
        bounds.sort();
        for (_, name) in bounds {
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    Ok(out)
}

fn check_party_type(ctx: &mut Ctx<'_>, filters: &Row, account_type: &str) -> Result<()> {
    let party_type = get(filters, "party_type");
    if party_type.is_empty() {
        return Ok(());
    }
    let row = frappe_core::store::get(ctx.store, "Party Type", party_type)?;
    if row.is_none_or(|r| get(&r, "account_type") != account_type) {
        return throw(format!(
            "{party_type} is not a Party Type with the account type {account_type}"
        ));
    }
    Ok(())
}

/// Hasil `engine` tiap company, barisnya ditandai company dan induknya.
fn per_company(ctx: &mut Ctx<'_>, filters: &Row, engine: Engine) -> Result<(Vec<Column>, Vec<Row>)> {
    let mut columns = Vec::new();
    let mut rows = Vec::new();
    for company in companies(ctx, filters)? {
        let parent = frappe_core::store::get(ctx.store, "Company", &company)?
            .map(|r| get(&r, "parent_company").to_string())
            .unwrap_or_default();
        let mut scoped = filters.clone();
        scoped.remove("companies");
        scoped.insert("company".into(), Value::from(company.as_str()));
        scoped.insert("group_by_party".into(), Value::from(0));
        let found = engine(ctx, &scoped)?;
        columns = found.columns;
        for mut row in found.result {
            row.insert("company".into(), Value::from(company.as_str()));
            row.insert("parent_company".into(), Value::from(parent.as_str()));
            rows.push(row);
        }
    }
    let at = ["party_name", "party"]
        .iter()
        .find_map(|f| columns.iter().position(|c| c.fieldname == *f))
        .map_or(0, |i| i + 1);
    let at = at.min(columns.len());
    columns.insert(at, column("company", "Company", "Link", "Company", 180));
    columns.insert(
        at + 1,
        column("parent_company", "Parent Company", "Data", "", 160),
    );
    Ok((columns, rows))
}

/// Kelompok baris menurut satu field, urut kemunculan pertama.
fn grouped(rows: Vec<Row>, field: &str) -> Vec<Vec<Row>> {
    let mut keys: Vec<String> = Vec::new();
    let mut out: Vec<Vec<Row>> = Vec::new();
    for row in rows {
        let key = get(&row, field).to_string();
        match keys.iter().position(|k| *k == key) {
            Some(i) => out[i].push(row),
            None => {
                keys.push(key);
                out.push(vec![row]);
            }
        }
    }
    out
}

fn currencies(rows: &[Row]) -> usize {
    let mut seen: Vec<&str> = rows
        .iter()
        .map(|r| get(r, "currency"))
        .filter(|c| !c.is_empty())
        .collect();
    seen.sort_unstable();
    seen.dedup();
    seen.len()
}

fn detail(ctx: &mut Ctx<'_>, filters: &Row, account_type: &str, engine: Engine) -> Result<ReportResult> {
    check_party_type(ctx, filters, account_type)?;
    let (columns, rows) = per_company(ctx, filters, engine)?;
    let (field, subtotal) = if on(filters, "group_by_party") {
        ("party", true)
    } else if on(filters, "group_by_company") {
        ("company", true)
    } else {
        ("party", false)
    };
    let amounts: Vec<String> = columns
        .iter()
        .filter(|c| c.fieldtype == "Currency")
        .map(|c| c.fieldname.clone())
        .collect();
    let mixed = currencies(&rows) > 1;
    let mut result = Vec::new();
    for group in grouped(rows, field) {
        let total = (subtotal && currencies(&group) <= 1).then(|| {
            let first = &group[0];
            let mut total = Row::new();
            total.insert("currency".into(), Value::from(get(first, "currency")));
            total.insert("bold".into(), Value::from(1));
            total.insert(field.into(), Value::from(get(first, field)));
            for key in &amounts {
                total.insert(key.clone(), number(group.iter().map(|r| num(r, key)).sum()));
            }
            total
        });
        result.extend(group);
        if subtotal {
            result.extend(total);
            result.push(Row::new());
        }
    }
    Ok(ReportResult {
        columns,
        result,
        skip_total_row: subtotal || mixed,
        ..ReportResult::default()
    })
}

fn summarised(ctx: &mut Ctx<'_>, filters: &Row, account_type: &str, engine: Engine) -> Result<ReportResult> {
    check_party_type(ctx, filters, account_type)?;
    let (columns, rows) = per_company(ctx, filters, engine)?;
    let mut result = Vec::new();
    for group in grouped(rows, "party") {
        let total = (currencies(&group) <= 1).then(|| {
            let mut total = Row::new();
            for row in &group {
                for (key, value) in row {
                    if value.is_number() {
                        let sum = num(&total, key) + num(row, key);
                        total.insert(key.clone(), number(sum));
                    }
                }
            }
            total.insert("party_type".into(), Value::from("Total"));
            total.insert("party".into(), Value::from(""));
            total.insert("company".into(), Value::from(""));
            total.insert("currency".into(), Value::from(get(&group[0], "currency")));
            total.insert("bold".into(), Value::from(1));
            total
        });
        result.extend(group);
        result.extend(total);
    }
    Ok(ReportResult {
        columns,
        result,
        skip_total_row: true,
        ..ReportResult::default()
    })
}

pub fn consolidated_receivable(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    detail(ctx, filters, "Receivable", receivable::accounts_receivable)
}

pub fn consolidated_payable(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    detail(ctx, filters, "Payable", receivable::accounts_payable)
}

pub fn consolidated_receivable_summary(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    summarised(ctx, filters, "Receivable", summary::receivable_summary)
}

pub fn consolidated_payable_summary(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    summarised(ctx, filters, "Payable", summary::payable_summary)
}
