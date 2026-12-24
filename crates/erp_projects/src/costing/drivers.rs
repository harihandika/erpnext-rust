//! `costing/drivers.py` (PRJ-04-010): aktivitas, orang, supplier, dan item yang paling banyak makan biaya.

use std::collections::{BTreeMap, BTreeSet};

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{Ctx, Result};

use super::summary::Access;
use super::{ProjectCostQueries, float};
use crate::util::{dec, get_row, text};

const DRIVER_LIMIT: usize = 5;
const UNDERSTATED_LABOUR_SHARE: f64 = 5.0;

#[derive(Debug, Default, Clone)]
struct Group {
    label: String,
    hours: f64,
    amount: f64,
    unpriced_hours: f64,
    documents: BTreeSet<String>,
}

/// Kelompok terurut menurut jumlah (atau jam), terbesar dulu.
fn sorted(groups: BTreeMap<String, Group>, by_amount: bool) -> Vec<(String, Group)> {
    let mut out: Vec<(String, Group)> = groups.into_iter().collect();
    out.sort_by(|a, b| {
        let key = |g: &Group| if by_amount { g.amount } else { g.hours };
        key(&b.1).total_cmp(&key(&a.1))
    });
    out
}

fn labour_by(ctx: &mut Ctx<'_>, project: &str, by_employee: bool) -> Result<BTreeMap<String, Group>> {
    let queries = ProjectCostQueries::readable(project);
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    for log in queries.time_logs(ctx)? {
        let (name, label) = if by_employee {
            let sheet = get_row(ctx, "Timesheet", text(&log, "parent"))?.unwrap_or_default();
            (
                text(&sheet, "employee").to_string(),
                text(&sheet, "employee_name").to_string(),
            )
        } else {
            (text(&log, "activity_type").to_string(), String::new())
        };
        let group = groups.entry(name).or_default();
        let hours = float(dec(&log, "hours"));
        group.label = label;
        group.hours += hours;
        group.amount += float(dec(&log, "base_costing_amount"));
        if dec(&log, "costing_rate").is_zero() {
            group.unpriced_hours += hours;
        }
    }
    Ok(groups)
}

fn labour_row(name: &str, group: &Group, access: &Access, labelled: bool) -> Value {
    let mut row = json!({"name": name, "hours": group.hours});
    if labelled {
        row["label"] = json!(group.label);
    }
    if access.labour {
        row["amount"] = json!(group.amount);
        row["unpriced_hours"] = json!(group.unpriced_hours);
    }
    row
}

/// `CostDrivers.build`: daftar yang tidak boleh dibuka bernilai null.
pub fn build(ctx: &mut Ctx<'_>, project: &str, access: &Access) -> Result<Value> {
    let mut activities = Value::Null;
    let mut employees = Value::Null;
    if access.timesheets {
        for (by_employee, out) in [(false, &mut activities), (true, &mut employees)] {
            let groups = sorted(labour_by(ctx, project, by_employee)?, access.labour);
            *out = Value::Array(
                groups
                    .iter()
                    .take(DRIVER_LIMIT)
                    .map(|(name, g)| labour_row(name, g, access, by_employee))
                    .collect(),
            );
        }
    }
    let queries = ProjectCostQueries::readable(project);
    let suppliers = if access.purchases {
        let mut groups: BTreeMap<String, Group> = BTreeMap::new();
        for (invoice, _, amount) in queries.non_stock_purchases(ctx)? {
            let group = groups.entry(text(&invoice, "supplier").to_string()).or_default();
            group.label = text(&invoice, "supplier_name").to_string();
            group.amount += float(amount);
            group.documents.insert(text(&invoice, "name").to_string());
        }
        Value::Array(
            sorted(groups, true)
                .iter()
                .take(DRIVER_LIMIT)
                .map(|(name, g)| {
                    json!({"name": name, "label": g.label, "amount": g.amount, "documents": g.documents.len()})
                })
                .collect(),
        )
    } else {
        Value::Null
    };
    let items = if access.materials {
        let mut groups: BTreeMap<String, Group> = BTreeMap::new();
        for entry in queries.stock_consumption_entries(ctx)? {
            let group = groups.entry(text(&entry, "item_code").to_string()).or_default();
            group.amount -= float(dec(&entry, "stock_value_difference"));
        }
        Value::Array(
            sorted(groups, true)
                .iter()
                .take(DRIVER_LIMIT)
                .map(|(name, g)| json!({"name": name, "amount": g.amount}))
                .collect(),
        )
    } else {
        Value::Null
    };
    Ok(json!({"activities": activities, "employees": employees, "suppliers": suppliers, "items": items}))
}

/// `summarise_rate_gaps`: jam tanpa tarif biaya, ditaksir dengan tarif rata-rata jam yang bertarif.
pub fn rate_gaps(ctx: &mut Ctx<'_>, project: &str, access: &Access) -> Result<Value> {
    if !access.labour {
        return Ok(Value::Null);
    }
    let groups = labour_by(ctx, project, false)?;
    let unpriced: f64 = groups.values().map(|g| g.unpriced_hours).sum();
    let all: f64 = groups.values().map(|g| g.hours).sum();
    let priced = all - unpriced;
    let amount: f64 = groups.values().map(|g| g.amount).sum();
    let average = if priced == 0.0 { 0.0 } else { amount / priced };
    let share = if all == 0.0 {
        0.0
    } else {
        (unpriced * 1000.0 / all).round() / 10.0
    };
    let estimate = (average != 0.0).then_some(unpriced * average);
    Ok(json!({"hours": unpriced, "share": share, "estimate": estimate,
        "understated": share >= UNDERSTATED_LABOUR_SHARE}))
}
