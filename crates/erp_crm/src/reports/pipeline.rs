//! Opportunity Summary by Sales Stage (CRM-07-007) dan Sales Pipeline Analytics (CRM-07-009).

use std::collections::{BTreeMap, HashMap};

use frappe_core::meta::chrono::{Datelike, Months, NaiveDate};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::query::Filter;
use frappe_core::report::ReportResult;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

use super::*;

const NO_SALES_STAGE: &str = "__no_sales_stage";
const NOT_ASSIGNED: &str = "Not Assigned";

/// Daftar penerima tugas dari kolom `_assign`.
fn assignees(assign: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(assign)
        .ok()
        .filter(|list| !list.is_empty())
        .unwrap_or_else(|| vec![NOT_ASSIGNED.to_string()])
}

/// Kurs Currency Exchange terakhir pada atau sebelum `date`; 0 bila tidak ada.
fn stored_rate(ctx: &mut Ctx<'_>, from: &str, to: &str, date: &str) -> Result<f64> {
    let mut query = vec![Filter::eq("from_currency", from), Filter::eq("to_currency", to)];
    if !date.is_empty() {
        query.push(Filter::new("date", "<=", date));
    }
    Ok(all(ctx, "Currency Exchange", query, Some("date desc"))?
        .first()
        .map_or(0.0, |r| number(r, "exchange_rate")))
}

/// `opportunity_amount` dalam mata uang perusahaan.
fn base_amount(ctx: &mut Ctx<'_>, row: &Row, company_currency: &str) -> Result<f64> {
    let amount = number(row, "opportunity_amount");
    let rate = number(row, "conversion_rate");
    if rate != 0.0 {
        return Ok(amount * rate);
    }
    let currency = text(row, "currency");
    if currency.is_empty() || currency == company_currency {
        return Ok(amount);
    }
    Ok(amount * stored_rate(ctx, currency, company_currency, text(row, "transaction_date"))?)
}

fn company_currency(ctx: &mut Ctx<'_>, company: &str) -> Result<String> {
    Ok(store::get(ctx.store, "Company", company)?
        .map(|r| text(&r, "default_currency").to_string())
        .unwrap_or_default())
}

fn value_of(amount: bool, value: f64) -> Value {
    if amount {
        Value::from(value)
    } else {
        Value::from(value as i64)
    }
}

/// Opportunity Summary by Sales Stage.
pub fn summary_by_sales_stage(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let company = text(filters, "company").to_string();
    let amount = text(filters, "data_based_on") == "Amount";
    if amount && company.is_empty() {
        return Err(Error::validation(
            "Company is mandatory when Data Based On is Amount",
        ));
    }
    let (key, first) = match text(filters, "based_on") {
        "Opportunity Owner" => (
            "_assign",
            column(
                "opportunity_owner",
                "Opportunity Owner",
                "Link",
                Some("User"),
                200,
            ),
        ),
        "Source" => (
            "utm_source",
            column("utm_source", "Source", "Link", Some("UTM Source"), 200),
        ),
        "Opportunity Type" => (
            "opportunity_type",
            column("opportunity_type", "Opportunity Type", "Data", None, 200),
        ),
        other => return Err(Error::validation(format!("Invalid Based On: {other}"))),
    };
    if !amount && text(filters, "data_based_on") != "Number" {
        return Err(Error::validation("Invalid Data Based On"));
    }
    let mut query = Vec::new();
    for (filter, field) in [
        ("company", "company"),
        ("opportunity_type", "opportunity_type"),
        ("opportunity_source", "utm_source"),
    ] {
        if !text(filters, filter).is_empty() {
            query.push(Filter::eq(field, text(filters, filter)));
        }
    }
    match filters.get("status") {
        Some(Value::Array(list)) if !list.is_empty() => {
            query.push(Filter::new("status", "in", Value::from(list.clone())));
        }
        Some(Value::String(s)) if !s.is_empty() => query.push(Filter::new("status", "in", s.as_str())),
        _ => {}
    }
    let (from, to) = (text(filters, "from_date"), text(filters, "to_date"));
    if !from.is_empty() && !to.is_empty() {
        query.push(Filter::new(
            "transaction_date",
            "between",
            Value::from(vec![from, to]),
        ));
    }
    let currency = company_currency(ctx, &company)?;
    // (tahap, pengelompok) -> jumlah; terurut seperti `groupby` Python.
    let mut grouped: BTreeMap<(String, String), f64> = BTreeMap::new();
    for row in visible(ctx, "Opportunity", query, None)? {
        let stage = match text(&row, "sales_stage") {
            "" => NO_SALES_STAGE,
            s => s,
        };
        let value = if amount {
            base_amount(ctx, &row, &currency)?
        } else {
            1.0
        };
        *grouped
            .entry((stage.to_string(), text(&row, key).to_string()))
            .or_insert(0.0) += value;
    }

    // (pengelompok -> tahap -> jumlah), urutan kemunculan.
    let mut order: Vec<String> = Vec::new();
    let mut table: HashMap<String, HashMap<String, f64>> = HashMap::new();
    for ((stage, based_on), value) in &grouped {
        let owners = if key == "_assign" {
            assignees(based_on)
        } else {
            vec![based_on.clone()]
        };
        for owner in owners {
            if !table.contains_key(&owner) {
                order.push(owner.clone());
            }
            *table
                .entry(owner)
                .or_default()
                .entry(stage.clone())
                .or_insert(0.0) += value;
        }
    }
    let row_key = first.fieldname.clone();
    let mut stages: Vec<String> = visible(ctx, "Sales Stage", Vec::new(), None)?
        .iter()
        .map(|r| text(r, "name").to_string())
        .collect();
    if grouped.keys().any(|(stage, _)| stage == NO_SALES_STAGE) {
        stages.push(NO_SALES_STAGE.to_string());
    }
    let label = |stage: &str| {
        if stage == NO_SALES_STAGE {
            "Not Set".to_string()
        } else {
            stage.to_string()
        }
    };
    let mut columns = vec![first];
    for stage in &stages {
        let kind = if amount { "Currency" } else { "Int" };
        columns.push(column(stage, &label(stage), kind, None, 150));
    }
    let mut result = Vec::new();
    for owner in &order {
        let mut row = Row::new();
        let value = if owner.is_empty() {
            Value::Null
        } else {
            Value::from(owner.as_str())
        };
        row.insert(row_key.clone(), value);
        for (stage, _) in grouped.keys() {
            let cell = table
                .get(owner)
                .and_then(|m| m.get(stage))
                .map_or(Value::Null, |v| value_of(amount, *v));
            row.insert(stage.clone(), cell);
        }
        result.push(row);
    }
    let values: Vec<Value> = stages
        .iter()
        .map(|stage| {
            let sum: f64 = grouped
                .iter()
                .filter(|((s, _), _)| s == stage)
                .map(|(_, v)| v)
                .sum();
            value_of(amount, sum)
        })
        .collect();
    let dataset = if amount { "amount" } else { "count" };
    let labels: Vec<String> = stages.iter().map(|s| label(s)).collect();
    Ok(ReportResult {
        columns,
        result,
        chart: Some(
            json!({"data": {"labels": labels, "datasets": [{"name": dataset, "values": values}]},
            "type": "line"}),
        ),
        ..ReportResult::default()
    })
}

/// Awal periode (bulan atau kuartal) yang memuat `day`.
fn period_start(day: NaiveDate, months: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(day.year(), day.month0() / months * months + 1, 1).unwrap_or(day)
}

/// (`fieldname`, `label`) periode yang berawal di `start`.
fn period(start: NaiveDate, monthly: bool) -> (String, String) {
    if monthly {
        let month = start.format("%B").to_string();
        let field = format!("{}_{}", month.to_lowercase(), start.year());
        (field, format!("{month} {}", start.year()))
    } else {
        let quarter = start.month0() / 3 + 1;
        (
            format!("q{quarter}_{}", start.year()),
            format!("Q{quarter} {}", start.year()),
        )
    }
}

/// Sales Pipeline Analytics: jumlah atau nilai peluang per periode `expected_closing`.
pub fn sales_pipeline_analytics(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let Some(from) = date(text(filters, "from_date")) else {
        return Err(Error::validation("From Date is mandatory"));
    };
    let Some(to) = date(text(filters, "to_date")) else {
        return Err(Error::validation("To Date is mandatory"));
    };
    let company = text(filters, "company").to_string();
    let amount = text(filters, "based_on") == "Amount";
    if amount && company.is_empty() {
        return Err(Error::validation("Company is mandatory when Based On is Amount"));
    }
    let monthly = text(filters, "range") == "Monthly";
    let months = if monthly { 1 } else { 3 };
    let by_owner = text(filters, "pipeline_by") == "Owner";
    let pipeline = if by_owner {
        "opportunity_owner"
    } else {
        "sales_stage"
    };

    let mut periods = Vec::new();
    let mut current = period_start(from, months);
    while current <= to {
        periods.push(period(current, monthly));
        match current.checked_add_months(Months::new(months)) {
            Some(next) => current = next,
            None => break,
        }
    }

    let mut query = Vec::new();
    for (filter, field) in [
        ("opportunity_source", "utm_source"),
        ("opportunity_type", "opportunity_type"),
        ("company", "company"),
    ] {
        if !text(filters, filter).is_empty() {
            query.push(Filter::eq(field, text(filters, filter)));
        }
    }
    let status = text(filters, "status");
    if status.is_empty() {
        query.push(Filter::new(
            "status",
            "not in",
            Value::from(vec!["Lost", "Closed"]),
        ));
    } else {
        query.push(Filter::eq("status", status));
    }
    let assigned = text(filters, "assigned_to").to_string();
    if !assigned.is_empty() {
        let pattern = assigned.replace('%', "\\%").replace('_', "\\_");
        query.push(Filter::new("_assign", "like", format!("%\"{pattern}\"%")));
    }
    query.push(Filter::new(
        "expected_closing",
        "between",
        Value::from(vec![from.to_string(), to.to_string()]),
    ));

    let currency = company_currency(ctx, &company)?;
    // (pipeline, periode) -> nilai.
    let mut grouped: BTreeMap<(String, String), f64> = BTreeMap::new();
    for row in visible(ctx, "Opportunity", query, None)? {
        let Some(closing) = date(text(&row, "expected_closing")) else {
            continue;
        };
        let field = period(period_start(closing, months), monthly).0;
        let raw = text(&row, if by_owner { "_assign" } else { "sales_stage" });
        let key = if raw.is_empty() && amount {
            NOT_ASSIGNED.to_string()
        } else {
            raw.to_string()
        };
        let value = if amount {
            base_amount(ctx, &row, &currency)?
        } else {
            1.0
        };
        *grouped.entry((key, field)).or_insert(0.0) += value;
    }

    let mut order: Vec<String> = Vec::new();
    let mut table: HashMap<String, HashMap<String, f64>> = HashMap::new();
    for ((key, field), value) in &grouped {
        let owners = if !by_owner {
            vec![key.clone()]
        } else {
            let list = assignees(key);
            if assigned.is_empty() {
                list
            } else {
                list.into_iter().filter(|u| *u == assigned).collect()
            }
        };
        for owner in owners {
            if !table.contains_key(&owner) {
                order.push(owner.clone());
            }
            *table
                .entry(owner)
                .or_default()
                .entry(field.clone())
                .or_insert(0.0) += value;
        }
    }

    let kind = if amount { "Currency" } else { "Int" };
    let first = if by_owner {
        column(
            "opportunity_owner",
            "Opportunity Owner",
            "Link",
            Some("User"),
            200,
        )
    } else {
        column("sales_stage", "Sales Stage", "Data", None, 200)
    };
    let mut columns = vec![first];
    for (field, label) in &periods {
        columns.push(column(field, label, kind, None, 200));
    }
    let mut result = Vec::new();
    for owner in &order {
        let mut row = Row::new();
        let value = if owner.is_empty() {
            Value::Null
        } else {
            Value::from(owner.as_str())
        };
        row.insert(pipeline.to_string(), value);
        for (_, field) in grouped.keys() {
            let cell = table
                .get(owner)
                .and_then(|m| m.get(field))
                .copied()
                .unwrap_or(0.0);
            row.insert(field.clone(), value_of(amount, cell));
        }
        result.push(row);
    }
    let values: Vec<Value> = periods
        .iter()
        .map(|(field, _)| {
            let sum: f64 = grouped
                .iter()
                .filter(|((_, f), _)| f == field)
                .map(|(_, v)| v)
                .sum();
            value_of(amount, sum)
        })
        .collect();
    let labels: Vec<&str> = periods.iter().map(|(_, label)| label.as_str()).collect();
    let dataset = if amount { "amount" } else { "count" };
    Ok(ReportResult {
        columns,
        result,
        chart: Some(
            json!({"data": {"labels": labels, "datasets": [{"name": dataset, "values": values}]},
            "type": "line"}),
        ),
        ..ReportResult::default()
    })
}
