//! Stock Reconciliation (STK-05-016, sebagian): tetapkan kuantitas dan rate stok item di gudang. Port
//! `stock/doctype/stock_reconciliation/stock_reconciliation.py`.
//!
//! Beda dengan Python: `qty` 0 berarti stok nol, dan `valuation_rate` 0 berarti "pakai rate yang ada" (kecuali
//! `allow_zero_valuation_rate`), karena field kosong tidak bisa dibedakan dari 0.
//!
//! Belum: serial/batch, entri penyesuaian (Adjustment Entry), Standard Cost, dimensi, reservasi stok, putaway.

use std::collections::HashMap;

use erp_accounts_core::general_ledger::{PostingOptions, reverse_gl_entries};
use erp_stock_core::StockLedgerEntry;
use erp_stock_core::balance::ValuationMethod;
use erp_stock_core::ledger::{
    Before, balance_at, fallback_rate, make_sl_entries, posting_datetime, standard_rate, valuation_method,
};
use erp_stock_core::putaway::validate_putaway_capacity;
use erp_transactions::order_links::to_rows;
use erp_transactions::stock_gl::GlOptions;
use erp_transactions::value::put;
use frappe_core::document::{self, Controller};
use frappe_core::meta::DocStatus;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::store;
use frappe_core::{Ctx, Error, Result};

use crate::budget::make_stock_gl_entries;
use crate::common::{Precision, decimal, flag, float, row_of, s, set, text, throw};
use crate::repost::repost;
use crate::{ItemStandardCost, StockReconciliation, standard_cost};

const OPENING: &str = "Opening Stock";

impl StockReconciliation {
    fn prepare(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.items.is_empty() {
            return throw("Items table cannot be empty");
        }
        if set(&self.company).is_none() {
            return throw("Company is required");
        }
        let company = row_of(ctx, "Company", s(&self.company))?;
        if set(&self.expense_account).is_none() {
            let account = text(&company, "stock_adjustment_account");
            self.expense_account = (!account.is_empty()).then(|| account.to_string());
        }
        if set(&self.cost_center).is_none() {
            let center = text(&company, "cost_center");
            self.cost_center = (!center.is_empty()).then(|| center.to_string());
        }
        if !self.set_posting_time || self.posting_date.is_none() {
            let now = ctx.now();
            self.posting_date = Some(now.date());
            self.posting_time = Some(now.time());
        }
        Ok(())
    }

    /// Saldo sekarang tiap baris, rate bawaan, dan buang baris tanpa perubahan.
    fn set_current(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let at = posting_datetime(self.posting_date.unwrap_or_default(), self.posting_time);
        let p = Precision::of(ctx);
        let company = s(&self.company).to_string();
        let voucher = self.base.name.clone();
        let mut seen: Vec<(String, String)> = Vec::new();
        // rate item Standard Cost di voucher ini (harus satu untuk semua gudang)
        let mut rates: HashMap<String, f64> = HashMap::new();
        let mut changed = Vec::new();
        for (i, mut row) in std::mem::take(&mut self.items).into_iter().enumerate() {
            let idx = i + 1;
            let item_code = s(&row.item_code).to_string();
            let warehouse = s(&row.warehouse).to_string();
            let Some(item) = store::get(ctx.store, "Item", &item_code)? else {
                return throw(format!("Row #{idx}: Item {item_code} not found."));
            };
            if !flag(&item, "is_stock_item") {
                return throw(format!("Row #{idx}: Item {item_code} is not a stock Item"));
            }
            if flag(&item, "is_customer_provided_item") {
                row.allow_zero_valuation_rate = true;
                row.valuation_rate = Decimal::ZERO;
            }
            if flag(&item, "has_serial_no") || flag(&item, "has_batch_no") {
                return throw(format!(
                    "Row #{idx}: Item {item_code}: serial/batch is not supported yet"
                ));
            }
            let key = (item_code.clone(), warehouse.clone());
            if seen.contains(&key) {
                return throw(format!(
                    "Row #{idx}: Same item and warehouse combination already entered."
                ));
            }
            seen.push(key);
            if row.qty < Decimal::ZERO {
                return throw(format!("Row #{idx}: Negative Quantity is not allowed"));
            }
            if row.valuation_rate < Decimal::ZERO {
                return throw(format!("Row #{idx}: Negative Valuation Rate is not allowed"));
            }
            let previous = balance_at(ctx, &item_code, &warehouse, at)?;
            let standard = valuation_method(ctx, &item_code, &company)? == ValuationMethod::StandardCost;
            if standard {
                let current = standard_rate(ctx, &item_code, &company, &at.date().to_string())?;
                if row.valuation_rate.is_zero() {
                    let Some(rate) = current else {
                        return throw(format!(
                            "Row #{idx}: Enter a Valuation Rate for Item {item_code} to set up its opening \
                             Standard Cost."
                        ));
                    };
                    row.valuation_rate = decimal(rate);
                }
            }
            if !row.qty.is_zero() && row.valuation_rate.is_zero() && !row.allow_zero_valuation_rate {
                let mut rate = previous.rate;
                if rate == 0.0 {
                    let key = ("Stock Reconciliation", voucher.as_str());
                    let before = Before::new(at, None);
                    rate = fallback_rate(ctx, &item_code, &warehouse, key, &company, true, Some(&before))?;
                }
                if rate == 0.0 {
                    return throw(format!(
                        "Valuation Rate required for Item {item_code} at row {idx}"
                    ));
                }
                row.valuation_rate = decimal(rate);
            }
            let same_qty = p.qty(float(row.qty)) == p.qty(previous.qty);
            let same_rate = p.money(float(row.valuation_rate)) == p.money(previous.rate);
            if same_qty && (same_rate || row.qty.is_zero()) {
                continue;
            }
            if standard {
                let rate = p.money(float(row.valuation_rate));
                if *rates.entry(item_code.clone()).or_insert(rate) != rate {
                    return throw(format!(
                        "Row #{idx}: Valuation Rate for Item {item_code} must be the same across all rows, as it \
                         is the item's company-wide Standard Cost."
                    ));
                }
            }
            row.current_qty = decimal(previous.qty);
            row.current_valuation_rate = decimal(previous.rate);
            row.amount = decimal(p.money(float(row.qty) * float(row.valuation_rate)));
            row.current_amount = decimal(p.money(previous.qty * previous.rate));
            row.quantity_difference = Some(decimal(p.qty(float(row.qty) - previous.qty)).to_string());
            row.amount_difference = decimal(p.money(float(row.amount) - float(row.current_amount)));
            changed.push(row);
        }
        if changed.is_empty() {
            return Err(Error::validation_kind(
                "EmptyStockReconciliationItemsError",
                "None of the items have any change in quantity or value.",
            ));
        }
        self.items = changed;
        self.difference_amount = self.items.iter().map(|r| r.amount_difference).sum();
        Ok(())
    }

    /// Item Standard Cost di voucher ini beserta rate barisnya.
    fn standard_items(&self, ctx: &mut Ctx<'_>) -> Result<Vec<(String, Decimal)>> {
        let mut out: Vec<(String, Decimal)> = Vec::new();
        for row in &self.items {
            let item_code = s(&row.item_code);
            if !out.iter().any(|(i, _)| i == item_code)
                && valuation_method(ctx, item_code, s(&self.company))? == ValuationMethod::StandardCost
            {
                out.push((item_code.to_string(), row.valuation_rate));
            }
        }
        Ok(out)
    }

    /// Entri pembuka menetapkan Standard Cost, dan rate yang berubah membuat yang baru
    /// (`set_standard_cost_for_opening_items`, `apply_standard_cost_rate_changes`).
    fn set_standard_costs(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company = s(&self.company).to_string();
        let date = self.posting_date.map(|d| d.to_string()).unwrap_or_default();
        let p = Precision::of(ctx);
        for (item_code, rate) in self.standard_items(ctx)? {
            let current = standard_rate(ctx, &item_code, &company, &date)?;
            if current.is_some_and(|c| p.money(c) == p.money(float(rate))) {
                continue;
            }
            if current.is_some() {
                // rate company-wide: semua gudang yang berstok harus ikut direvaluasi
                let missing: Vec<String> = standard_cost::balances(ctx, &item_code, &company)?
                    .into_iter()
                    .map(|(warehouse, _)| warehouse)
                    .filter(|w| {
                        !self
                            .items
                            .iter()
                            .any(|r| s(&r.item_code) == item_code && s(&r.warehouse) == w)
                    })
                    .collect();
                if !missing.is_empty() {
                    return throw(format!(
                        "Changing the Standard Cost of Item {item_code} revalues all its stock. Add rows for the \
                         warehouses: {}.",
                        missing.join(", ")
                    ));
                }
            }
            let mut record = ItemStandardCost {
                item_code: Some(item_code),
                company: Some(company.clone()),
                naming_series: Some("ISC-.YYYY.-".into()),
                effective_date: self.posting_date,
                standard_rate: rate,
                revaluation_entry: Some(self.base.name.clone()),
                ..ItemStandardCost::default()
            };
            ctx.with_flags(
                |f| f.ignore_permissions = true,
                |ctx| {
                    document::insert(ctx, &mut record)?;
                    document::submit(ctx, &mut record)
                },
            )?;
        }
        Ok(())
    }

    /// Membatalkan Standard Cost yang dibuat voucher ini, kecuali sudah dipakai transaksi lain.
    fn cancel_standard_costs(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.standard_items(ctx)?.is_empty() {
            return Ok(());
        }
        let own = row_of(ctx, "Stock Reconciliation", &self.base.name)?;
        let filters = [
            ("revaluation_entry", Value::from(self.base.name.as_str())),
            ("docstatus", Value::from(1)),
        ];
        for record in ctx.store.find("Item Standard Cost", &filters)? {
            // record yang lebih tua dari voucher ini adalah sumbernya, bukan buatannya
            if text(&record, "creation") <= text(&own, "creation") {
                continue;
            }
            let item_code = text(&record, "item_code");
            let company = text(&record, "company");
            let date = text(&record, "effective_date");
            if standard_cost::has_activity_since(ctx, item_code, company, date, &self.base.name)? {
                continue;
            }
            let mut doc: ItemStandardCost = document::get(ctx, text(&record, "name"))?;
            ctx.with_flags(
                |f| f.ignore_permissions = true,
                |ctx| document::cancel(ctx, &mut doc),
            )?;
        }
        Ok(())
    }

    fn validate_expense_account(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company = s(&self.company);
        if !flag(&row_of(ctx, "Company", company)?, "enable_perpetual_inventory") {
            return Ok(());
        }
        let Some(expense) = set(&self.expense_account) else {
            return throw("Please enter Expense Account");
        };
        let account = row_of(ctx, "Account", expense)?;
        if text(&account, "account_type") == "Stock" {
            return throw(format!("Difference Account {expense} cannot be a Stock account"));
        }
        let filters = [
            ("company", Value::from(company)),
            ("is_cancelled", Value::from(0)),
        ];
        let first = ctx.store.find("Stock Ledger Entry", &filters)?.is_empty();
        if (s(&self.purpose) == OPENING || first) && text(&account, "report_type") == "Profit and Loss" {
            return Err(Error::validation_kind(
                "OpeningEntryAccountError",
                "Difference Account must be an Asset/Liability type account, since this Stock Reconciliation is an Opening Entry",
            ));
        }
        Ok(())
    }

    /// GL perpetual inventory dari Stock Ledger voucher ini (juga dipakai saat repost).
    pub(crate) fn post_gl(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !flag(
            &row_of(ctx, "Company", s(&self.company))?,
            "enable_perpetual_inventory",
        ) {
            return Ok(());
        }
        if set(&self.cost_center).is_none() {
            return throw("Please enter Cost Center");
        }
        let mut doc = serde_json::to_value(self)?;
        if s(&self.purpose) == OPENING {
            put(&mut doc, "is_opening", "Yes");
        }
        let options = GlOptions {
            default_expense_account: self.expense_account.clone(),
            default_cost_center: self.cost_center.clone(),
            enforce_pl_expense_account: false,
            book_expenses_added_to_stock: true,
        };
        make_stock_gl_entries(ctx, "Stock Reconciliation", &doc, &options)
    }

    fn entries(&self) -> Vec<StockLedgerEntry> {
        self.items
            .iter()
            .map(|r| StockLedgerEntry {
                item_code: r.item_code.clone(),
                warehouse: r.warehouse.clone(),
                company: self.company.clone(),
                posting_date: self.posting_date,
                posting_time: self.posting_time,
                voucher_type: Some("Stock Reconciliation".into()),
                voucher_no: Some(self.base.name.clone()),
                voucher_detail_no: Some(r.base.name.clone()),
                qty_after_transaction: r.qty,
                valuation_rate: r.valuation_rate,
                is_cancelled: self.base.docstatus == DocStatus::Cancelled,
                ..StockLedgerEntry::default()
            })
            .collect()
    }
}

impl Controller for StockReconciliation {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &[
            "GL Entry",
            "Stock Ledger Entry",
            "Repost Item Valuation",
            "Item Standard Cost",
        ]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.prepare(ctx)?;
        // Saat submit, baris dibandingkan lagi dengan saldo terbaru.
        self.set_current(ctx)?;
        self.validate_expense_account(ctx)?;
        validate_putaway_capacity(ctx, "Stock Reconciliation", &to_rows(&self.items)?)
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.set_standard_costs(ctx)?;
        let revalued = make_sl_entries(ctx, self.entries(), false)?;
        repost(ctx, &revalued)?;
        self.post_gl(ctx)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let revalued = make_sl_entries(ctx, self.entries(), false)?;
        repost(ctx, &revalued)?;
        self.cancel_standard_costs(ctx)?;
        reverse_gl_entries(
            ctx,
            "Stock Reconciliation",
            &self.base.name,
            PostingOptions::default(),
        )
    }
}
