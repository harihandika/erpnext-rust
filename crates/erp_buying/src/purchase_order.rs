//! Purchase Order (BUY, sebagian): order pembelian yang diterima Purchase Receipt dan ditagih Purchase Invoice.
//! Port bagian inti `buying/doctype/purchase_order/purchase_order.py`.
//!
//! Validasi memakai mesin transaksi bersama (`erp_transactions`): `set_missing_values` (nilai bawaan Supplier,
//! kurs price list, harga dan nilai baris dari `get_item_details`), pajak dan total, `AccountsController.validate`
//! (price list, supplier ditahan, tahun buku, jadwal pembayaran, pihak, Pricing Rule transaksi), dan item
//! pembelian. Saat submit, anggaran diperiksa (`BudgetValidation`).
//!
//! Belum: Supplier Quotation / Material Request, `ordered_qty` di Bin, subkontrak, drop ship, blanket order,
//! tutup/tahan order, dan pengendali anggaran lama (`use_legacy_budget_controller`, ditolak bila ada anggaran).

use erp_transactions::apply::calculate_value;
use erp_transactions::order_links::refresh;
use erp_transactions::set_missing::{clear_unset_prices, set_missing_values};
use erp_transactions::uom::conversion_factor;
use erp_transactions::value::{record, setting_flag, through_json};
use erp_transactions::{accounts_controller, budget_controller, selling_controller};
use frappe_core::document::Controller;
use frappe_core::format::money_in_words;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::{Ctx, Error, Result};
use frappe_core::{single, store};

use crate::PurchaseOrder;

const DOCTYPE: &str = "Purchase Order";

fn set(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

/// `validate_budget`: anggaran yang berlaku untuk Purchase Order (`BudgetValidation`). Pengendali anggaran lama
/// belum diport, jadi bila Accounts Settings memilihnya dan company punya anggaran, submit ditolak.
fn validate_budget(ctx: &mut Ctx<'_>, order: &PurchaseOrder) -> Result<()> {
    if setting_flag(ctx, "Accounts Settings", "use_legacy_budget_controller")? {
        if !ctx.registry.has("Budget") {
            return Ok(());
        }
        let filters = [
            ("company", Value::from(set(&order.company).unwrap_or(""))),
            ("docstatus", Value::from(1)),
        ];
        if ctx.store.find("Budget", &filters)?.is_empty() {
            return Ok(());
        }
        return throw("Use Legacy Budget Controller (Accounts Settings) is not supported yet");
    }
    budget_controller::validate_document(ctx, DOCTYPE, &serde_json::to_value(order)?)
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
        let Some(supplier) = set(&self.supplier).map(str::to_string) else {
            return throw("Supplier is required");
        };
        if self.items.is_empty() {
            return throw("Items table cannot be empty");
        }
        if self.transaction_date.is_none() {
            self.transaction_date = Some(ctx.now().date());
        }
        // `set_missing_values`: kurs price list, alamat, kontak, price list, termin, dan pajak dari Supplier, lalu
        // harga dan nilai baris dari `get_item_details`
        if record(ctx, "Supplier", &supplier)?.is_some() {
            let messages = through_json(self, |doc| {
                clear_unset_prices(doc);
                set_missing_values(ctx, DOCTYPE, doc, true)
            })?;
            for message in messages {
                ctx.msgprint(message);
            }
        }
        if set(&self.currency).is_none() {
            self.currency = Some(company_currency.clone());
        }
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
        // `calculate_taxes_and_totals`, sisa `AccountsController.validate`, lalu `BuyingController.validate_items`
        through_json(self, |doc| {
            calculate_value(ctx, DOCTYPE, &company_currency, doc)?;
            accounts_controller::validate(ctx, DOCTYPE, doc, &company_currency)?;
            selling_controller::validate_item_type(ctx, doc, "is_purchase_item", "purchase")
        })?;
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
        refresh(ctx, DOCTYPE, &self.base.name)?;
        validate_budget(ctx, self)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if set(&self.status) == Some("Closed") {
            return throw("Closed order cannot be cancelled. Unclose to cancel.");
        }
        store::set_value(
            ctx.store,
            DOCTYPE,
            &self.base.name,
            &[("status", Value::from("Cancelled"))],
        )
    }
}
