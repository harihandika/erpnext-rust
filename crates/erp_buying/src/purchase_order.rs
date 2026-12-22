//! Purchase Order (BUY, sebagian): order pembelian yang diterima Purchase Receipt dan ditagih Purchase Invoice.
//! Port bagian inti `buying/doctype/purchase_order/purchase_order.py`.
//!
//! Belum: Supplier Quotation / Material Request, `ordered_qty` di Bin, subkontrak, drop ship, blanket order,
//! payment schedule, tutup/tahan order, dan pengisian harga otomatis.

use erp_transactions::apply::calculate_value;
use erp_transactions::order_links::refresh;
use erp_transactions::uom::conversion_factor;
use frappe_core::document::Controller;
use frappe_core::format::money_in_words;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::{Ctx, Error, Result};
use frappe_core::{single, store};

use crate::PurchaseOrder;

fn set(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

impl Controller for PurchaseOrder {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &["GL Entry", "Stock Ledger Entry", "Payment Ledger Entry"]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(company_name) = set(&self.company).map(str::to_string) else {
            return throw("Company is required");
        };
        let company = store::get(ctx.store, "Company", &company_name)?
            .ok_or_else(|| Error::not_found("Company", &company_name))?;
        let company_currency = company
            .get("default_currency")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if set(&self.supplier).is_none() {
            return throw("Supplier is required");
        }
        if self.items.is_empty() {
            return throw("Items table cannot be empty");
        }
        if self.transaction_date.is_none() {
            self.transaction_date = Some(ctx.now().date());
        }
        if set(&self.currency).is_none() {
            self.currency = Some(company_currency.clone());
        }
        // price list bawaan; harga dari price list belum diisi otomatis
        if set(&self.buying_price_list).is_none() && ctx.registry.has("Buying Settings") {
            let list = single::get_value(ctx, "Buying Settings", "buying_price_list")?;
            self.buying_price_list = list.as_str().filter(|v| !v.is_empty()).map(str::to_string);
        }
        if set(&self.price_list_currency).is_none() {
            self.price_list_currency.clone_from(&self.currency);
        }
        if self.plc_conversion_rate.is_zero() {
            self.plc_conversion_rate = 1.into();
        }
        if set(&self.currency) == Some(company_currency.as_str()) {
            self.conversion_rate = 1.into();
        } else if self.conversion_rate.is_zero() {
            return throw("Conversion Rate is required");
        }
        if self.schedule_date.is_none() {
            self.schedule_date = self.items.iter().filter_map(|i| i.schedule_date).min();
        }
        for (i, item) in self.items.iter_mut().enumerate() {
            let idx = i + 1;
            let code = set(&item.item_code).unwrap_or("").to_string();
            let Some(row) = store::get(ctx.store, "Item", &code)? else {
                return throw(format!("Row #{idx}: Item {code} not found."));
            };
            let field = |k: &str| row.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
            if set(&item.item_name).is_none() {
                item.item_name = field("item_name").map(str::to_string);
            }
            item.stock_uom = field("stock_uom").map(str::to_string);
            if set(&item.uom).is_none() {
                item.uom.clone_from(&item.stock_uom);
            }
            item.conversion_factor = conversion_factor(
                ctx,
                &code,
                item.uom.as_deref().unwrap_or(""),
                item.stock_uom.as_deref().unwrap_or(""),
            )?;
            if item.qty <= 0.into() {
                return throw(format!("Row #{idx}: Quantity must be positive"));
            }
            item.stock_qty = item.qty * item.conversion_factor;
            if item.schedule_date.is_none() {
                item.schedule_date = self.schedule_date;
            }
            let Some(required) = item.schedule_date else {
                return throw("Please enter Required By date");
            };
            if self.transaction_date.is_some_and(|t| t > required) {
                return throw(format!(
                    "Row #{idx}: Required By Date cannot be before Transaction Date"
                ));
            }
        }
        let mut doc = serde_json::to_value(&*self)?;
        calculate_value(ctx, "Purchase Order", &company_currency, &mut doc)?;
        *self = serde_json::from_value(doc)?;
        let shown = if self.rounded_total.is_zero() {
            self.grand_total
        } else {
            self.rounded_total
        };
        self.in_words = Some(money_in_words(ctx, shown, self.currency.as_deref())?);
        if !self.base.docstatus.as_i64().eq(&1) {
            self.status = Some("Draft".into());
        }
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        refresh(ctx, "Purchase Order", &self.base.name)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if set(&self.status) == Some("Closed") {
            return throw("Closed order cannot be cancelled. Unclose to cancel.");
        }
        store::set_value(
            ctx.store,
            "Purchase Order",
            &self.base.name,
            &[("status", Value::from("Cancelled"))],
        )
    }
}
