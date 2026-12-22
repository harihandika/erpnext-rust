//! Stock Settings (STK-03-005). Port validasi `stock_settings.py`.
//!
//! Belum: penamaan Item lewat naming series, property setter barcode/presisi, pembersihan deskripsi HTML, cek
//! repost tertunda, dan cek reservasi stok terbuka.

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

impl Controller for StockSettings {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        for (key, value) in [
            ("item_naming_by", s(&self.item_naming_by).to_string()),
            ("item_group", s(&self.item_group).to_string()),
            ("stock_uom", s(&self.stock_uom).to_string()),
            (
                "allow_negative_stock",
                i32::from(self.allow_negative_stock).to_string(),
            ),
            (
                "use_serial_batch_fields",
                i32::from(self.use_serial_batch_fields).to_string(),
            ),
        ] {
            defaults::set_default(ctx, key, Some(&value), "__default")?; // `frappe.db.set_default`
        }
        let previous = document::previous(ctx, &*self)?;
        if let Some(previous) = &previous {
            let before = s(&previous.valuation_method);
            if !before.is_empty() && before != s(&self.valuation_method) && entries_using_default_method(ctx)?
            {
                return throw(
                    "Can't change the valuation method, as there are transactions against some items which do not have their own valuation method",
                );
            }
        }
        if !self.enable_stock_reservation {
            self.auto_reserve_stock = false;
        }
        let changed = |new: bool, old: Option<bool>| old != Some(new);
        if self.allow_negative_stock && self.enable_stock_reservation {
            if changed(
                self.allow_negative_stock,
                previous.as_ref().map(|p| p.allow_negative_stock),
            ) {
                return throw("As Stock Reservation is enabled, you can not enable Allow Negative Stock.");
            }
            return throw("As Allow Negative Stock is enabled, you can not enable Stock Reservation.");
        }
        Ok(())
    }
}
