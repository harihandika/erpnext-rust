//! Serial and Batch Wise Stock Balance (STK-07-039): baris Stock Balance, di bawahnya satu baris per batch,
//! beserta nomor seri yang masih ada (`serial_and_batch_wise_stock_balance.py`).

use std::collections::{BTreeMap, HashMap};

use erp_stock_core::batch::serial_nos;
use erp_stock_core::bundle;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::report::{Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result, single};

use super::serial_batch::add_number_labels;
use super::{column, filter, flag, json_number, number, stock_balance, text, with_iso_dates};
use crate::common::{Precision, decimal, float};

/// Definisi laporan.
pub const REPORT: Report = Report {
    name: "Serial and Batch Wise Stock Balance",
    ref_doctype: "Stock Ledger Entry",
    roles: &["Stock User", "Accounts Manager"],
    add_total_row: false,
    execute,
};

#[derive(Debug, Default, Clone, Copy)]
struct Amount {
    qty: Decimal,
    value: Decimal,
}

#[derive(Debug, Default)]
struct Batch {
    opening: Amount,
    incoming: Amount,
    outgoing: Amount,
    balance: Amount,
}

/// Batch dan nomor seri sebuah (item, gudang).
#[derive(Debug, Default)]
struct Pair {
    batches: BTreeMap<String, Batch>,
    /// (batch, nomor seri) -> jumlah masuk dikurangi keluar.
    serials: Vec<((String, String), i64)>,
}

impl Pair {
    fn count(&mut self, batch: &str, serial: &str, change: i64) {
        match self
            .serials
            .iter_mut()
            .find(|((b, s), _)| b == batch && s == serial)
        {
            Some((_, qty)) => *qty += change,
            None => self
                .serials
                .push(((batch.to_string(), serial.to_string()), change)),
        }
    }

    fn in_stock(&self, batch: Option<&str>) -> Vec<String> {
        self.serials
            .iter()
            .filter(|((b, _), qty)| *qty > 0 && batch.is_none_or(|w| w == b))
            .map(|((_, s), _)| s.clone())
            .collect()
    }
}

/// Satu baris batch/serial dari ledger: isi bundle, atau field lama di ledger-nya.
struct Line {
    batch: String,
    serial: String,
    qty: Decimal,
    value: Decimal,
}

fn lines_of(ctx: &mut Ctx<'_>, entry: &Row) -> Result<Vec<Line>> {
    let package = text(entry, "serial_and_batch_bundle");
    if package.is_empty() {
        return Ok(vec![Line {
            batch: text(entry, "batch_no").to_string(),
            serial: text(entry, "serial_no").to_string(),
            qty: number(entry, "actual_qty"),
            value: number(entry, "stock_value_difference"),
        }]);
    }
    let mut rows = bundle::entries_of(ctx, package)?;
    rows.sort_by_key(|r| r.get("idx").map_or(0, |v| cint(v, 0)));
    Ok(rows
        .iter()
        .map(|r| Line {
            batch: text(r, "batch_no").to_string(),
            serial: text(r, "serial_no").to_string(),
            qty: number(r, "qty"),
            value: number(r, "stock_value_difference"),
        })
        .collect())
}

/// `is_valued_in_pool`: batch/serial yang nilainya mengikuti rate item, bukan rate-nya sendiri.
fn valued_in_pool(ctx: &mut Ctx<'_>, item: &Row, company: &str) -> Result<bool> {
    if flag(item, "has_serial_no") {
        return Ok(!flag(item, "use_serial_no_wise_valuation"));
    }
    if !flag(item, "has_batch_no") {
        return Ok(true);
    }
    let mut method = text(item, "valuation_method").to_string();
    if method.is_empty() {
        method = store::get(ctx.store, "Company", company)?
            .map(|c| text(&c, "valuation_method").to_string())
            .unwrap_or_default();
    }
    Ok(method == "Moving Average"
        && cint(
            &single::get_value(ctx, "Stock Settings", "do_not_use_batchwise_valuation")?,
            0,
        ) != 0)
}

fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let filters = &with_iso_dates(filters)?;
    let mut report = stock_balance::execute(ctx, filters)?;
    // `stock_balance::execute` sudah memastikan kedua tanggal terisi
    let from = filter(filters, "from_date").unwrap_or_default();
    let to = filter(filters, "to_date").unwrap_or_default();
    let precision = Precision::of(ctx);
    let round = |value: Decimal| precision.qty(float(value));

    let mut items: HashMap<String, Row> = HashMap::new();
    let mut vouchers = HashMap::new();
    let mut pairs: HashMap<(String, String), Pair> = HashMap::new();
    for entry in stock_balance::entries(ctx, filters, to)? {
        let code = text(&entry, "item_code").to_string();
        if !items.contains_key(&code) {
            let item = store::get(ctx.store, "Item", &code)?.unwrap_or_default();
            items.insert(code.clone(), item);
        }
        let tracked = items
            .get(&code)
            .is_some_and(|i| flag(i, "has_batch_no") || flag(i, "has_serial_no"));
        if !tracked {
            continue;
        }
        let opening = text(&entry, "posting_date") < from
            || stock_balance::is_opening(
                ctx,
                &mut vouchers,
                text(&entry, "voucher_type"),
                text(&entry, "voucher_no"),
                to,
            )?;
        let incoming_entry = number(&entry, "actual_qty") > Decimal::ZERO;
        let lines = lines_of(ctx, &entry)?;
        let pair = pairs
            .entry((code, text(&entry, "warehouse").to_string()))
            .or_default();
        for line in lines {
            let change = if incoming_entry { 1 } else { -1 };
            for serial in serial_nos(&line.serial) {
                pair.count(&line.batch, &serial, change);
            }
            if line.batch.is_empty() {
                continue;
            }
            let batch = pair.batches.entry(line.batch).or_default();
            if opening {
                batch.opening.qty += line.qty;
                batch.opening.value += line.value;
            } else {
                if round(line.qty) >= 0.0 {
                    batch.incoming.qty += line.qty;
                } else {
                    batch.outgoing.qty += line.qty.abs();
                }
                if round(line.value) >= 0.0 {
                    batch.incoming.value += line.value;
                } else {
                    batch.outgoing.value += line.value.abs();
                }
            }
            batch.balance.qty += line.qty;
            batch.balance.value += line.value;
        }
    }

    let include_zero = flag(filters, "include_zero_stock_items");
    let mut rows = Vec::new();
    for mut item_row in std::mem::take(&mut report.result) {
        let code = text(&item_row, "item_code").to_string();
        let key = (code.clone(), text(&item_row, "warehouse").to_string());
        let pair = pairs.remove(&key).unwrap_or_default();
        let item = items.get(&code).cloned().unwrap_or_default();
        let pooled = valued_in_pool(ctx, &item, text(&item_row, "company"))?;
        let rate = number(&item_row, "val_rate");
        let mut children = Vec::new();
        for (name, batch) in &pair.batches {
            let value = if pooled {
                batch.balance.qty * rate
            } else {
                batch.balance.value
            };
            let numbers = [
                ("opening_qty", batch.opening.qty),
                ("opening_val", batch.opening.value),
                ("in_qty", batch.incoming.qty),
                ("in_val", batch.incoming.value),
                ("out_qty", batch.outgoing.qty),
                ("out_val", batch.outgoing.value),
                ("bal_qty", batch.balance.qty),
                ("bal_val", value),
            ];
            if numbers.iter().all(|(_, v)| round(*v) == 0.0)
                || (!include_zero && round(batch.balance.qty) == 0.0 && round(value) == 0.0)
            {
                continue;
            }
            let mut row = Row::new();
            for field in [
                "item_code",
                "warehouse",
                "company",
                "item_name",
                "item_group",
                "stock_uom",
                "currency",
            ] {
                row.insert(field.into(), item_row.get(field).cloned().unwrap_or(Value::Null));
            }
            for (field, number) in numbers {
                row.insert(field.into(), json_number(decimal(round(number))));
            }
            let batch_rate = if batch.balance.qty.is_zero() {
                Decimal::ZERO
            } else {
                value / batch.balance.qty
            };
            row.insert("val_rate".into(), json_number(batch_rate.round_dp(9)));
            row.insert("batch_no".into(), Value::from(name.as_str()));
            row.insert(
                "serial_no".into(),
                Value::from(pair.in_stock(Some(name)).join("\n")),
            );
            row.insert("indent".into(), Value::from(1));
            children.push(row);
        }
        let names: Vec<&str> = children.iter().map(|r| text(r, "batch_no")).collect();
        let names = names.join("\n");
        item_row.insert("indent".into(), Value::from(0));
        item_row.insert("batch_no".into(), Value::from(names));
        item_row.insert("serial_no".into(), Value::from(pair.in_stock(None).join("\n")));
        rows.push(item_row);
        rows.append(&mut children);
    }

    if let Some(at) = report.columns.iter().position(|c| c.fieldname == "val_rate") {
        report
            .columns
            .insert(at + 1, column("batch_no", "Batch No", "Data", None, 120));
        report
            .columns
            .insert(at + 2, column("serial_no", "Serial No", "Data", None, 150));
    }
    add_number_labels(
        ctx,
        &mut report.columns,
        &mut rows,
        &[
            ("batch_no", "Batch", "batch_id", true),
            ("serial_no", "Serial No", "serial_no", true),
        ],
    )?;
    report.result = rows;
    Ok(report)
}
