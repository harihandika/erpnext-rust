//! Sales Order (SEL, sebagian): order penjualan yang dipenuhi Delivery Note dan ditagih Sales Invoice.
//! Port bagian inti `selling/doctype/sales_order/sales_order.py`.
//!
//! Belum: Quotation, reservasi stok, `reserved_qty` di Bin, batas kredit, delivery schedule, drop ship,
//! subkontrak, blanket order, payment schedule, tutup/tahan order, dan pengisian harga otomatis.

use erp_transactions::apply::calculate_value;
use erp_transactions::order_links::refresh;
use erp_transactions::uom::conversion_factor;
use frappe_core::document::Controller;
use frappe_core::format::money_in_words;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::{Ctx, Error, Result};
use frappe_core::{single, store};

use crate::SalesOrder;

fn set(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

impl Controller for SalesOrder {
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
        if set(&self.customer).is_none() {
            return throw("Customer is required");
        }
        if self.items.is_empty() {
            return throw("Items table cannot be empty");
        }
        if set(&self.order_type).is_none() {
            self.order_type = Some("Sales".into());
        }
        if self.transaction_date.is_none() {
            self.transaction_date = Some(ctx.now().date());
        }
        if set(&self.currency).is_none() {
            self.currency = Some(company_currency.clone());
        }
        // price list bawaan; harga dari price list belum diisi otomatis
        if set(&self.selling_price_list).is_none() && ctx.registry.has("Selling Settings") {
            let list = single::get_value(ctx, "Selling Settings", "selling_price_list")?;
            self.selling_price_list = list.as_str().filter(|v| !v.is_empty()).map(str::to_string);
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
        // validate_delivery_date
        if set(&self.order_type) == Some("Sales") && !self.skip_delivery_note {
            if let Some(latest) = self.items.iter().filter_map(|i| i.delivery_date).max() {
                self.delivery_date = Some(latest);
            }
            let Some(date) = self.delivery_date else {
                return throw("Please enter Delivery Date");
            };
            for item in &mut self.items {
                let delivery = *item.delivery_date.get_or_insert(date);
                if self.transaction_date.is_some_and(|t| t > delivery) {
                    return throw("Expected Delivery Date should be after Sales Order Date");
                }
            }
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
        }
        let mut doc = serde_json::to_value(&*self)?;
        calculate_value(ctx, "Sales Order", &company_currency, &mut doc)?;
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
        refresh(ctx, "Sales Order", &self.base.name)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if set(&self.status) == Some("Closed") {
            return throw("Closed order cannot be cancelled. Unclose to cancel.");
        }
        // `check_nextdoc_docstatus`: invoice draft harus dihapus dulu
        if ctx.registry.has("Sales Invoice Item") {
            let filters = [
                ("sales_order", Value::from(self.base.name.as_str())),
                ("docstatus", Value::from(0)),
            ];
            if let Some(row) = ctx.store.find("Sales Invoice Item", &filters)?.first() {
                return throw(format!(
                    "Sales Invoice {} must be deleted before cancelling this Sales Order",
                    row.get("parent").and_then(Value::as_str).unwrap_or("")
                ));
            }
        }
        store::set_value(
            ctx.store,
            "Sales Order",
            &self.base.name,
            &[("status", Value::from("Cancelled"))],
        )
    }
}
