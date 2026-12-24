//! `project_overview_breakdown.py` (PRJ-04-008): task per status, penerima tugas, dan hasil penyelesaian.

use std::collections::{BTreeMap, BTreeSet};

use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{Ctx, Result};

use super::OverviewTask;
use crate::util::{find, text};

const TASK_STATUSES: [&str; 6] = [
    "Open",
    "Working",
    "Pending Review",
    "Overdue",
    "Completed",
    "Cancelled",
];
const DELIVERY_OUTCOMES: [&str; 5] = ["On Time", "Late", "No Due Date", "Still Open", "Cancelled"];

/// Nama task per kelompok, dalam urutan `order` lalu sisanya menurut abjad.
fn grouped(groups: BTreeMap<String, Vec<String>>, order: &[&str], key: &str) -> Vec<Value> {
    let custom = groups.keys().filter(|k| !order.contains(&k.as_str()));
    order
        .iter()
        .map(|k| (*k).to_string())
        .chain(custom.cloned())
        .filter_map(|name| {
            groups.get(&name).map(|tasks| {
                let mut row = json!({"count": tasks.len(), "tasks": tasks});
                row[key] = json!(name);
                row
            })
        })
        .collect()
}

pub(super) fn by_status(tasks: &[OverviewTask], today: NaiveDate) -> Value {
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for task in tasks {
        let status = if task.is_closed() {
            task.status.as_str()
        } else {
            task.open_status(today)
        };
        groups
            .entry(status.to_string())
            .or_default()
            .push(task.name.clone());
    }
    json!({"statuses": grouped(groups, &TASK_STATUSES, "status"), "total": tasks.len()})
}

pub(super) fn by_delivery(tasks: &[OverviewTask], today: NaiveDate) -> Value {
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for task in tasks {
        let outcome = match task.status.as_str() {
            "Cancelled" => "Cancelled",
            "Completed" if !task.can_be_late() => "No Due Date",
            "Completed" if task.finished_late(today) => "Late",
            "Completed" => "On Time",
            _ => "Still Open",
        };
        groups
            .entry(outcome.to_string())
            .or_default()
            .push(task.name.clone());
    }
    json!({"outcomes": grouped(groups, &DELIVERY_OUTCOMES, "outcome"), "total": tasks.len()})
}

#[derive(Default)]
struct Load {
    total: usize,
    late: usize,
    tasks: Vec<String>,
}

/// Baris per orang: yang terbanyak dulu, tanpa penerima terakhir.
fn people(rows: BTreeMap<Option<String>, Load>, total: &str, late: &str, late_first: bool) -> Value {
    let mut rows: Vec<(Option<String>, Load)> = rows.into_iter().collect();
    rows.sort_by_key(|(user, load)| {
        let late = i64::try_from(load.late).unwrap_or(0);
        (
            user.is_none(),
            std::cmp::Reverse(load.total),
            if late_first { -late } else { late },
        )
    });
    let rows: Vec<Value> = rows
        .into_iter()
        .map(|(user, load)| {
            let mut row = json!({"user": user, "tasks": load.tasks});
            row[total] = json!(load.total);
            row[late] = json!(load.late);
            row
        })
        .collect();
    json!({"rows": rows})
}

pub(super) fn by_assignee(tasks: &[OverviewTask], today: NaiveDate) -> Value {
    let mut rows: BTreeMap<Option<String>, Load> = BTreeMap::new();
    for task in tasks.iter().filter(|t| !t.is_closed() && !t.is_group) {
        let mut users: Vec<Option<String>> = task.assigned_to.iter().cloned().map(Some).collect();
        if users.is_empty() {
            users.push(None);
        }
        for user in users {
            let load = rows.entry(user).or_default();
            load.total += 1;
            load.late += usize::from(task.is_overdue(today));
            load.tasks.push(task.name.clone());
        }
    }
    people(rows, "open", "overdue", true)
}

pub(super) fn by_completer(ctx: &mut Ctx<'_>, tasks: &[OverviewTask], today: NaiveDate) -> Result<Value> {
    let mut rows: BTreeMap<Option<String>, Load> = BTreeMap::new();
    for task in tasks.iter().filter(|t| t.status == "Completed" && !t.is_group) {
        let mut assigned: BTreeSet<String> = task.assigned_to.iter().cloned().collect();
        // Selesai menutup penugasan, jadi orangnya juga dibaca dari ToDo.
        for todo in find(
            ctx,
            "ToDo",
            &[
                ("reference_type", Value::from("Task")),
                ("reference_name", Value::from(task.name.as_str())),
            ],
        )? {
            let user = text(&todo, "allocated_to");
            if text(&todo, "status") != "Cancelled" && !user.is_empty() {
                assigned.insert(user.to_string());
            }
        }
        let mut users: Vec<Option<String>> = assigned.into_iter().map(Some).collect();
        if users.is_empty() {
            users.push(None);
        }
        for user in users {
            let load = rows.entry(user).or_default();
            load.total += 1;
            load.late += usize::from(task.finished_late(today));
            load.tasks.push(task.name.clone());
        }
    }
    Ok(people(rows, "completed", "late", false))
}
