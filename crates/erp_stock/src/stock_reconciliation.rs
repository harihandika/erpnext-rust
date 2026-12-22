//! Stock Reconciliation (STK-05-016, sebagian): tetapkan kuantitas dan rate stok item di gudang. Port
//! `stock/doctype/stock_reconciliation/stock_reconciliation.py`.
//!
//! Beda dengan Python: `qty` 0 berarti stok nol, dan `valuation_rate` 0 berarti "pakai rate yang ada" (kecuali
//! `allow_zero_valuation_rate`), karena field kosong tidak bisa dibedakan dari 0.
//!
//! Belum: serial/batch, entri penyesuaian (Adjustment Entry), Standard Cost, dimensi, reservasi stok, putaway.

use erp_accounts_core::general_ledger::{PostingOptions, make_gl_entries, reverse_gl_entries};
use erp_stock_core::StockLedgerEntry;
use erp_stock_core::ledger::{balance_at, fallback_rate, make_sl_entries, posting_datetime};
use frappe_core::document::Controller;
use frappe_core::meta::DocStatus;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::store;
use frappe_core::{Ctx, Error, Result};

use crate::StockReconciliation;
use crate::common::{
    Line, Precision, Voucher, decimal, flag, float, row_of, s, set, stock_gl_map, text, throw,
};
use crate::repost::repost;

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
            if !row.qty.is_zero() && row.valuation_rate.is_zero() && !row.allow_zero_valuation_rate {
                let mut rate = previous.rate;
                if rate == 0.0 {
                    let key = ("Stock Reconciliation", voucher.as_str());
                    rate = fallback_rate(ctx, &item_code, &warehouse, key, &company, true)?;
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
        let posted = ctx.store.find(
            "Stock Ledger Entry",
            &[
                ("voucher_type", Value::from("Stock Reconciliation")),
                ("voucher_no", Value::from(self.base.name.as_str())),
                ("is_cancelled", Value::from(0)),
            ],
        )?;
        let voucher = Voucher {
            doctype: "Stock Reconciliation",
            name: &self.base.name,
            company: s(&self.company),
            posting_date: self.posting_date,
            subtype: self.purpose.as_deref(),
            remarks: None,
            is_opening: (s(&self.purpose) == OPENING).then_some("Yes"),
        };
        let lines: Vec<Line<'_>> = self
            .items
            .iter()
            .map(|r| Line {
                detail: &r.base.name,
                item_code: s(&r.item_code),
                expense_account: set(&self.expense_account),
                cost_center: set(&self.cost_center),
                project: None,
            })
            .collect();
        let gl_map = stock_gl_map(ctx, &voucher, &lines, &posted)?;
        make_gl_entries(ctx, gl_map, PostingOptions::default())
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
        &["GL Entry", "Stock Ledger Entry", "Repost Item Valuation"]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.prepare(ctx)?;
        // Saat submit, baris dibandingkan lagi dengan saldo terbaru.
        self.set_current(ctx)?;
        self.validate_expense_account(ctx)
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let revalued = make_sl_entries(ctx, self.entries(), false)?;
        repost(ctx, &revalued)?;
        self.post_gl(ctx)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let revalued = make_sl_entries(ctx, self.entries(), false)?;
        repost(ctx, &revalued)?;
        reverse_gl_entries(
            ctx,
            "Stock Reconciliation",
            &self.base.name,
            PostingOptions::default(),
        )
    }
}
