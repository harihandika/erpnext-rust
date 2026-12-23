//! Stock Settings (STK-03-005). Port validasi `stock_settings.py`.
//!
//! Belum: property setter (penamaan Item lewat naming series, field barcode, presisi faktor konversi), pembersihan
//! deskripsi HTML semua Item, dan pesan `msgprint`.

use frappe_core::document::{self, Controller};
use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Error, Result, defaults};

use crate::{StockLedgerEntry, StockSettings};
use frappe_core::meta::DocTypeInfo;

fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

/// Ada entri stok untuk item yang tidak punya metode valuasi sendiri.
fn entries_using_default_method(ctx: &mut Ctx<'_>) -> Result<bool> {
    let entries = ctx
        .store
        .find(StockLedgerEntry::DOCTYPE, &[("is_cancelled", Value::from(0))])?;
    for entry in entries {
        let Some(code) = entry.get("item_code").and_then(Value::as_str) else {
            continue;
        };
        let items = ctx.store.find("Item", &[("name", Value::from(code))])?;
        let own = items
            .first()
            .and_then(|i| i.get("valuation_method"))
            .and_then(Value::as_str)
            .is_some_and(|m| !m.is_empty());
        if !own {
            return Ok(true);
        }
    }
    Ok(false)
}

fn exists(ctx: &mut Ctx<'_>, doctype: &str, filters: &[(&str, Value)]) -> Result<bool> {
    Ok(ctx.registry.has(doctype) && !ctx.store.find(doctype, filters)?.is_empty())
}

fn bold(text: &str) -> String {
    format!("<strong>{text}</strong>")
}

/// `has_open_stock_reservation`.
fn has_open_stock_reservation(ctx: &mut Ctx<'_>) -> Result<bool> {
    const DOCTYPE: &str = "Stock Reservation Entry";
    if !ctx.registry.has(DOCTYPE) {
        return Ok(false);
    }
    let qty = |r: &frappe_core::Row, k: &str| frappe_core::num::flt(r.get(k).unwrap_or(&Value::Null));
    Ok(ctx
        .store
        .find(DOCTYPE, &[("docstatus", Value::from(1))])?
        .iter()
        .any(|r| {
            qty(r, "reserved_qty")
                - qty(r, "delivered_qty")
                - qty(r, "transferred_qty")
                - qty(r, "consumed_qty")
                > frappe_core::meta::rust_decimal::Decimal::ZERO
        }))
}

/// `check_pending_reposting`: ada Repost Item Valuation antre/berjalan sampai `posting_date`.
pub fn check_pending_reposting(ctx: &mut Ctx<'_>, posting_date: &str, company: Option<&str>) -> Result<()> {
    const DOCTYPE: &str = "Repost Item Valuation";
    let mut filters = vec![("docstatus", Value::from(1))];
    if let Some(company) = company {
        filters.push(("company", Value::from(company)));
    }
    let pending = ctx.store.find(DOCTYPE, &filters)?.iter().any(|r| {
        let status = r.get("status").and_then(Value::as_str).unwrap_or("");
        let date = r.get("posting_date").and_then(Value::as_str).unwrap_or("");
        matches!(status, "Queued" | "In Progress") && !date.is_empty() && date <= posting_date
    });
    if pending {
        return Err(Error::validation_kind(
            "PendingRepostingError",
            "Stock/Accounts can not be frozen as processing of backdated entries is going on. Please try again later.",
        ));
    }
    Ok(())
}

impl Controller for StockSettings {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let flag = |v: bool| i32::from(v).to_string();
        for (key, value) in [
            ("item_naming_by", s(&self.item_naming_by).to_string()),
            ("item_group", s(&self.item_group).to_string()),
            ("stock_uom", s(&self.stock_uom).to_string()),
            ("allow_negative_stock", flag(self.allow_negative_stock)),
            ("use_serial_batch_fields", flag(self.use_serial_batch_fields)),
            (
                "enable_serial_and_batch_no_for_item",
                flag(self.enable_serial_and_batch_no_for_item),
            ),
            (
                "set_serial_and_batch_bundle_naming_based_on_naming_series",
                flag(self.set_serial_and_batch_bundle_naming_based_on_naming_series),
            ),
        ] {
            defaults::set_default(ctx, key, Some(&value), "__default")?; // `frappe.db.set_default`
        }
        let previous = document::previous(ctx, &*self)?;
        // validate_serial_and_batch_no_settings
        if let Some(previous) = &previous {
            if previous.enable_serial_and_batch_no_for_item && !self.enable_serial_and_batch_no_for_item {
                if exists(ctx, "Serial and Batch Bundle", &[("docstatus", Value::from(1))])? {
                    return throw(
                        "Cannot disable Serial and Batch No for Item, as there are existing records for serial / batch.",
                    );
                }
                if exists(ctx, "Item", &[("has_serial_no", Value::from(1))])?
                    || exists(ctx, "Item", &[("has_batch_no", Value::from(1))])?
                {
                    return throw(
                        "Cannot disable Serial and Batch No for Item, as there are items with serial / batch enabled.",
                    );
                }
            }
        }
        // cant_change_valuation_method
        if let Some(previous) = &previous {
            let before = s(&previous.valuation_method);
            if !before.is_empty() && before != s(&self.valuation_method) && entries_using_default_method(ctx)?
            {
                return throw(
                    "Can't change the valuation method, as there are transactions against some items which do not have their own valuation method",
                );
            }
        }
        // validate_pending_reposts
        if let Some(date) = self.stock_frozen_upto {
            check_pending_reposting(ctx, &date.format("%Y-%m-%d").to_string(), None)?;
        }
        // validate_stock_reservation
        if !self.enable_stock_reservation {
            self.auto_reserve_stock = false;
        }
        let changed = |new: bool, old: Option<bool>| old != Some(new);
        if changed(
            self.allow_negative_stock,
            previous.as_ref().map(|p| p.allow_negative_stock),
        ) && self.allow_negative_stock
            && self.enable_stock_reservation
        {
            return throw(format!(
                "As {} is enabled, you can not enable {}.",
                bold("Stock Reservation"),
                bold("Allow Negative Stock")
            ));
        }
        if changed(
            self.enable_stock_reservation,
            previous.as_ref().map(|p| p.enable_stock_reservation),
        ) {
            if self.enable_stock_reservation {
                if self.allow_negative_stock {
                    return throw(format!(
                        "As {} is enabled, you can not enable {}.",
                        bold("Allow Negative Stock"),
                        bold("Stock Reservation")
                    ));
                }
            } else if has_open_stock_reservation(ctx)? {
                return throw(format!(
                    "As there is reserved stock, you cannot disable {}.",
                    bold("Stock Reservation")
                ));
            }
        }
        // validate_do_not_use_batchwise_valuation
        if let Some(previous) = &previous {
            if previous.do_not_use_batchwise_valuation
                && !self.do_not_use_batchwise_valuation
                && exists(ctx, "Serial and Batch Bundle", &[("docstatus", Value::from(1))])?
            {
                return throw(format!(
                    "Cannot disable {} as it may lead to incorrect stock valuation.",
                    bold("Do Not Use Batchwise Valuation")
                ));
            }
        }
        Ok(())
    }
}
