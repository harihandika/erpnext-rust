//! Master Putaway Rule (STK-02-013). Port validasi `stock/doctype/putaway_rule/putaway_rule.py`.
//!
//! Belum: `apply_putaway_rule` (pembagian baris Purchase Receipt/Stock Entry ke gudang menurut aturan), yang dipakai
//! dokumen transaksi.

use frappe_core::document::Controller;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::ToPrimitive;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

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
