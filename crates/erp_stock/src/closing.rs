//! Pembuatan Stock Closing Balance saat Stock Closing Entry disubmit (`StockClosing`), lewat `doc_events`
//! karena antrean FIFO berada di laporan Stock Ageing. Inventory Dimension belum diport.

use std::collections::{HashMap, HashSet};

use erp_stock_core::StockClosingBalance;
use erp_stock_core::closing::{has_pending_reposts, later_entry, remove_balances, validate_period_open};
use frappe_core::document::{self, DocEvent};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::Value;
use frappe_core::method::Method;
use frappe_core::num::{cint, flt};
use frappe_core::permissions::{self, Perm};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Registry, Result};

use crate::common::{Precision, decimal, flag, float, row_of, text, throw};
use crate::reports::ageing::closing_queues;

const DOCTYPE: &str = "Stock Closing Entry";

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(flt(v)))
}

fn day(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.get(..10)?, "%Y-%m-%d").ok()
}

type Key = (String, String, Option<String>);

/// Satu sumber angka: baris Stock Closing Balance sebelumnya, Stock Ledger Entry, atau satu baris bundle-nya.
struct Line {
    keys: Vec<Key>,
    name: String,
    actual_qty: f64,
    qty_after: Option<f64>,
    value_difference: f64,
    /// (qty, nilai) baris Serial and Batch Entry.
    bundle: Option<(f64, f64)>,
}

struct Total {
    key: Key,
    qty: f64,
    value_difference: f64,
}

#[derive(Default)]
struct Totals {
    rows: Vec<Total>,
    index: HashMap<Key, usize>,
    counted: HashSet<(Key, String)>,
}

impl Totals {
    fn add(&mut self, line: &Line) {
        for key in &line.keys {
            // total item-gudang memakai selisih nilai SLE sekali; kunci batch memakai nilai per batch
            let value = if key.2.is_some() {
                line.bundle.map_or(line.value_difference, |(_, value)| value)
            } else if line.name.is_empty() || self.counted.insert((key.clone(), line.name.clone())) {
                line.value_difference
            } else {
                0.0
            };
            let qty = line.bundle.map_or(line.actual_qty, |(qty, _)| qty);
            match self.index.get(key) {
                Some(&at) => {
                    let total = &mut self.rows[at];
                    total.qty += qty;
                    total.value_difference += value;
                    if line.bundle.is_none() && line.actual_qty == 0.0 {
                        if let Some(after) = line.qty_after {
                            total.qty = after;
                        }
                    }
                }
                None => {
                    let qty = match line.bundle {
                        None if line.actual_qty == 0.0 => line.qty_after.unwrap_or(0.0),
                        _ => qty,
                    };
                    self.index.insert(key.clone(), self.rows.len());
                    self.rows.push(Total {
                        key: key.clone(),
                        qty,
                        value_difference: value,
                    });
                }
            }
        }
    }
}

fn sort_key(row: &Row) -> (String, String, String) {
    (
        text(row, "posting_datetime").to_string(),
        text(row, "creation").to_string(),
        text(row, "name").to_string(),
    )
}

/// `get_stock_closing_entries`: saldo penutupan sebelumnya ditambah SLE sesudahnya sampai `to`.
fn totals(ctx: &mut Ctx<'_>, company: &str, from: NaiveDate, to: NaiveDate) -> Result<Vec<Total>> {
    let previous = ctx
        .store
        .find(
            DOCTYPE,
            &[("company", Value::from(company)), ("docstatus", Value::from(1))],
        )?
        .into_iter()
        .filter(|r| text(r, "status") == "Completed")
        .filter_map(|r| day(text(&r, "to_date")).map(|d| (d, text(&r, "name").to_string())))
        .filter(|(d, _)| *d < from)
        .max();
    let mut totals = Totals::default();
    if let Some((_, name)) = &previous {
        let filters = [
            ("company", Value::from(company)),
            ("stock_closing_entry", Value::from(name.as_str())),
        ];
        let mut rows = ctx.store.find(StockClosingBalance::DOCTYPE, &filters)?;
        rows.sort_by_key(sort_key);
        for row in rows {
            let batch = Some(text(&row, "batch_no").to_string()).filter(|b| !b.is_empty());
            totals.add(&Line {
                keys: vec![(
                    text(&row, "item_code").to_string(),
                    text(&row, "warehouse").to_string(),
                    batch,
                )],
                name: text(&row, "name").to_string(),
                actual_qty: num(&row, "actual_qty"),
                qty_after: None,
                value_difference: num(&row, "stock_value_difference"),
                bundle: None,
            });
        }
    }
    let since = previous.and_then(|(d, _)| d.succ_opt()).unwrap_or(NaiveDate::MIN);
    let filters = [("company", Value::from(company))];
    let mut entries = ctx.store.find("Stock Ledger Entry", &filters)?;
    entries.retain(|r| {
        !flag(r, "is_cancelled")
            && r.get("docstatus").map_or(0, |v| cint(v, 0)) == 1
            && day(text(r, "posting_date")).is_some_and(|d| d >= since && d <= to)
    });
    entries.sort_by_key(sort_key);
    for row in entries {
        let (item, warehouse) = (
            text(&row, "item_code").to_string(),
            text(&row, "warehouse").to_string(),
        );
        let mut batch_lines = Vec::new();
        let bundle = text(&row, "serial_and_batch_bundle");
        if !bundle.is_empty() && flag(&row, "has_batch_no") {
            batch_lines = erp_stock_core::bundle::entries_of(ctx, bundle)?;
        }
        let line = |batch: Option<&str>, values: Option<(f64, f64)>| {
            let mut keys = vec![(item.clone(), warehouse.clone(), None)];
            let own = Some(text(&row, "batch_no")).filter(|b| !b.is_empty());
            for batch in [own, batch].into_iter().flatten() {
                keys.push((item.clone(), warehouse.clone(), Some(batch.to_string())));
            }
            Line {
                keys,
                name: text(&row, "name").to_string(),
                actual_qty: num(&row, "actual_qty"),
                qty_after: Some(num(&row, "qty_after_transaction")),
                value_difference: num(&row, "stock_value_difference"),
                bundle: values,
            }
        };
        if batch_lines.is_empty() {
            totals.add(&line(None, None));
        }
        for entry in &batch_lines {
            let batch = Some(text(entry, "batch_no")).filter(|b| !b.is_empty());
            let values = (num(entry, "qty"), num(entry, "stock_value_difference"));
            totals.add(&line(batch, Some(values)));
        }
    }
    Ok(totals.rows)
}

/// `create_stock_closing_balance_entries`.
fn create_balances(ctx: &mut Ctx<'_>, name: &str, entry: &Row) -> Result<()> {
    let company = text(entry, "company").to_string();
    let (Some(from), Some(to)) = (day(text(entry, "from_date")), day(text(entry, "to_date"))) else {
        return throw("To Date is mandatory");
    };
    let queues = closing_queues(ctx, &company, to)?;
    let precision = Precision::of(ctx);
    let now = ctx.now().time();
    for total in totals(ctx, &company, from, to)? {
        let qty = precision.qty(total.qty);
        if qty == 0.0 && total.value_difference == 0.0 {
            continue;
        }
        let (item_code, warehouse, batch) = total.key;
        let item = row_of(ctx, "Item", &item_code)?;
        let some = |value: &str| Some(value.to_string()).filter(|v| !v.is_empty());
        let mut balance = StockClosingBalance {
            fifo_queue: if batch.is_none() {
                queues.get(&(item_code.clone(), warehouse.clone())).cloned()
            } else {
                None
            },
            item_name: some(text(&item, "item_name")),
            item_group: some(text(&item, "item_group")),
            stock_uom: some(text(&item, "stock_uom")),
            item_code: Some(item_code),
            warehouse: Some(warehouse),
            batch_no: batch,
            actual_qty: decimal(qty),
            stock_value_difference: decimal(total.value_difference),
            stock_value: decimal(total.value_difference),
            valuation_rate: decimal(if qty == 0.0 {
                0.0
            } else {
                total.value_difference / qty
            }),
            posting_date: Some(to),
            posting_time: Some(now),
            posting_datetime: Some(to.and_time(now)),
            stock_closing_entry: Some(name.to_string()),
            company: Some(company.clone()),
            ..StockClosingBalance::default()
        };
        ctx.with_flags(
            |f| {
                f.ignore_permissions = true;
                f.ignore_links = true;
            },
            |ctx| document::insert(ctx, &mut balance),
        )?;
    }
    Ok(())
}

fn set_status(ctx: &mut Ctx<'_>, name: &str, status: &str) -> Result<()> {
    store::set_value(ctx.store, DOCTYPE, name, &[("status", Value::from(status))])
}

fn check_reposts(ctx: &mut Ctx<'_>, name: &str, entry: &Row) -> Result<()> {
    let upto = day(text(entry, "to_date"));
    if let Some(to) = upto {
        if has_pending_reposts(ctx, text(entry, "company"), to)? {
            return throw(format!(
                "Cannot generate the closing balance of Stock Closing Entry {name} while Repost Item Valuation entries dated on or before {} are pending. Try again once they are completed.",
                to.format("%d-%m-%Y")
            ));
        }
    }
    Ok(())
}

/// `prepare_closing_stock_balance`: buat ulang saldo entry submitted; status `Completed` atau `Failed`.
pub fn generate(ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
    let entry = row_of(ctx, DOCTYPE, name)?;
    if entry.get("docstatus").map_or(0, |v| cint(v, 0)) != 1 {
        return throw(format!(
            "Stock Closing Entry {name} must be submitted to generate the closing balance"
        ));
    }
    check_reposts(ctx, name, &entry)?;
    set_status(ctx, name, "In Progress")?;
    let outcome = ctx.transaction(|ctx| {
        remove_balances(ctx, name)?;
        create_balances(ctx, name, &entry)
    });
    match outcome {
        Ok(()) => set_status(ctx, name, "Completed"),
        Err(_) => set_status(ctx, name, "Failed"),
    }
}

fn on_submit(ctx: &mut Ctx<'_>, _doctype: &str, doc: &mut Row) -> Result<()> {
    let name = text(doc, "name").to_string();
    generate(ctx, &name)?;
    let status = row_of(ctx, DOCTYPE, &name)?
        .get("status")
        .cloned()
        .unwrap_or(Value::Null);
    doc.insert("status".into(), status);
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct Args {
    name: String,
}

fn require_write(ctx: &mut Ctx<'_>, name: &str) -> Result<Row> {
    let row = store::get(ctx.store, DOCTYPE, name)?.ok_or_else(|| Error::not_found(DOCTYPE, name))?;
    if permissions::has_permission(ctx, DOCTYPE, Perm::Write, Some(&row))? {
        Ok(row)
    } else {
        Err(Error::PermissionDenied(format!(
            "No permission for {DOCTYPE} {name}"
        )))
    }
}

fn enqueue_job(ctx: &mut Ctx<'_>, args: Args) -> Result<()> {
    require_write(ctx, &args.name)?;
    generate(ctx, &args.name)
}

fn regenerate_closing_balance(ctx: &mut Ctx<'_>, args: Args) -> Result<()> {
    let entry = require_write(ctx, &args.name)?;
    if let Some(to) = day(text(&entry, "to_date")) {
        let company = text(&entry, "company").to_string();
        validate_period_open(ctx, &company, to, &args.name)?;
        if let Some(later) = later_entry(ctx, &company, to, &args.name)? {
            return throw(format!(
                "Cannot regenerate Stock Closing Entry {} because the later Stock Closing Entry {later} is built on it. Cancel {later} first.",
                args.name
            ));
        }
    }
    generate(ctx, &args.name)
}

/// `doc_events` dan endpoint Stock Closing Entry.
pub(crate) fn register(reg: &mut Registry) {
    reg.doc_event(DOCTYPE, DocEvent::OnSubmit, on_submit);
    reg.whitelist(
        "erpnext.stock.doctype.stock_closing_entry.stock_closing_entry.enqueue_job",
        Method::new(enqueue_job),
    );
    reg.whitelist(
        "erpnext.stock.doctype.stock_closing_entry.stock_closing_entry.regenerate_closing_balance",
        Method::new(regenerate_closing_balance),
    );
}
