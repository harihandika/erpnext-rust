//! `costing/billing.py` (PRJ-04-009): Sales Order dan Sales Invoice proyek, terbaru dulu.

use std::collections::{BTreeMap, BTreeSet};

use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use super::summary::Access;
use super::{Pairs, ProjectCostQueries, float};
use crate::util::{dec, text};

const LIST_LIMIT: usize = 5;
/// Ukuran halaman `get_project_invoices`.
pub const INVOICE_PAGE: usize = 20;

/// Jumlah per induk, dan induk yang menyebut proyek lewat itemnya.
fn by_parent(inherited: &Pairs, own: &Pairs) -> (BTreeMap<String, Decimal>, BTreeSet<String>) {
    let mut amounts = BTreeMap::new();
    for (doc, item) in inherited.iter().chain(own) {
        *amounts
            .entry(text(doc, "name").to_string())
            .or_insert(Decimal::ZERO) += dec(item, "base_net_amount");
    }
    let by_item = own.iter().map(|(doc, _)| text(doc, "name").to_string()).collect();
    (amounts, by_item)
}

fn listed(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    amounts: &BTreeMap<String, Decimal>,
    fields: &[&str],
    order_by: &str,
    start: usize,
    limit: Option<usize>,
) -> Result<Vec<Row>> {
    if amounts.is_empty() {
        return Ok(Vec::new());
    }
    let names: Vec<Value> = amounts.keys().map(|n| Value::from(n.as_str())).collect();
    let mut list = ListQuery::filtered(vec![Filter::new("name", "in", Value::Array(names))])
        .fields(fields)
        .order_by(order_by);
    list.limit_start = start;
    list.limit = limit;
    let mut rows = query::get_list(ctx, doctype, &list)?;
    for row in &mut rows {
        let amount = amounts.get(text(row, "name")).copied().unwrap_or_default();
        row.insert("amount".into(), json!(float(amount)));
    }
    Ok(rows)
}

/// Sales Invoice proyek yang boleh dibaca, dengan jumlah yang ditagihkan ke proyek ini; `None` tanpa akses.
pub fn invoices(
    ctx: &mut Ctx<'_>,
    project: &str,
    access: &Access,
    start: usize,
    limit: Option<usize>,
) -> Result<Option<(Vec<Row>, BTreeSet<String>)>> {
    if !access.invoices {
        return Ok(None);
    }
    let queries = ProjectCostQueries::new(project);
    let (inherited, own) = queries.item_rows(ctx, "Sales Invoice", "Sales Invoice Item")?;
    let (amounts, by_item) = by_parent(&inherited, &own);
    let rows = listed(
        ctx,
        "Sales Invoice",
        &amounts,
        &["name", "posting_date", "status", "project"],
        "posting_date desc, name desc",
        start,
        limit,
    )?;
    Ok(Some((rows, by_item)))
}

/// Filter daftar yang menemukan dokumen yang dihitung, atau null bila caranya campuran.
fn list_filter(rows: &[Row], project: &str, by_item: &BTreeSet<String>, child: &str) -> Value {
    if rows.iter().all(|r| text(r, "project") == project) {
        return json!({"project": project});
    }
    if rows.iter().all(|r| by_item.contains(text(r, "name"))) {
        let mut filter = Row::new();
        filter.insert(format!("{child}.project"), Value::from(project));
        return Value::Object(filter);
    }
    Value::Null
}

/// `ProjectBilling.build`.
pub fn build(ctx: &mut Ctx<'_>, project: &str, access: &Access) -> Result<Value> {
    let orders = if access.sales_orders {
        let queries = ProjectCostQueries::new(project);
        let (inherited, own) = queries.item_rows(ctx, "Sales Order", "Sales Order Item")?;
        let (amounts, by_item) = by_parent(&inherited, &own);
        let rows = listed(
            ctx,
            "Sales Order",
            &amounts,
            &[
                "name",
                "transaction_date",
                "status",
                "base_net_total",
                "per_billed",
                "project",
            ],
            "transaction_date desc, name desc",
            0,
            None,
        )?;
        Some((rows, by_item))
    } else {
        None
    };
    let invoices = invoices(ctx, project, access, 0, None)?;
    let mut out = Row::new();
    match orders {
        Some((mut rows, by_item)) => {
            let filter = if rows.is_empty() {
                Value::Null
            } else {
                list_filter(&rows, project, &by_item, "Sales Order Item")
            };
            out.insert("sales_order_count".into(), json!(rows.len()));
            if !filter.is_null() {
                rows.truncate(LIST_LIMIT);
            }
            out.insert("sales_orders".into(), json!(rows));
            out.insert("order_filter".into(), filter);
        }
        None => {
            for key in ["sales_orders", "sales_order_count", "order_filter"] {
                out.insert(key.into(), Value::Null);
            }
        }
    }
    match invoices {
        Some((mut rows, by_item)) => {
            let filter = if rows.is_empty() {
                Value::Null
            } else {
                list_filter(&rows, project, &by_item, "Sales Invoice Item")
            };
            out.insert("invoice_count".into(), json!(rows.len()));
            rows.truncate(LIST_LIMIT);
            out.insert("invoices".into(), json!(rows));
            out.insert("invoice_filter".into(), filter);
        }
        None => {
            for key in ["invoices", "invoice_count", "invoice_filter"] {
                out.insert(key.into(), Value::Null);
            }
        }
    }
    Ok(Value::Object(out))
}
