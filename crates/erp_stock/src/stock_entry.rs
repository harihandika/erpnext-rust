//! Stock Entry (STK-05-014, sebagian): Material Receipt, Material Issue, dan Material Transfer. Port
//! `stock/doctype/stock_entry/stock_entry.py`, `services/material_receipt_issue.py`, `material_transfer.py`, dan
//! `stock/services/base_stock_gl_composer.py`.
//!
//! Submit memposting Stock Ledger (dan General Ledger bila company memakai perpetual inventory); cancel
//! membalikkannya.
//!
//! Belum: manufaktur/repack/subkontrak/disassemble, serial/batch, biaya tambahan dan landed cost, work order,
//! reservasi stok, putaway, dan transit.

use std::collections::HashMap;

use erp_accounts_core::general_ledger::{Posting, PostingOptions, process_gl_map, reverse_gl_entries};
use erp_stock_core::StockLedgerEntry;
use erp_stock_core::balance::ValuationMethod;
use erp_stock_core::ledger::{
    Before, fallback_rate, make_sl_entries, outgoing_rate, posting_datetime, valuation_method,
};
use erp_stock_core::putaway::validate_putaway_capacity;
use erp_transactions::accounts_controller;
use erp_transactions::order_links::to_rows;
use erp_transactions::stock_gl::{self, GlOptions};
use erp_transactions::uom::conversion_factor;
use frappe_core::document::{self, Controller};
use frappe_core::meta::DocStatus;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::num::flt;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result};

use crate::budget::{make_gl_entries, make_stock_gl_entries};
use crate::common::{Precision, decimal, flag, float, number, row_of, s, set, text, throw};
use crate::material_request::update_from_stock_entry;
use crate::pick_list::{self, TransferLine, check_stock_entry};
use crate::purchase_receipt_gl::{Builder, Line};
use crate::repost::repost;
use crate::tracking::attach_bundles;
use crate::{StockEntry, inspection, standard_cost};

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

    /// Repack dan Manufacture: baris bahan hanya keluar, baris barang jadi hanya masuk.
    fn produces(&self) -> bool {
        matches!(self.purpose(), "Repack" | "Manufacture")
    }

    /// `validate_finished_goods` dan `validate_repack_entry`.
    fn check_finished_goods(&self) -> Result<()> {
        let finished: Vec<_> = self.items.iter().filter(|r| r.is_finished_item).collect();
        if finished.is_empty() {
            return throw("There must be atleast 1 Finished Good in this Stock Entry");
        }
        let mut codes: Vec<&str> = finished.iter().map(|r| s(&r.item_code)).collect();
        codes.sort_unstable();
        codes.dedup();
        if codes.len() < 2 {
            return Ok(());
        }
        if self.purpose() == "Manufacture" {
            return throw("Multiple items cannot be marked as finished item");
        }
        if !finished.iter().all(|r| r.set_basic_rate_manually) {
            return throw(format!(
                "When there are multiple finished goods ({}) in a Repack stock entry, the basic rate for all \
                 finished goods must be set manually. To set rate manually, enable the checkbox 'Set Basic Rate \
                 Manually' in the respective finished good row.",
                codes.join(", ")
            ));
        }
        Ok(())
    }

    /// `get_basic_rate_for_repacked_items`: nilai bahan yang tidak dipakai baris ber-rate manual dibagi rata
    /// ke qty barang jadi lainnya.
    fn set_finished_rates(&mut self, p: Precision) -> Result<()> {
        let (mut cost, mut quantity) = (0.0, 0.0);
        for row in &self.items {
            let amount = p.money(float(row.transfer_qty) * float(row.basic_rate));
            if !row.is_finished_item {
                cost += amount;
            } else if row.set_basic_rate_manually {
                cost -= amount;
            } else if !row.allow_zero_valuation_rate {
                quantity += float(row.transfer_qty);
            }
        }
        if quantity == 0.0 {
            return Ok(());
        }
        if p.money(cost) < 0.0 {
            return throw("Rate of the finished goods cannot be negative");
        }
        for row in &mut self.items {
            if row.is_finished_item && !row.set_basic_rate_manually && !row.allow_zero_valuation_rate {
                row.basic_rate = decimal(cost.max(0.0) / quantity);
            }
        }
        Ok(())
    }

    /// `base_amount` biaya tambahan dalam mata uang company.
    fn set_base_costs(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company = row_of(ctx, "Company", s(&self.company))?;
        let currency = text(&company, "default_currency").to_string();
        let p = Precision::of(ctx);
        for (i, cost) in self.additional_costs.iter_mut().enumerate() {
            let Some(account) = set(&cost.expense_account).map(str::to_string) else {
                return throw(format!(
                    "Row #{}: Expense Account is required in Additional Costs",
                    i + 1
                ));
            };
            let own = text(&row_of(ctx, "Account", &account)?, "account_currency").to_string();
            cost.account_currency = Some(if own.is_empty() {
                currency.clone()
            } else {
                own.clone()
            });
            if own.is_empty() || own == currency {
                cost.exchange_rate = Decimal::ONE;
            } else if cost.exchange_rate.is_zero() {
                return throw(format!(
                    "Row #{}: Exchange Rate is required in Additional Costs",
                    i + 1
                ));
            }
            cost.base_amount = decimal(p.money(float(cost.amount) * float(cost.exchange_rate)));
        }
        Ok(())
    }

    /// `get_additional_cost_split`: (indeks baris masuk, akun, nilai akun, nilai dasar). Dibagi menurut
    /// `basic_amount`, atau qty bila semuanya nol.
    fn cost_split(&self, p: Precision) -> Vec<(usize, String, f64, f64)> {
        let produces = self.produces();
        let incoming: Vec<usize> = (0..self.items.len())
            .filter(|i| {
                let row = &self.items[*i];
                if produces {
                    row.is_finished_item
                } else {
                    set(&row.t_warehouse).is_some()
                }
            })
            .collect();
        let mut basis: Vec<f64> = incoming
            .iter()
            .map(|i| float(self.items[*i].basic_amount))
            .collect();
        if basis.iter().sum::<f64>() == 0.0 {
            basis = incoming
                .iter()
                .map(|i| float(self.items[*i].transfer_qty))
                .collect();
        }
        let total: f64 = basis.iter().sum();
        if total == 0.0 {
            return Vec::new();
        }
        let weights: Vec<f64> = basis.iter().map(|b| b / total).collect();
        let mut accounts: Vec<(String, f64, f64)> = Vec::new();
        for cost in &self.additional_costs {
            let account = s(&cost.expense_account);
            let (amount, base) = (float(cost.amount), float(cost.base_amount));
            match accounts.iter_mut().find(|(a, _, _)| a == account) {
                Some(found) => {
                    found.1 += amount;
                    found.2 += base;
                }
                None => accounts.push((account.to_string(), amount, base)),
            }
        }
        let mut split = Vec::new();
        for (account, amount, base) in accounts {
            let amounts = split_by_weights(p, amount, &weights);
            let bases = split_by_weights(p, base, &weights);
            for ((row, amount), base) in incoming.iter().zip(amounts).zip(bases) {
                split.push((*row, account.clone(), amount, base));
            }
        }
        split
    }

    /// `distribute_additional_costs` dan `update_valuation_rate`.
    fn distribute_costs(&mut self, p: Precision) {
        if !self.items.iter().any(|r| set(&r.t_warehouse).is_some()) {
            self.additional_costs.clear();
        }
        self.total_additional_costs = self.additional_costs.iter().map(|c| c.base_amount).sum();
        let split = self.cost_split(p);
        for row in &mut self.items {
            row.additional_cost = Decimal::ZERO;
        }
        for (i, _, _, base) in split {
            let row = &mut self.items[i];
            row.additional_cost = decimal(p.money(float(row.additional_cost) + base));
        }
        for row in &mut self.items {
            let extra = float(row.additional_cost) + float(row.landed_cost_voucher_amount);
            row.amount = decimal(p.money(float(row.basic_amount) + extra));
            let quantity = float(row.transfer_qty);
            if quantity != 0.0 {
                row.valuation_rate = decimal(float(row.basic_rate) + extra / quantity);
            }
        }
    }

    /// `_append_additional_cost_gl_entries`: akun biaya dikredit, akun selisih baris didebit kembali.
    fn cost_entries(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Posting>> {
        let p = Precision::of(ctx);
        let doc = serde_json::to_value(self)?;
        let mut builder = Builder::new(ctx, &doc, "Stock Entry")?;
        for (i, account, amount, base) in self.cost_split(p) {
            if amount == 0.0 && base == 0.0 {
                continue;
            }
            let row = &self.items[i];
            let against = s(&row.expense_account);
            let line = Line {
                account: &account,
                against,
                cost_center: set(&row.cost_center),
                project: set(&row.project),
                debit: 0.0,
                credit: base,
                in_account: Some((0.0, amount)),
                remarks: None,
            };
            builder.add(ctx, &line)?;
            let line = Line {
                account: against,
                against: &account,
                credit: -base,
                in_account: None,
                ..line
            };
            builder.add(ctx, &line)?;
        }
        Ok(builder.out)
    }

    /// `_append_manufacturing_variance_gl_entries` dan `_append_receipt_variance_gl_entries`: item Standard Cost
    /// dicatat senilai rate standar; selisihnya terhadap nilai baris dipindah ke akun varians.
    fn variance_entries(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Posting>> {
        let manufacturing = self.produces();
        if !manufacturing && self.purpose() != "Material Receipt" {
            return Ok(Vec::new());
        }
        let p = Precision::of(ctx);
        let company = s(&self.company).to_string();
        let posted = self.ledger(ctx)?;
        let doc = serde_json::to_value(self)?;
        let mut accounts = stock_gl::get_inventory_account_map(ctx, &doc)?;
        let mut builder = Builder::new(ctx, &doc, "Stock Entry")?;
        for row in &self.items {
            let item = s(&row.item_code);
            let target = set(&row.t_warehouse).is_some();
            let relevant = if manufacturing {
                row.is_finished_item && target
            } else {
                target && set(&row.s_warehouse).is_none() && !row.is_finished_item
            };
            if !relevant || valuation_method(ctx, item, &company)? != ValuationMethod::StandardCost {
                continue;
            }
            let booked: f64 = posted
                .iter()
                .filter(|e| text(e, "voucher_detail_no") == row.base.name)
                .filter(|e| e.get("actual_qty").is_some_and(|q| flt(q) > Decimal::ZERO))
                .map(|e| float(e.get("stock_value_difference").map_or(Decimal::ZERO, flt)))
                .sum();
            let difference = p.money(float(row.amount) - booked);
            if difference == 0.0 {
                continue;
            }
            let kind = if manufacturing {
                standard_cost::MANUFACTURING
            } else {
                standard_cost::PURCHASE
            };
            let account = kind.account(ctx, item, &company)?;
            let expense = s(&row.expense_account).to_string();
            let mut inventory = None;
            if manufacturing {
                let line = serde_json::to_value(row)?;
                inventory = stock_gl::get_inventory_account(ctx, &doc, &line, &mut accounts, "t_warehouse")?
                    .map(|a| a.account);
            }
            let default_center = text(&row_of(ctx, "Company", &company)?, "cost_center").to_string();
            let remarks =
                set(&self.remarks).map_or_else(|| format!("{} for {item}", kind.label), str::to_string);
            let line = Line {
                account: &account,
                against: &expense,
                cost_center: Some(set(&row.cost_center).unwrap_or(&default_center)),
                project: set(&row.project),
                debit: difference,
                credit: 0.0,
                in_account: None,
                remarks: Some(remarks),
            };
            builder.add(ctx, &line)?;
            let line = Line {
                account: &expense,
                against: inventory.as_deref().unwrap_or(&account),
                debit: -difference,
                ..line
            };
            builder.add(ctx, &line)?;
        }
        Ok(builder.out)
    }

    /// Baris penerimaan yang mengambil dari gudang transit: (entri keluar, baris keluar, indeks).
    fn stock_in_rows(&self) -> Vec<(String, String, usize)> {
        self.items
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                let entry = set(&r.against_stock_entry)?.to_string();
                Some((entry, set(&r.ste_detail)?.to_string(), i))
            })
            .collect()
    }

    /// `validate_transit_warehouses`, `validate_posting_datetime_with_outgoing_entry`, `validate_stock_in_rows`.
    fn check_transit(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let outgoing = set(&self.outgoing_stock_entry);
        if !self.add_to_transit && outgoing.is_none() && self.stock_in_rows().is_empty() {
            return Ok(());
        }
        if self.purpose() != "Material Transfer" {
            return throw("Transit is only supported for Material Transfer");
        }
        if self.add_to_transit {
            let targets = set(&self.to_warehouse).map(|w| (0, w)).into_iter().chain(
                self.items
                    .iter()
                    .enumerate()
                    .filter_map(|(i, r)| Some((i + 1, set(&r.t_warehouse)?))),
            );
            for (idx, warehouse) in targets {
                let row = row_of(ctx, "Warehouse", warehouse)?;
                if text(&row, "warehouse_type") == "Transit" && text(&row, "company") == s(&self.company) {
                    continue;
                }
                return throw(match idx {
                    0 => format!(
                        "Default Target Warehouse {warehouse} must be a Transit warehouse when Add to Transit is \
                         enabled."
                    ),
                    idx => format!(
                        "Row #{idx}: Target Warehouse {warehouse} must be a Transit warehouse when Add to Transit \
                         is enabled."
                    ),
                });
            }
        }
        if let Some(outgoing) = outgoing {
            let sent: StockEntry = document::get(ctx, outgoing)?;
            if sent.base.docstatus != DocStatus::Submitted {
                return throw(format!("Stock Entry {outgoing} is not submitted"));
            }
            let at = posting_datetime(self.posting_date.unwrap_or_default(), self.posting_time);
            let sent_at = posting_datetime(sent.posting_date.unwrap_or_default(), sent.posting_time);
            if at < sent_at {
                return throw(format!(
                    "Posting Date and Time {at} cannot be before {sent_at}, when Stock Entry {outgoing} sent this \
                     material."
                ));
            }
        }
        for (entry, detail, i) in self.stock_in_rows() {
            let sent = row_of(ctx, "Stock Entry Detail", &detail)?;
            if sent.is_empty() {
                continue;
            }
            let row = &self.items[i];
            let item = s(&row.item_code);
            if item != text(&sent, "item_code") {
                return throw(format!(
                    "Row #{}: Item {item} does not match item {} sent by {entry}.",
                    i + 1,
                    text(&sent, "item_code")
                ));
            }
            if s(&row.s_warehouse) != text(&sent, "t_warehouse") {
                return throw(format!(
                    "Row #{}: Item {item} must be taken from {}, where {entry} sent it.",
                    i + 1,
                    text(&sent, "t_warehouse")
                ));
            }
        }
        Ok(())
    }

    /// `update_transferred_qty` dan `set_material_request_transfer_status`.
    fn update_transit(&self, ctx: &mut Ctx<'_>, submitting: bool) -> Result<()> {
        let rows = self.stock_in_rows();
        let mut entries: Vec<String> = Vec::new();
        for (entry, detail, i) in &rows {
            let filters = [
                ("ste_detail", Value::from(detail.as_str())),
                ("docstatus", Value::from(1)),
            ];
            let received: f64 = ctx
                .store
                .find("Stock Entry Detail", &filters)?
                .iter()
                .map(|r| row_float(r, "transfer_qty"))
                .sum();
            let sent = row_of(ctx, "Stock Entry Detail", detail)?;
            if submitting && Precision::of(ctx).qty(received - row_float(&sent, "transfer_qty")) > 0.0 {
                return throw(format!(
                    "Row {}: Transferred quantity cannot be greater than the requested quantity.",
                    i + 1
                ));
            }
            store::set_value(
                ctx.store,
                "Stock Entry Detail",
                detail,
                &[("transferred_qty", number(decimal(received)))],
            )?;
            if !entries.contains(entry) {
                entries.push(entry.clone());
            }
        }
        for entry in &entries {
            let lines = ctx
                .store
                .find("Stock Entry Detail", &[("parent", Value::from(entry.as_str()))])?;
            let (mut sent, mut received) = (0.0, 0.0);
            for line in &lines {
                let quantity = row_float(line, "transfer_qty").abs();
                sent += quantity;
                received += row_float(line, "transferred_qty").abs().min(quantity);
            }
            let percent = if sent == 0.0 { 0.0 } else { received / sent * 100.0 };
            store::set_value(
                ctx.store,
                "Stock Entry",
                entry,
                &[("per_transferred", number(decimal(percent)))],
            )?;
        }
        self.update_transfer_status(ctx, submitting)
    }

    /// Status transfer Material Request: In Transit saat dikirim, Completed saat semuanya diterima.
    fn update_transfer_status(&self, ctx: &mut Ctx<'_>, submitting: bool) -> Result<()> {
        let outgoing = set(&self.outgoing_stock_entry);
        let status = match (submitting, self.add_to_transit, outgoing.is_some()) {
            (_, false, false) => return Ok(()),
            (true, _, true) => "Completed",
            (true, true, false) => "In Transit",
            (false, _, true) => "In Transit",
            (false, true, false) => "Not Started",
        };
        let sent_to_transit = match outgoing {
            Some(entry) => flag(&row_of(ctx, "Stock Entry", entry)?, "add_to_transit"),
            None => false,
        };
        let mut requests: Vec<String> = Vec::new();
        for row in &self.items {
            let mut request = s(&row.material_request).to_string();
            if sent_to_transit && set(&row.ste_detail).is_some() {
                let sent = row_of(ctx, "Stock Entry Detail", s(&row.ste_detail))?;
                request = text(&sent, "material_request").to_string();
            }
            if !request.is_empty() && !requests.contains(&request) {
                requests.push(request);
            }
        }
        for request in requests {
            let mut status = status;
            if status == "Completed" {
                let filters = [
                    ("material_request", Value::from(request.as_str())),
                    ("docstatus", Value::from(1)),
                ];
                let (mut sent, mut received) = (0.0, 0.0);
                for line in ctx.store.find("Stock Entry Detail", &filters)? {
                    sent += row_float(&line, "transfer_qty");
                    let parent = row_of(ctx, "Stock Entry", text(&line, "parent"))?;
                    received += if flag(&parent, "add_to_transit") {
                        row_float(&line, "transferred_qty")
                    } else {
                        row_float(&line, "transfer_qty")
                    };
                }
                if sent > received {
                    status = "In Transit";
                }
            }
            store::set_value(
                ctx.store,
                "Material Request",
                &request,
                &[("transfer_status", Value::from(status))],
            )?;
        }
        Ok(())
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
            "Material Transfer" | "Repack" | "Manufacture" => (true, true),
            other => return throw(format!("Stock Entry purpose {other} is not supported yet")),
        };
        if !issue {
            self.from_warehouse = None;
        }
        if !receipt {
            self.to_warehouse = None;
        }
        let (from, to) = (self.from_warehouse.clone(), self.to_warehouse.clone());
        let produces = self.produces();
        for (i, row) in self.items.iter_mut().enumerate() {
            let item = s(&row.item_code).to_string();
            if produces
                && !row.is_finished_item
                && set(&row.s_warehouse).is_none()
                && set(&row.t_warehouse).is_some()
            {
                return throw(format!(
                    "Row #{}: secondary items are not supported yet, mark {item} as Finished Item",
                    i + 1
                ));
            }
            let (issue, receipt) = if produces {
                (!row.is_finished_item, row.is_finished_item)
            } else {
                (issue, receipt)
            };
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
        let produces = self.produces();
        for row in &mut self.items {
            let item = s(&row.item_code).to_string();
            if let Some(source) = set(&row.s_warehouse) {
                let rate = outgoing_rate(ctx, &item, source, &company, at, float(row.transfer_qty))?;
                if rate >= 0.0 {
                    row.basic_rate = decimal(rate);
                }
            } else if row.basic_rate.is_zero() && !row.allow_zero_valuation_rate && !produces {
                let target = s(&row.t_warehouse);
                let rate = fallback_rate(
                    ctx,
                    &item,
                    target,
                    ("Stock Entry", &voucher),
                    &company,
                    voucher.is_empty(),
                    // entri voucher ini belum ditulis saat validasi (`first_sle_creation` kosong)
                    Some(&Before::new(at, None)),
                )?;
                row.basic_rate = decimal(rate);
            }
        }
        self.set_amounts(p)
    }

    fn set_amounts(&mut self, p: Precision) -> Result<()> {
        if self.produces() {
            self.set_finished_rates(p)?;
        }
        let (mut incoming, mut outgoing) = (0.0, 0.0);
        for row in &mut self.items {
            row.basic_amount = decimal(p.money(float(row.transfer_qty) * float(row.basic_rate)));
            row.valuation_rate = row.basic_rate;
        }
        self.distribute_costs(p);
        for row in &self.items {
            let amount = float(row.amount);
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
        self.total_amount = if self.produces() {
            Decimal::ZERO
        } else {
            self.items.iter().map(|r| r.amount).sum()
        };
        Ok(())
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
        let mut sources = self.sources();
        let outgoing = attach_bundles(ctx, "Stock Entry Detail", &mut sources, &HashMap::new())?;
        let mut revalued = make_sl_entries(ctx, sources, false)?;
        self.apply_outgoing_rates(ctx)?;
        let mut targets = self.targets();
        attach_bundles(ctx, "Stock Entry Detail", &mut targets, &outgoing)?;
        revalued.extend(make_sl_entries(ctx, targets, false)?);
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
        self.set_amounts(p)?;
        for row in &self.items {
            store::set_value(
                ctx.store,
                "Stock Entry Detail",
                &row.base.name,
                &[
                    ("basic_rate", number(row.basic_rate)),
                    ("basic_amount", number(row.basic_amount)),
                    ("additional_cost", number(row.additional_cost)),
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

    /// GL perpetual inventory (`StockEntryGLComposer`): akun persediaan lawan akun selisih, sebesar
    /// `stock_value_difference`.
    pub(crate) fn post_gl(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let options = GlOptions {
            enforce_pl_expense_account: false,
            book_expenses_added_to_stock: true,
            ..GlOptions::default()
        };
        let doc = serde_json::to_value(self)?;
        let posting = self.base.docstatus == DocStatus::Submitted
            && flag(
                &row_of(ctx, "Company", s(&self.company))?,
                "enable_perpetual_inventory",
            );
        let mut extra = Vec::new();
        if posting {
            extra = self.cost_entries(ctx)?;
            extra.extend(self.variance_entries(ctx)?);
        }
        if extra.is_empty() {
            return make_stock_gl_entries(ctx, "Stock Entry", &doc, &options);
        }
        let accounts = stock_gl::get_inventory_account_map(ctx, &doc)?;
        let mut entries = stock_gl::compose(ctx, "Stock Entry", &doc, accounts, &options)?;
        entries.extend(extra);
        let entries = process_gl_map(ctx, entries, true)?;
        make_gl_entries(ctx, entries, PostingOptions::default())
    }
}

impl Controller for StockEntry {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &[
            "GL Entry",
            "Stock Ledger Entry",
            "Repost Item Valuation",
            "Serial and Batch Bundle",
        ]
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
        {
            return throw("Stock Entry linked to Work Order or order is not supported yet");
        }
        if self.from_bom || set(&self.bom_no).is_some() {
            return throw("Stock Entry from a BOM is not supported yet");
        }
        self.set_warehouses()?;
        self.check_transit(ctx)?;
        if self.produces() {
            self.check_finished_goods()?;
        }
        self.set_item_details(ctx)?;
        self.check_material_requests(ctx)?;
        self.check_pick_list(ctx)?;
        self.set_base_costs(ctx)?;
        self.set_rates(ctx)?;
        for (i, row) in self.items.iter_mut().enumerate() {
            row.base.idx = i64::try_from(i + 1).unwrap_or(i64::MAX);
        }
        let mut doc = serde_json::to_value(&*self)?;
        accounts_controller::validate_date_with_fiscal_year(ctx, "Stock Entry", &mut doc)?;
        inspection::validate(ctx, "Stock Entry", &doc)?;
        validate_putaway_capacity(ctx, "Stock Entry", &to_rows(&self.items)?)
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.post_stock(ctx)?;
        self.post_gl(ctx)?;
        self.update_transit(ctx, true)?;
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
        self.update_transit(ctx, false)?;
        update_from_stock_entry(ctx, &self.base.name, false)?;
        pick_list::update_from_stock_entry(ctx, &self.base.name, false)
    }
}

/// `split_by_weights`: total berjalan yang dibulatkan, sehingga bagiannya berjumlah tepat `amount`.
fn split_by_weights(p: Precision, amount: f64, weights: &[f64]) -> Vec<f64> {
    let (mut previous, mut cumulative) = (0.0, 0.0);
    weights
        .iter()
        .map(|weight| {
            cumulative += weight;
            let total = p.money(amount * cumulative);
            let share = p.money(total - previous);
            previous = total;
            share
        })
        .collect()
}

fn row_float(row: &Row, key: &str) -> f64 {
    float(row.get(key).map_or(Decimal::ZERO, flt))
}
