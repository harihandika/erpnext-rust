//! Master Putaway Rule (STK-02-013). Port `stock/doctype/putaway_rule/putaway_rule.py`: validasi,
//! `apply_putaway_rule` (pembagian baris Purchase Receipt/Stock Entry ke gudang menurut aturan; inti [`allocate`]
//! dibandingkan dengan Python oleh `tools/golden/putaway.py`), dan `validate_putaway_capacity`.
//!
//! Belum: pembagian Serial and Batch Bundle ke baris hasil pembagian (baris ber-bundle tanpa `serial_no`/`batch_no`
//! ditolak).

use std::collections::HashMap;

use frappe_core::document::Controller;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::ToPrimitive;
use frappe_core::meta::serde_json::{Number, Value};
use frappe_core::num::cint;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

use crate::batch::serial_nos;
use crate::item::item_conversion_factor;
use crate::ledger::balance_at;
use crate::{Item, PutawayRule, Warehouse};

fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn flag(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(|v| cint(v, 0) != 0)
}

fn bold(text: &str) -> String {
    format!("<strong>{text}</strong>")
}

/// `str(float)` Python: bilangan bulat tetap memakai `.0`.
pub fn py_float(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e16 {
        format!("{value:.1}")
    } else {
        format!("{value}")
    }
}

/// `_get_stock_balance(item_code, warehouse, nowdate())`: saldo sampai saat ini (`nowtime()`).
fn stock_balance_today(ctx: &mut Ctx<'_>, item_code: &str, warehouse: &str) -> Result<f64> {
    let now = ctx.now();
    Ok(balance_at(ctx, item_code, warehouse, now)?.qty)
}

/// `get_available_putaway_capacity`: sisa kapasitas aturan (tidak negatif).
pub fn available_capacity(ctx: &mut Ctx<'_>, rule: &str) -> Result<f64> {
    let row = store::get(ctx.store, PutawayRule::DOCTYPE, rule)?
        .ok_or_else(|| Error::not_found(PutawayRule::DOCTYPE, rule))?;
    let capacity = frappe_core::num::flt(row.get("stock_capacity").unwrap_or(&Value::Null))
        .to_f64()
        .unwrap_or(0.0);
    let balance = stock_balance_today(ctx, text(&row, "item_code"), text(&row, "warehouse"))?;
    Ok((capacity - balance).max(0.0))
}

/// Aturan satu item beserta sisa kapasitasnya (stock UOM).
#[derive(Debug, Clone)]
pub struct Rule {
    /// Nama Putaway Rule.
    pub name: String,
    /// Gudang tujuan.
    pub warehouse: String,
    /// Sisa kapasitas.
    pub free_space: f64,
    /// Prioritas (kecil lebih dulu).
    pub priority: i64,
}

/// Baris dokumen yang akan dibagi.
#[derive(Debug, Clone, Default)]
pub struct Line {
    /// Item.
    pub item_code: String,
    /// Qty dalam UOM baris.
    pub qty: f64,
    /// Faktor ke stock UOM.
    pub conversion_factor: f64,
    /// UOM baris harus bilangan bulat.
    pub whole_number_uom: bool,
    /// `s_warehouse` (Stock Entry).
    pub source: String,
    /// `warehouse` (Purchase Receipt).
    pub warehouse: String,
    /// `t_warehouse` (Stock Entry).
    pub target: String,
    /// Nomor seri baris.
    pub serial_nos: Vec<String>,
}

/// Satu baris hasil pembagian.
#[derive(Debug, Clone, PartialEq)]
pub struct Allocation {
    /// Indeks baris asal.
    pub line: usize,
    /// Qty dalam UOM baris.
    pub qty: f64,
    /// Gudang tujuan.
    pub warehouse: String,
    /// Putaway Rule yang dipakai (kosong bila tidak ada).
    pub rule: String,
    /// Nomor seri bagian baris ini; `None` berarti isian baris asal dipertahankan.
    pub serial_nos: Option<Vec<String>>,
    /// Bagian pertama mempertahankan qty ditolak.
    pub keep_rejected: bool,
}

/// Hasil pembagian.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    /// Baris baru, berurutan.
    pub rows: Vec<Allocation>,
    /// (item, qty) yang tidak tertampung.
    pub unassigned: Vec<(String, f64)>,
}

/// `get_serial_nos_to_allocate`: ambil bagian depan daftar sebanyak qty stok baris.
fn take_serials(serials: &mut Vec<String>, stock_qty: f64) -> Option<Vec<String>> {
    if serials.is_empty() {
        return None;
    }
    // `cint`: dipotong ke bawah, tidak negatif
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let count = (stock_qty.max(0.0).trunc() as usize).min(serials.len());
    Some(serials.drain(..count).collect())
}

/// Inti `_apply_putaway_rule`. `rules` urut prioritas lalu kapasitas terbesar; sisa kapasitasnya dikurangi.
pub fn allocate(lines: &[Line], rules: &mut HashMap<String, Vec<Rule>>) -> Plan {
    let mut plan = Plan::default();
    for (index, line) in lines.iter().enumerate() {
        let mut serials = line.serial_nos.clone();
        let conversion = if line.conversion_factor == 0.0 {
            1.0
        } else {
            line.conversion_factor
        };
        let mut pending = line.qty;
        let mut pending_stock = pending * conversion;
        let mut add = |plan: &mut Plan, qty: f64, warehouse: &str, rule: &str, keep_rejected: bool| {
            plan.rows.push(Allocation {
                line: index,
                qty,
                warehouse: warehouse.to_string(),
                rule: rule.to_string(),
                serial_nos: take_serials(&mut serials, qty * conversion),
                keep_rejected,
            });
        };
        if pending == 0.0 || line.item_code.is_empty() {
            let warehouse = if line.source.is_empty() {
                &line.warehouse
            } else {
                &line.source
            };
            add(&mut plan, pending, warehouse, "", true);
            continue;
        }
        let empty = Vec::new();
        let item_rules = rules.get(&line.item_code).unwrap_or(&empty);
        let mut order: Vec<usize> = (0..item_rules.len())
            .filter(|i| item_rules[*i].warehouse != line.source)
            .collect();
        let has_rules = !order.is_empty();
        order.retain(|i| item_rules[*i].free_space > 0.0);
        order.sort_by(|a, b| {
            let (a, b) = (&item_rules[*a], &item_rules[*b]);
            a.priority
                .cmp(&b.priority)
                .then(b.free_space.total_cmp(&a.free_space))
        });
        if order.is_empty() {
            let warehouse = if !line.target.is_empty() {
                &line.target
            } else if !line.source.is_empty() {
                &line.source
            } else {
                &line.warehouse
            };
            if has_rules {
                plan.unassigned.push((line.item_code.clone(), pending));
            } else {
                add(&mut plan, pending, warehouse, "", true);
            }
            continue;
        }
        let mut keep_rejected = true;
        if let Some(item_rules) = rules.get_mut(&line.item_code) {
            for i in order {
                let rule = &mut item_rules[i];
                if !(pending_stock > 0.0 && rule.free_space != 0.0) {
                    continue;
                }
                let mut stock_qty = if pending_stock >= rule.free_space {
                    rule.free_space
                } else {
                    pending_stock
                };
                let mut qty = stock_qty / conversion;
                if line.whole_number_uom {
                    qty = qty.floor();
                    stock_qty = qty * conversion;
                }
                if qty == 0.0 {
                    continue;
                }
                add(&mut plan, qty, &rule.warehouse, &rule.name, keep_rejected);
                keep_rejected = false;
                pending_stock -= stock_qty;
                pending -= qty;
                rule.free_space -= stock_qty;
                if pending_stock <= 0.0 {
                    break;
                }
            }
        }
        if pending_stock > 0.0 {
            plan.unassigned.push((line.item_code.clone(), pending));
        }
    }
    plan
}

fn amount(row: &Row, key: &str) -> f64 {
    frappe_core::num::flt(row.get(key).unwrap_or(&Value::Null))
        .to_f64()
        .unwrap_or(0.0)
}

fn json(value: f64) -> Value {
    Number::from_f64(value).map_or(Value::from(0), Value::Number)
}

/// Aturan aktif setiap item milik company, urut prioritas lalu kapasitas, dengan sisa kapasitas hari ini.
fn rules_of(ctx: &mut Ctx<'_>, items: &[String], company: &str) -> Result<HashMap<String, Vec<Rule>>> {
    let mut out = HashMap::new();
    for item_code in items {
        if out.contains_key(item_code) {
            continue;
        }
        let filters = [
            ("item_code", Value::from(item_code.as_str())),
            ("company", Value::from(company)),
        ];
        let mut rows = ctx.store.find(PutawayRule::DOCTYPE, &filters)?;
        rows.retain(|r| !flag(r, "disable"));
        rows.sort_by(|a, b| {
            amount(a, "priority")
                .total_cmp(&amount(b, "priority"))
                .then(amount(b, "capacity").total_cmp(&amount(a, "capacity")))
        });
        let mut rules = Vec::new();
        for row in rows {
            let balance = stock_balance_today(ctx, item_code, text(&row, "warehouse"))?;
            rules.push(Rule {
                name: text(&row, "name").to_string(),
                warehouse: text(&row, "warehouse").to_string(),
                free_space: (amount(&row, "stock_capacity") - balance).max(0.0),
                priority: row.get("priority").map_or(1, |v| cint(v, 1)),
            });
        }
        out.insert(item_code.clone(), rules);
    }
    Ok(out)
}

/// Hasil [`apply_putaway_rule`]: baris baru (atau `None` bila tidak ada yang berubah) dan (item, qty) yang tidak
/// tertampung.
pub type Applied = (Option<Vec<Row>>, Vec<(String, f64)>);

/// `apply_putaway_rule`: bagi baris menurut kapasitas Putaway Rule.
/// `doctype` adalah `Purchase Receipt` atau `Stock Entry`; `items` baris dokumen.
pub fn apply_putaway_rule(ctx: &mut Ctx<'_>, doctype: &str, items: &[Row], company: &str) -> Result<Applied> {
    if !matches!(doctype, "Purchase Receipt" | "Stock Entry") {
        return Err(Error::validation(
            "Putaway Rule cannot be applied to this document",
        ));
    }
    let stock_entry = doctype == "Stock Entry";
    let mut lines = Vec::new();
    for item in items {
        let item_code = text(item, "item_code").to_string();
        let uom = text(item, "uom").to_string();
        let mut conversion = amount(item, "conversion_factor");
        if conversion == 0.0 && !uom.is_empty() && !item_code.is_empty() {
            conversion = item_conversion_factor(ctx, &item_code, &uom)?
                .and_then(|f| f.to_f64())
                .unwrap_or(0.0);
        }
        let whole = store::get(ctx.store, "UOM", &uom)?.is_some_and(|u| flag(&u, "must_be_whole_number"));
        lines.push(Line {
            item_code,
            qty: amount(item, "qty"),
            conversion_factor: if conversion == 0.0 { 1.0 } else { conversion },
            whole_number_uom: whole,
            source: text(item, "s_warehouse").to_string(),
            warehouse: text(item, "warehouse").to_string(),
            target: text(item, "t_warehouse").to_string(),
            serial_nos: serial_nos(text(item, "serial_no")),
        });
    }
    let codes: Vec<String> = lines
        .iter()
        .filter(|l| !l.item_code.is_empty() && l.qty != 0.0)
        .map(|l| l.item_code.clone())
        .collect();
    let mut rules = rules_of(ctx, &codes, company)?;
    let plan = allocate(&lines, &mut rules);
    let mut rows = Vec::new();
    for (i, allocation) in plan.rows.iter().enumerate() {
        let line = &lines[allocation.line];
        let mut row = items[allocation.line].clone();
        row.remove("name");
        row.insert("idx".into(), Value::from(i + 1));
        row.insert("qty".into(), json(allocation.qty));
        row.insert("conversion_factor".into(), json(line.conversion_factor));
        let stock_qty = allocation.qty * line.conversion_factor;
        if stock_entry {
            row.insert("t_warehouse".into(), Value::from(allocation.warehouse.as_str()));
            row.insert("transfer_qty".into(), json(stock_qty));
        } else {
            row.insert("stock_qty".into(), json(stock_qty));
            row.insert("warehouse".into(), Value::from(allocation.warehouse.as_str()));
            if !allocation.keep_rejected {
                row.insert("rejected_qty".into(), json(0.0));
                row.insert("rejected_serial_and_batch_bundle".into(), Value::from(""));
            }
            let rejected = amount(&row, "rejected_qty");
            row.insert("received_qty".into(), json(allocation.qty + rejected));
        }
        if !allocation.rule.is_empty() {
            row.insert("putaway_rule".into(), Value::from(allocation.rule.as_str()));
        }
        if let Some(serials) = &allocation.serial_nos {
            row.insert("serial_no".into(), Value::from(serials.join("\n")));
        }
        let source = &items[allocation.line];
        if flag(source, "use_serial_batch_fields")
            || !text(source, "serial_no").is_empty()
            || !text(source, "batch_no").is_empty()
        {
            row.insert("serial_and_batch_bundle".into(), Value::from(""));
        } else if !text(source, "serial_and_batch_bundle").is_empty() {
            return Err(Error::validation(
                "Splitting a Serial and Batch Bundle by Putaway Rule is not supported yet",
            ));
        }
        rows.push(row);
    }
    let changed = !rows.is_empty() && rows_changed(items, &rows, stock_entry);
    Ok((changed.then_some(rows), plan.unassigned))
}

/// `_items_changed`.
fn rows_changed(old: &[Row], new: &[Row], stock_entry: bool) -> bool {
    if old.len() != new.len() {
        return true;
    }
    let (warehouse, qty) = if stock_entry {
        ("t_warehouse", ["transfer_qty", "transfer_qty"])
    } else {
        ("warehouse", ["stock_qty", "received_qty"])
    };
    let key = |r: &Row| {
        (
            text(r, "item_code").to_string(),
            text(r, warehouse).to_string(),
            qty.map(|q| amount(r, q)),
            text(r, "serial_no").to_string(),
        )
    };
    let sorted = |rows: &[Row]| {
        let mut keys: Vec<_> = rows.iter().map(&key).collect();
        keys.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2[0].total_cmp(&b.2[0]))
                .then_with(|| a.2[1].total_cmp(&b.2[1]))
                .then_with(|| a.3.cmp(&b.3))
        });
        keys
    };
    sorted(old) != sorted(new)
}

/// `validate_putaway_capacity`: qty yang diterima ke gudang beraturan tidak boleh melebihi sisa kapasitasnya.
pub fn validate_putaway_capacity(ctx: &mut Ctx<'_>, doctype: &str, items: &[Row]) -> Result<()> {
    if ctx.store.find(PutawayRule::DOCTYPE, &[])?.is_empty() {
        return Ok(());
    }
    let warehouse_field = if doctype == "Stock Entry" {
        "t_warehouse"
    } else {
        "warehouse"
    };
    // (aturan, item, gudang, kapasitas, qty masuk), urut kemunculan
    let mut totals: Vec<(String, String, String, f64, f64)> = Vec::new();
    for item in items {
        let (item_code, warehouse) = (text(item, "item_code"), text(item, warehouse_field));
        if item_code.is_empty() || warehouse.is_empty() {
            continue;
        }
        let filters = [
            ("item_code", Value::from(item_code)),
            ("warehouse", Value::from(warehouse)),
        ];
        let Some(rule) = ctx.store.find(PutawayRule::DOCTYPE, &filters)?.into_iter().next() else {
            continue;
        };
        if flag(&rule, "disable") {
            continue;
        }
        let qty = match doctype {
            "Stock Reconciliation" => amount(item, "qty"),
            "Stock Entry" => amount(item, "transfer_qty"),
            _ => amount(item, "stock_qty"),
        };
        let name = text(&rule, "name").to_string();
        if let Some(total) = totals.iter_mut().find(|t| t.0 == name) {
            total.4 += qty;
            continue;
        }
        let capacity = if doctype == "Stock Reconciliation" {
            amount(&rule, "stock_capacity")
        } else {
            available_capacity(ctx, &name)?
        };
        totals.push((name, item_code.to_string(), warehouse.to_string(), capacity, qty));
    }
    for (name, item_code, warehouse, capacity, qty) in totals {
        if qty > capacity {
            return Err(Error::validation(format!(
                "{} qty of Item {} is being received into Warehouse {} with capacity {}.<br><br>Please adjust the qty or edit {name} to proceed.",
                bold(&py_float(qty)),
                bold(&item_code),
                bold(&warehouse),
                bold(&py_float(capacity))
            )));
        }
    }
    Ok(())
}

impl Controller for PutawayRule {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let (item_code, warehouse) = (s(&self.item_code).to_string(), s(&self.warehouse).to_string());
        // validate_duplicate_rule
        let filters = [
            ("item_code", Value::from(item_code.as_str())),
            ("warehouse", Value::from(warehouse.as_str())),
        ];
        let duplicate = ctx
            .store
            .find(PutawayRule::DOCTYPE, &filters)?
            .iter()
            .any(|r| text(r, "name") != self.base.name);
        if duplicate {
            return Err(Error::validation(format!(
                "Putaway Rule already exists for Item {} in Warehouse {}.",
                bold(&item_code),
                bold(&warehouse)
            )));
        }
        // validate_warehouse_and_company
        let row = store::get(ctx.store, Warehouse::DOCTYPE, &warehouse)?.unwrap_or_default();
        if (flag(&row, "is_group") || flag(&row, "disabled")) && !self.disable {
            return Err(Error::validation(format!(
                "Warehouse {} must be an enabled warehouse that is not a group.",
                bold(&warehouse)
            )));
        }
        let item = store::get(ctx.store, Item::DOCTYPE, &item_code)?.unwrap_or_default();
        if !self.disable && !flag(&item, "is_stock_item") {
            return Err(Error::validation(format!(
                "Item {} is not a stock item.",
                bold(&item_code)
            )));
        }
        if text(&row, "company") != s(&self.company) {
            return Err(Error::validation(format!(
                "Warehouse {} does not belong to Company {}.",
                bold(&warehouse),
                bold(s(&self.company))
            )));
        }
        // set_stock_capacity
        let stock_uom = text(&item, "stock_uom").to_string();
        self.stock_uom = Some(stock_uom.clone()).filter(|u| !u.is_empty());
        if s(&self.uom).is_empty() {
            self.uom = self.stock_uom.clone();
        }
        let factor = item_conversion_factor(ctx, &item_code, s(&self.uom))?
            .filter(|f| !f.is_zero())
            .unwrap_or(Decimal::ONE);
        self.conversion_factor = factor;
        self.stock_capacity = factor * self.capacity;
        // validate_capacity
        let balance = stock_balance_today(ctx, &item_code, &warehouse)?;
        if self.stock_capacity.to_f64().unwrap_or(0.0) < balance {
            return Err(Error::validation(format!(
                "Warehouse Capacity for Item '{item_code}' must be greater than the existing stock level of {} {stock_uom}.",
                bold(&py_float(balance))
            )));
        }
        if self.capacity.is_zero() {
            return Err(Error::validation("Capacity must be greater than 0"));
        }
        // validate_priority
        if self.priority < 1 {
            return Err(Error::validation("Priority cannot be less than 1."));
        }
        Ok(())
    }
}
