//! Laporan yang memeriksa nilai: COGS By Item Group (STK-07-007) dan FIFO Queue vs Qty After Transaction
//! Comparison (STK-07-011).

use std::collections::{HashMap, HashSet};

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::report::{Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, nestedset};

use erp_stock_core::balance::ValuationMethod;
use erp_stock_core::ledger::valuation_method;

use super::inventory::{result, row};
use super::{allowed_companies, column, date_range, filter, flag, in_subtrees, list, number, text};

/// Laporan di berkas ini.
pub const REPORTS: [Report; 2] = [
    Report {
        name: "COGS By Item Group",
        ref_doctype: "GL Entry",
        roles: &["Accounts User", "Accounts Manager", "Auditor"],
        add_total_row: false,
        execute: cogs_by_item_group,
    },
    Report {
        name: "FIFO Queue vs Qty After Transaction Comparison",
        ref_doctype: "Stock Ledger Entry",
        roles: &["Administrator"],
        add_total_row: false,
        execute: fifo_queue_comparison,
    },
];

fn float(row: &Row, key: &str) -> f64 {
    number(row, key).to_string().parse().unwrap_or(0.0)
}

struct Node<'a> {
    name: &'a str,
    is_group: bool,
    level: usize,
    own: f64,
    total: f64,
}

/// `get_leveled_dict`, `assign_self_values`, `assign_agg_values`, dan baris laporan. `groups` berisi
/// `(name, is_group, lft, rgt)`; `values` nilai COGS milik sendiri per item group.
pub fn cogs_rows(groups: &[(String, bool, i64, i64)], values: &HashMap<String, f64>) -> Vec<Row> {
    let mut sorted: Vec<&(String, bool, i64, i64)> = groups.iter().collect();
    sorted.sort_by_key(|g| g.2);
    let mut nodes: Vec<Node<'_>> = Vec::with_capacity(sorted.len());
    let (mut level, mut nesting) = (0usize, Vec::<i64>::new());
    for (name, is_group, lft, rgt) in sorted {
        while level > 0 && nesting.last().is_some_and(|r| r < lft) {
            nesting.pop();
            level -= 1;
        }
        nodes.push(Node {
            name,
            is_group: *is_group,
            level,
            own: values.get(name).copied().unwrap_or(0.0),
            total: 0.0,
        });
        if rgt - lft > 1 {
            level += 1;
            nesting.push(*rgt);
        }
    }
    // Akumulasi mundur persis seperti ERPNext (satu tumpukan untuk seluruh pohon).
    if let Some(mut previous) = nodes.first().map(|n| n.level) {
        let mut accumulated = vec![0.0f64];
        for node in nodes.iter_mut().skip(1).rev() {
            if node.level > previous {
                accumulated.push(node.own);
            } else if let Some(last) = accumulated.last_mut() {
                *last += node.own;
            }
            node.total = if node.level == previous {
                node.own
            } else {
                accumulated.last().copied().unwrap_or(0.0)
            };
            previous = node.level;
        }
        let sum: f64 = accumulated.iter().sum();
        if let Some(root) = nodes.first_mut() {
            root.total = sum + root.own;
        }
    }
    let line = |name: &str, value: f64, bold: bool, indent: usize| {
        let label = if bold {
            format!("<strong>{name}</strong>")
        } else {
            name.to_string()
        };
        row(vec![
            ("item_group", json!(label)),
            ("cogs_debit", json!(value)),
            ("indent", json!(indent)),
        ])
    };
    let mut out = Vec::new();
    for node in nodes.iter().filter(|n| n.total != 0.0) {
        out.push(line(node.name, node.total, node.is_group, node.level));
        if node.own < node.total && node.own > 0.0 {
            out.push(line(node.name, node.own, false, node.level + 1));
        }
    }
    out
}

/// Voucher yang barisnya membawa `expense_account`.
fn item_row_doctypes(voucher_type: &str) -> &'static [&'static str] {
    match voucher_type {
        "Delivery Note" => &["Delivery Note Item"],
        "Sales Invoice" => &["Sales Invoice Item"],
        "POS Invoice" => &["POS Invoice Item"],
        "Stock Entry" => &["Stock Entry Detail"],
        "Purchase Invoice" => &["Purchase Invoice Item"],
        "Purchase Receipt" => &["Purchase Receipt Item"],
        "Subcontracting Receipt" => &[
            "Subcontracting Receipt Item",
            "Subcontracting Receipt Supplied Item",
        ],
        _ => &[],
    }
}

fn cogs_by_item_group(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let company = filter(filters, "company").unwrap_or("");
    let (from, to) = date_range(filters)?;
    let account = store::get(ctx.store, "Company", company)?
        .map(|c| text(&c, "default_expense_account").to_string())
        .unwrap_or_default();
    let query = [
        ("company", Value::from(company)),
        ("is_cancelled", Value::from(0)),
    ];
    let vouchers: HashSet<String> = ctx
        .store
        .find("GL Entry", &query)?
        .iter()
        .filter(|g| {
            let date = text(g, "posting_date");
            date >= from && date <= to && (account.is_empty() || text(g, "account") == account)
        })
        .map(|g| text(g, "voucher_no").to_string())
        .collect();
    let mut booked: HashMap<String, bool> = HashMap::new();
    let mut values: HashMap<String, f64> = HashMap::new();
    let mut groups_of: HashMap<String, String> = HashMap::new();
    for sle in ctx
        .store
        .find("Stock Ledger Entry", &[("is_cancelled", Value::from(0))])?
    {
        if !vouchers.contains(text(&sle, "voucher_no")) {
            continue;
        }
        let kind = text(&sle, "voucher_type");
        let (doctypes, key) = if kind == "Stock Reconciliation" {
            (&["Stock Reconciliation"][..], text(&sle, "voucher_no"))
        } else {
            (item_row_doctypes(kind), text(&sle, "voucher_detail_no"))
        };
        if !doctypes.is_empty() {
            let cached = format!("{kind}:{key}");
            let found = match booked.get(&cached) {
                Some(found) => *found,
                None => {
                    let mut found = false;
                    for doctype in doctypes {
                        if ctx.registry.has(doctype) {
                            found = found
                                || store::get(ctx.store, doctype, key)?
                                    .is_some_and(|r| text(&r, "expense_account") == account);
                        }
                    }
                    booked.insert(cached, found);
                    found
                }
            };
            if !found {
                continue;
            }
        }
        let code = text(&sle, "item_code").to_string();
        let group = match groups_of.get(&code) {
            Some(group) => group.clone(),
            None => {
                let group = store::get(ctx.store, "Item", &code)?
                    .map(|i| text(&i, "item_group").to_string())
                    .unwrap_or_default();
                groups_of.insert(code, group.clone());
                group
            }
        };
        *values.entry(group).or_default() -= float(&sle, "stock_value_difference");
    }
    let groups: Vec<(String, bool, i64, i64)> = ctx
        .store
        .find("Item Group", &[])?
        .iter()
        .map(|g| {
            let int = |key| g.get(key).map_or(0, |v| frappe_core::num::cint(v, 0));
            (
                text(g, "name").to_string(),
                flag(g, "is_group"),
                int("lft"),
                int("rgt"),
            )
        })
        .collect();
    Ok(result(
        vec![
            column("item_group", "Item Group", "Data", None, 200),
            column("cogs_debit", "COGS Debit", "Currency", None, 200),
        ],
        cogs_rows(&groups, &values),
    ))
}

/// Antrean `stock_queue`: total qty dan nilai.
fn queue_totals(row: &Row) -> (f64, f64) {
    let queue: Vec<Vec<f64>> =
        frappe_core::meta::serde_json::from_str(text(row, "stock_queue")).unwrap_or_default();
    queue.iter().fold((0.0, 0.0), |(qty, value), layer| {
        let q = layer.first().copied().unwrap_or(0.0);
        let r = layer.get(1).copied().unwrap_or(0.0);
        (qty + q, value + q * r)
    })
}

fn fifo_queue_comparison(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let wanted = list(filters, "warehouse");
    let item = filter(filters, "item_code");
    let group = filter(filters, "item_group");
    if wanted.is_empty() && item.is_none() && group.is_none() {
        return Err(Error::validation(
            "Any one of following filters required: warehouse, Item Code, Item Group",
        ));
    }
    let warehouses = if wanted.is_empty() {
        None
    } else {
        let all = ctx.store.find("Warehouse", &[])?;
        Some(in_subtrees(&all, &wanted)?)
    };
    let grouped: Option<HashSet<String>> = match (item, group) {
        (None, Some(group)) => {
            let mut groups = vec![group.to_string()];
            groups.extend(nestedset::descendants_of(ctx, "Item Group", group)?);
            Some(
                ctx.store
                    .find("Item", &[])?
                    .iter()
                    .filter(|i| groups.iter().any(|g| g == text(i, "item_group")))
                    .map(|i| text(i, "name").to_string())
                    .collect(),
            )
        }
        _ => None,
    };
    let companies = allowed_companies(ctx, "Stock Ledger Entry")?;
    let company = filter(filters, "company");
    let from = filter(filters, "from_date").unwrap_or("");
    let to = filter(filters, "to_date");
    let mut ledger = ctx
        .store
        .find("Stock Ledger Entry", &[("is_cancelled", Value::from(0))])?;
    ledger.retain(|r| {
        let date = text(r, "posting_date");
        warehouses
            .as_ref()
            .is_none_or(|w| w.iter().any(|n| n == text(r, "warehouse")))
            && item.is_none_or(|i| i == text(r, "item_code"))
            && grouped.as_ref().is_none_or(|g| g.contains(text(r, "item_code")))
            && company.is_none_or(|c| c == text(r, "company"))
            && companies
                .as_ref()
                .is_none_or(|c| c.iter().any(|n| n == text(r, "company")))
            && date >= from
            && to.is_none_or(|t| date <= t)
    });
    ledger.sort_by(|a, b| {
        (text(a, "posting_datetime"), text(a, "creation"))
            .cmp(&(text(b, "posting_datetime"), text(b, "creation")))
    });
    let mut groups: Vec<((String, String), Vec<Row>)> = Vec::new();
    for entry in ledger {
        let key = (
            text(&entry, "item_code").to_string(),
            text(&entry, "warehouse").to_string(),
        );
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, rows)) => rows.push(entry),
            None => groups.push((key, vec![entry])),
        }
    }
    let mut out = Vec::new();
    for ((code, _), mut entries) in groups {
        let found = store::get(ctx.store, "Item", &code)?.unwrap_or_default();
        let serial_without_valuation =
            flag(&found, "has_serial_no") && !flag(&found, "use_serial_no_wise_valuation");
        let mut first_bad = None;
        for index in 0..entries.len() {
            let company = text(&entries[index], "company").to_string();
            let moving = valuation_method(ctx, &code, &company)? == ValuationMethod::MovingAverage;
            let batch = text(&entries[index], "batch_no").to_string();
            let batchwise = !batch.is_empty()
                && store::get(ctx.store, "Batch", &batch)?
                    .is_some_and(|b| flag(&b, "use_batchwise_valuation"));
            let entry = &mut entries[index];
            if !batch.is_empty() {
                entry.insert("use_batchwise_valuation".to_string(), i32::from(batchwise).into());
            }
            let keeps = !moving
                && (serial_without_valuation
                    || (text(entry, "serial_and_batch_bundle").is_empty()
                        && text(entry, "serial_no").is_empty()
                        && !batchwise));
            if !keeps {
                continue;
            }
            let (qty, value) = queue_totals(entry);
            let qty_diff = float(entry, "qty_after_transaction") - qty;
            let value_diff = float(entry, "stock_value") - value;
            entry.insert("fifo_queue_qty".to_string(), json!(qty));
            entry.insert("fifo_stock_value".to_string(), json!(value));
            entry.insert("fifo_qty_diff".to_string(), json!(qty_diff));
            entry.insert("fifo_value_diff".to_string(), json!(value_diff));
            if qty_diff.abs() > 0.001 || value_diff.abs() > 0.1 {
                first_bad = Some(index);
                break;
            }
        }
        if let Some(index) = first_bad {
            if index > 0 {
                out.push(entries[index - 1].clone());
            }
            out.push(entries[index].clone());
            out.push(Row::new());
        }
    }
    let columns = [
        ("name", "Stock Ledger Entry", "Link", Some("Stock Ledger Entry")),
        ("item_code", "Item Code", "Link", Some("Item")),
        ("warehouse", "Warehouse", "Link", Some("Warehouse")),
        ("posting_date", "Posting Date", "Data", None),
        ("posting_time", "Posting Time", "Data", None),
        ("creation", "Creation", "Data", None),
        ("voucher_type", "Voucher Type", "Link", Some("DocType")),
        ("voucher_no", "Voucher No", "Dynamic Link", Some("voucher_type")),
        ("batch_no", "Batch", "Link", Some("Batch")),
        ("use_batchwise_valuation", "Batchwise Valuation", "Check", None),
        ("actual_qty", "Qty Change", "Float", None),
        (
            "qty_after_transaction",
            "(A) Qty After Transaction",
            "Float",
            None,
        ),
        ("stock_queue", "FIFO/LIFO Queue", "Data", None),
        ("fifo_queue_qty", "(C) Total qty in queue", "Float", None),
        ("fifo_qty_diff", "A - C", "Float", None),
        ("stock_value", "(D) Balance Stock Value", "Float", None),
        (
            "fifo_stock_value",
            "(E) Balance Stock Value in Queue",
            "Float",
            None,
        ),
        ("fifo_value_diff", "D - E", "Float", None),
        ("valuation_rate", "(H) Valuation Rate", "Float", None),
    ];
    Ok(result(
        columns
            .iter()
            .map(|(f, l, t, o)| column(f, l, t, *o, 130))
            .collect(),
        out,
    ))
}
