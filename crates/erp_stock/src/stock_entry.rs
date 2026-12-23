//! Stock Entry (STK-05-014, sebagian): Material Receipt, Material Issue, dan Material Transfer. Port
//! `stock/doctype/stock_entry/stock_entry.py`, `services/material_receipt_issue.py`, `material_transfer.py`, dan
//! `stock/services/base_stock_gl_composer.py`.
//!
//! Submit memposting Stock Ledger (dan General Ledger bila company memakai perpetual inventory); cancel
//! membalikkannya.
//!
//! Belum: manufaktur/repack/subkontrak/disassemble, serial/batch, biaya tambahan dan landed cost, work order,
//! reservasi stok, putaway, dan transit.

use erp_accounts_core::general_ledger::{Posting, PostingOptions, make_gl_entries, reverse_gl_entries};
use erp_stock_core::StockLedgerEntry;
use erp_stock_core::ledger::{fallback_rate, make_sl_entries, outgoing_rate, posting_datetime};
use erp_transactions::uom::conversion_factor;
use frappe_core::document::Controller;
use frappe_core::meta::DocStatus;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::flt;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result};

use crate::StockEntry;
use crate::common::{
    Line, Precision, Voucher, decimal, flag, float, number, row_of, s, set, stock_gl_map, text, throw,
};
use crate::material_request::update_from_stock_entry;
use crate::pick_list::{self, TransferLine, check_stock_entry};
use crate::repost::repost;

impl StockEntry {
    fn purpose(&self) -> &str {
        s(&self.purpose)
    }

    fn at(&self) -> Result<frappe_core::meta::chrono::NaiveDateTime> {
        let Some(date) = self.posting_date else {
            return throw("Posting Date is required");
        };
        Ok(posting_datetime(date, self.posting_time))
    }

    /// `validate_material_request`: item baris harus sama dengan baris Material Request yang dirujuk.
    fn check_material_requests(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for (i, row) in self.items.iter().enumerate() {
            let Some(request) = set(&row.material_request) else {
                continue;
            };
            let detail = row_of(ctx, "Material Request Item", s(&row.material_request_item))?;
            if text(&detail, "parent") != request || text(&detail, "item_code") != s(&row.item_code) {
                return throw(format!("Item for row {} does not match Material Request", i + 1));
            }
        }
        Ok(())
    }

    /// `validate_against_pick_list`.
    fn check_pick_list(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let lines: Vec<TransferLine<'_>> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                Some(TransferLine {
                    idx: i + 1,
                    pick_item: set(&row.pick_list_item)?,
                    item_code: s(&row.item_code),
                    source: s(&row.s_warehouse),
                    qty: float(row.transfer_qty),
                })
            })
            .collect();
        if lines.is_empty() {
            return Ok(());
        }
        check_stock_entry(ctx, &lines)
    }

    fn set_warehouses(&mut self) -> Result<()> {
        let (issue, receipt) = match self.purpose() {
            "Material Receipt" => (false, true),
            "Material Issue" => (true, false),
            "Material Transfer" => (true, true),
            other => return throw(format!("Stock Entry purpose {other} is not supported yet")),
        };
        if !issue {
            self.from_warehouse = None;
        }
        if !receipt {
            self.to_warehouse = None;
        }
        let (from, to) = (self.from_warehouse.clone(), self.to_warehouse.clone());
        for (i, row) in self.items.iter_mut().enumerate() {
            let item = s(&row.item_code).to_string();
            if !issue {
                row.s_warehouse = None;
            } else if set(&row.s_warehouse).is_none() {
                row.s_warehouse.clone_from(&from);
            }
            if !receipt {
                row.t_warehouse = None;
            } else if set(&row.t_warehouse).is_none() {
                row.t_warehouse.clone_from(&to);
            }
            if issue && set(&row.s_warehouse).is_none() {
                return throw(format!("Source Warehouse is required for item {item}"));
            }
            if receipt && set(&row.t_warehouse).is_none() {
                return throw(format!("Target Warehouse is required for item {item}"));
            }
            if issue && receipt && row.s_warehouse == row.t_warehouse {
                return throw(format!(
                    "Row #{}: Source and Target Warehouse cannot be the same for Material Transfer",
                    i + 1
                ));
            }
        }
        Ok(())
    }

    /// Detail item, `transfer_qty`, dan akun selisih/cost center bawaan company.
    fn set_item_details(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company = row_of(ctx, "Company", s(&self.company))?;
        let p = Precision::of(ctx);
        let perpetual = flag(&company, "enable_perpetual_inventory");
        for (i, row) in self.items.iter_mut().enumerate() {
            let item_code = s(&row.item_code).to_string();
            let Some(item) = store::get(ctx.store, "Item", &item_code)? else {
                return throw(format!("Item {item_code} not found."));
            };
            if !flag(&item, "is_stock_item") {
                return throw(format!("Item {item_code} is not a stock Item"));
            }
            if flag(&item, "has_serial_no") || flag(&item, "has_batch_no") {
                return throw(format!("Item {item_code}: serial/batch is not supported yet"));
            }
            row.item_name = Some(text(&item, "item_name").to_string());
            row.stock_uom = Some(text(&item, "stock_uom").to_string());
            if set(&row.uom).is_none() {
                row.uom.clone_from(&row.stock_uom);
            }
            row.conversion_factor = conversion_factor(
                ctx,
                &item_code,
                row.uom.as_deref().unwrap_or(""),
                row.stock_uom.as_deref().unwrap_or(""),
            )?;
            let transfer = p.qty(float(row.qty) * float(row.conversion_factor));
            if transfer <= 0.0 {
                return throw(format!(
                    "Row #{}: Quantity for Item {item_code} cannot be zero",
                    i + 1
                ));
            }
            row.transfer_qty = decimal(transfer);
            if set(&row.expense_account).is_none() {
                let default = text(&company, "stock_adjustment_account");
                row.expense_account = (!default.is_empty()).then(|| default.to_string());
            }
            if set(&row.cost_center).is_none() {
                let default = text(&company, "cost_center");
                row.cost_center = (!default.is_empty()).then(|| default.to_string());
            }
            if perpetual && set(&row.expense_account).is_none() {
                return throw(format!(
                    "Row #{}: Please set Difference Account for Item {item_code}",
                    i + 1
                ));
            }
        }
        Ok(())
    }

    /// `calculate_rate_and_amount`: rate keluar dari saldo gudang asal, rate masuk dari baris atau rate cadangan.
    fn set_rates(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let at = self.at()?;
        let p = Precision::of(ctx);
        let company = s(&self.company).to_string();
        let voucher = self.base.name.clone();
        for row in &mut self.items {
            let item = s(&row.item_code).to_string();
            if let Some(source) = set(&row.s_warehouse) {
                let rate = outgoing_rate(ctx, &item, source, &company, at, float(row.transfer_qty))?;
                if rate >= 0.0 {
                    row.basic_rate = decimal(rate);
                }
            } else if row.basic_rate.is_zero() && !row.allow_zero_valuation_rate {
                let target = s(&row.t_warehouse);
                let rate = fallback_rate(
                    ctx,
                    &item,
                    target,
                    ("Stock Entry", &voucher),
                    &company,
                    voucher.is_empty(),
                )?;
                row.basic_rate = decimal(rate);
            }
        }
        self.set_amounts(p);
        Ok(())
    }

    fn set_amounts(&mut self, p: Precision) {
        let (mut incoming, mut outgoing) = (0.0, 0.0);
        for row in &mut self.items {
            let amount = p.money(float(row.transfer_qty) * float(row.basic_rate));
            row.basic_amount = decimal(amount);
            row.amount = row.basic_amount;
            row.valuation_rate = row.basic_rate;
            if set(&row.t_warehouse).is_some() {
                incoming += amount;
            }
            if set(&row.s_warehouse).is_some() {
                outgoing += amount;
            }
        }
        self.total_incoming_value = decimal(incoming);
        self.total_outgoing_value = decimal(outgoing);
        self.value_difference = decimal(incoming - outgoing);
        self.total_amount = self.items.iter().map(|r| r.amount).sum();
    }

    fn sle(&self, detail: &str, item: &str, warehouse: &str, qty: Decimal) -> StockLedgerEntry {
        StockLedgerEntry {
            item_code: Some(item.into()),
            warehouse: Some(warehouse.into()),
            company: self.company.clone(),
            posting_date: self.posting_date,
            posting_time: self.posting_time,
            voucher_type: Some("Stock Entry".into()),
            voucher_no: Some(self.base.name.clone()),
            voucher_detail_no: Some(detail.into()),
            actual_qty: qty,
            project: self.project.clone(),
            is_cancelled: self.base.docstatus == DocStatus::Cancelled,
            ..StockLedgerEntry::default()
        }
    }

    fn sources(&self) -> Vec<StockLedgerEntry> {
        self.items
            .iter()
            .filter_map(|r| {
                let warehouse = set(&r.s_warehouse)?;
                // saat cancel tandanya dibalik lagi oleh `make_sl_entries`
                Some(self.sle(&r.base.name, s(&r.item_code), warehouse, -r.transfer_qty))
            })
            .collect()
    }

    fn targets(&self) -> Vec<StockLedgerEntry> {
        self.items
            .iter()
            .filter_map(|r| {
                let warehouse = set(&r.t_warehouse)?;
                let mut sle = self.sle(&r.base.name, s(&r.item_code), warehouse, r.transfer_qty);
                sle.incoming_rate = r.valuation_rate;
                Some(sle)
            })
            .collect()
    }

    /// Entri aktif voucher ini.
    fn ledger(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Row>> {
        ctx.store.find(
            "Stock Ledger Entry",
            &[
                ("voucher_type", Value::from("Stock Entry")),
                ("voucher_no", Value::from(self.base.name.as_str())),
                ("is_cancelled", Value::from(0)),
            ],
        )
    }

    /// `update_stock_ledger` saat submit: sumber dulu, lalu rate keluar sebenarnya dipakai untuk tujuan.
    fn post_stock(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut revalued = make_sl_entries(ctx, self.sources(), false)?;
        self.apply_outgoing_rates(ctx)?;
        revalued.extend(make_sl_entries(ctx, self.targets(), false)?);
        repost(ctx, &revalued)
    }

    /// `update_rate_on_stock_entry`: rate baris mengikuti nilai keluar sebenarnya di Stock Ledger.
    pub(crate) fn apply_outgoing_rates(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let p = Precision::of(ctx);
        let posted = self.ledger(ctx)?;
        for row in &mut self.items {
            let outward = posted.iter().find(|e| {
                text(e, "voucher_detail_no") == row.base.name
                    && e.get("actual_qty").is_some_and(|q| flt(q) < Decimal::ZERO)
            });
            if let Some(entry) = outward {
                let number = |k: &str| float(entry.get(k).map_or(Decimal::ZERO, flt));
                row.basic_rate = decimal((number("stock_value_difference") / number("actual_qty")).abs());
            }
        }
        self.set_amounts(p);
        for row in &self.items {
            store::set_value(
                ctx.store,
                "Stock Entry Detail",
                &row.base.name,
                &[
                    ("basic_rate", number(row.basic_rate)),
                    ("basic_amount", number(row.basic_amount)),
                    ("amount", number(row.amount)),
                    ("valuation_rate", number(row.valuation_rate)),
                ],
            )?;
        }
        store::set_value(
            ctx.store,
            "Stock Entry",
            &self.base.name,
            &[
                ("total_incoming_value", number(self.total_incoming_value)),
                ("total_outgoing_value", number(self.total_outgoing_value)),
                ("value_difference", number(self.value_difference)),
                ("total_amount", number(self.total_amount)),
            ],
        )
    }

    /// GL perpetual inventory: akun persediaan lawan akun selisih, sebesar `stock_value_difference`.
    pub fn gl_map(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Posting>> {
        let posted = self.ledger(ctx)?;
        let voucher = Voucher {
            doctype: "Stock Entry",
            name: &self.base.name,
            company: s(&self.company),
            posting_date: self.posting_date,
            subtype: self.purpose.as_deref(),
            remarks: set(&self.remarks),
            is_opening: set(&self.is_opening),
        };
        let lines: Vec<Line<'_>> = self
            .items
            .iter()
            .map(|r| Line {
                detail: &r.base.name,
                item_code: s(&r.item_code),
                expense_account: set(&r.expense_account),
                cost_center: set(&r.cost_center),
                project: set(&r.project).or_else(|| set(&self.project)),
            })
            .collect();
        stock_gl_map(ctx, &voucher, &lines, &posted)
    }

    fn perpetual(&self, ctx: &mut Ctx<'_>) -> Result<bool> {
        Ok(flag(
            &row_of(ctx, "Company", s(&self.company))?,
            "enable_perpetual_inventory",
        ))
    }
}

impl Controller for StockEntry {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &["GL Entry", "Stock Ledger Entry", "Repost Item Valuation"]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if set(&self.purpose).is_none() {
            let kind = row_of(ctx, "Stock Entry Type", s(&self.stock_entry_type))?;
            let purpose = text(&kind, "purpose");
            self.purpose = Some(if purpose.is_empty() {
                s(&self.stock_entry_type).to_string()
            } else {
                purpose.to_string()
            });
        }
        if set(&self.company).is_none() {
            return throw("Company is required");
        }
        if !self.set_posting_time || self.posting_date.is_none() {
            let now = ctx.now();
            self.posting_date = Some(now.date());
            self.posting_time = Some(now.time());
        }
        if self.items.is_empty() {
            return throw("Items table cannot be empty");
        }
        if set(&self.work_order).is_some()
            || set(&self.purchase_order).is_some()
            || set(&self.subcontracting_order).is_some()
            || set(&self.outgoing_stock_entry).is_some()
            || self.add_to_transit
            || self.items.iter().any(|r| set(&r.against_stock_entry).is_some())
        {
            return throw("Stock Entry linked to Work Order, order, or transit is not supported yet");
        }
        if !self.additional_costs.is_empty() {
            return throw("Additional costs are not supported yet");
        }
        self.set_warehouses()?;
        self.set_item_details(ctx)?;
        self.check_material_requests(ctx)?;
        self.check_pick_list(ctx)?;
        self.set_rates(ctx)
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.post_stock(ctx)?;
        if self.perpetual(ctx)? {
            let gl_map = self.gl_map(ctx)?;
            make_gl_entries(ctx, gl_map, PostingOptions::default())?;
        }
        update_from_stock_entry(ctx, &self.base.name, true)?;
        pick_list::update_from_stock_entry(ctx, &self.base.name, true)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut entries = self.sources();
        entries.extend(self.targets());
        entries.reverse();
        let revalued = make_sl_entries(ctx, entries, false)?;
        repost(ctx, &revalued)?;
        reverse_gl_entries(ctx, "Stock Entry", &self.base.name, PostingOptions::default())?;
        update_from_stock_entry(ctx, &self.base.name, false)?;
        pick_list::update_from_stock_entry(ctx, &self.base.name, false)
    }
}
