//! Landed Cost Voucher (STK-05-002): biaya tambahan penerimaan dibagi ke barisnya, masuk ke rate valuasi, lalu
//! Stock Ledger dan General Ledger penerimaan itu dinilai ulang. Port
//! `stock/doctype/landed_cost_voucher/landed_cost_voucher.py`.
//!
//! Hanya Purchase Receipt yang didukung. Belum: Purchase Invoice (update_stock), Stock Entry, Subcontracting
//! Receipt, aset tetap, dimensi akuntansi wajib, biaya per proyek, dan pasangan akun "expenses added to stock".

use std::collections::HashMap;

use erp_stock_core::ledger::revalue_inwards;
use erp_transactions::buying_controller;
use erp_transactions::exchange::{Side, get_exchange_rate};
use frappe_core::document::{self, Controller};
use frappe_core::float::rounded;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::num::{Rounding, cint, flt};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result};

use crate::common::{Precision, decimal, flag, float, number, row_of, s, set, text, throw};
use crate::repost::repost;
use crate::{LandedCostItem, LandedCostVoucher, PurchaseReceipt};

const RECEIPT: &str = "Purchase Receipt";
const MANUAL: &str = "Distribute Manually";

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(flt(v)))
}

/// `absorb_rounding_difference`: sisa pembulatan diberikan ke baris terakhir lebih dulu, tanpa membuat biaya
/// baris berlawanan tanda dengan totalnya. `rows` adalah indeks baris yang boleh menampung.
pub fn absorb_rounding_difference(
    charges: &mut [f64],
    rows: &[usize],
    mut diff: f64,
    total: f64,
    precision: u32,
    rounding: Rounding,
) {
    let round = |v: f64| rounded(v, precision, rounding);
    let sign = if total < 0.0 { -1.0 } else { 1.0 };
    for &i in rows.iter().rev() {
        if diff == 0.0 {
            break;
        }
        let share = charges[i] * sign;
        let adjustment = if diff * sign > 0.0 {
            diff
        } else {
            sign * (diff * sign).max(-share)
        };
        charges[i] = round(charges[i] + adjustment);
        diff = round(diff - adjustment);
    }
}

/// `get_rows_following_the_basis_total`: baris yang tandanya sama dengan total dasar pembagian.
pub fn rows_following_the_total(basis: &[f64]) -> Vec<usize> {
    let sign = if basis.iter().sum::<f64>() < 0.0 {
        -1.0
    } else {
        1.0
    };
    (0..basis.len()).filter(|i| basis[*i] * sign >= 0.0).collect()
}

/// `set_applicable_charges_on_item`: bagi `total` menurut `basis` (amount atau qty tiap baris). `None` bila
/// total dasarnya nol.
pub fn distribute(
    basis: &[f64],
    total: f64,
    basis_precision: u32,
    precision: u32,
    rounding: Rounding,
) -> Option<Vec<f64>> {
    let basis_total = rounded(basis.iter().sum(), basis_precision, rounding);
    if basis_total == 0.0 {
        return None;
    }
    let per_unit = total / basis_total;
    let mut charges: Vec<f64> = basis
        .iter()
        .map(|b| rounded(b * per_unit, precision, rounding))
        .collect();
    let diff = rounded(total - charges.iter().sum::<f64>(), precision, rounding);
    absorb_rounding_difference(
        &mut charges,
        &rows_following_the_total(basis),
        diff,
        total,
        precision,
        rounding,
    );
    Some(charges)
}

impl LandedCostVoucher {
    fn based_on_qty(&self) -> bool {
        s(&self.distribute_charges_based_on) == "Qty"
    }

    /// Dasar pembagian tiap baris. Untuk "Distribute Manually" dipakai amount (untuk tanda).
    fn basis(&self) -> Vec<f64> {
        self.items
            .iter()
            .map(|r| float(if self.based_on_qty() { r.qty } else { r.amount }))
            .collect()
    }

    fn validate_receipts(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.purchase_receipts.is_empty() {
            return throw("Please enter Receipt Document");
        }
        let company = s(&self.company);
        for (i, row) in self.purchase_receipts.iter().enumerate() {
            let idx = i + 1;
            let kind = s(&row.receipt_document_type);
            if kind != RECEIPT {
                return throw(format!(
                    "Row {idx}: Landed Cost Voucher against {kind} is not supported yet"
                ));
            }
            let name = s(&row.receipt_document);
            let receipt = row_of(ctx, RECEIPT, name)?;
            if receipt.get("docstatus").map_or(0, |v| cint(v, 0)) != 1 {
                return throw(format!("Row {idx}: {RECEIPT} {name} must be submitted"));
            }
            let other = text(&receipt, "company");
            if other != company {
                return throw(format!(
                    "Row {idx}: {RECEIPT} {name} is linked to company {other}. Please select a document belonging to company {company}."
                ));
            }
        }
        for (i, item) in self.items.iter().enumerate() {
            let idx = i + 1;
            let Some(document) = set(&item.receipt_document) else {
                return throw("Item must be added using 'Get Items from Purchase Receipts' button");
            };
            if !self
                .purchase_receipts
                .iter()
                .any(|r| s(&r.receipt_document) == document)
            {
                return throw(format!(
                    "Item Row {idx}: {RECEIPT} {document} does not exist in above '{RECEIPT}' table"
                ));
            }
            if set(&item.cost_center).is_none() {
                return throw(format!(
                    "Row {idx}: Cost center is required for an item {}",
                    s(&item.item_code)
                ));
            }
            if let Some(detail) = set(&item.purchase_receipt_item) {
                let found = row_of(ctx, "Purchase Receipt Item", detail)?;
                if text(&found, "parent") != document {
                    return throw(format!(
                        "Row {idx}: {RECEIPT} Item {detail} does not exist in {RECEIPT} {document}"
                    ));
                }
            }
        }
        Ok(())
    }

    /// `validate_expense_accounts` dan `init_landed_taxes_and_totals`.
    fn set_charges(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let p = Precision::of(ctx);
        let company_name = s(&self.company).to_string();
        let company = row_of(ctx, "Company", &company_name)?;
        let currency = text(&company, "default_currency").to_string();
        let perpetual = flag(&company, "enable_perpetual_inventory");
        let date = self.posting_date.unwrap_or_else(|| ctx.now().date());
        let mut total = 0.0;
        for (i, tax) in self.taxes.iter_mut().enumerate() {
            let idx = i + 1;
            let account_name = s(&tax.expense_account).to_string();
            let account = row_of(ctx, "Account", &account_name)?;
            if !account_name.is_empty() {
                if matches!(text(&account, "account_type"), "Stock" | "Receivable" | "Payable")
                    || flag(&account, "is_group")
                {
                    return throw(format!(
                        "Row {idx}: Account <strong>{account_name}</strong> cannot be used for landed cost charges"
                    ));
                }
                if perpetual && text(&account, "company") != company_name {
                    return throw(format!(
                        "Row {idx}: Expense Account {account_name} does not belong to company {company_name}"
                    ));
                }
            }
            if set(&tax.account_currency).is_none() {
                let own = text(&account, "account_currency");
                tax.account_currency = Some(if own.is_empty() { &currency } else { own }.to_string());
            }
            if s(&tax.account_currency) == currency {
                tax.exchange_rate = decimal(1.0);
            } else if tax.exchange_rate.is_zero() {
                let rate = get_exchange_rate(ctx, s(&tax.account_currency), &currency, date, Side::Any)?;
                tax.exchange_rate = decimal(rate);
            }
            if tax.exchange_rate.is_zero() {
                return throw(format!("Row {idx}: Exchange Rate is mandatory"));
            }
            tax.amount = decimal(p.money(float(tax.amount)));
            tax.base_amount = decimal(p.money(float(tax.amount) * float(tax.exchange_rate)));
            total += float(tax.base_amount);
        }
        self.total_taxes_and_charges = decimal(total);
        Ok(())
    }

    /// `get_items_from_purchase_receipts`.
    pub fn get_items_from_purchase_receipts(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company = row_of(ctx, "Company", s(&self.company))?;
        let default_cost_center = text(&company, "cost_center").to_string();
        let mut items = Vec::new();
        for receipt in &self.purchase_receipts {
            let name = s(&receipt.receipt_document);
            if s(&receipt.receipt_document_type) != RECEIPT || name.is_empty() {
                continue;
            }
            let mut rows = ctx
                .store
                .find("Purchase Receipt Item", &[("parent", Value::from(name))])?;
            rows.sort_by_key(|r| r.get("idx").map_or(0, |v| cint(v, 0)));
            for row in rows {
                let code = text(&row, "item_code");
                let item = row_of(ctx, "Item", code)?;
                let fixed_asset = flag(&item, "is_fixed_asset");
                if !flag(&item, "is_stock_item") && !fixed_asset {
                    continue;
                }
                let cost_center = match text(&row, "cost_center") {
                    "" => default_cost_center.as_str(),
                    own => own,
                };
                let amount = |key: &str| decimal(num(&row, key));
                items.push(LandedCostItem {
                    item_code: Some(code.to_string()),
                    description: row.get("description").and_then(Value::as_str).map(str::to_string),
                    qty: amount("qty"),
                    rate: amount("base_net_rate"),
                    amount: amount("base_net_amount"),
                    cost_center: (!cost_center.is_empty()).then(|| cost_center.to_string()),
                    receipt_document_type: Some(RECEIPT.into()),
                    receipt_document: Some(name.to_string()),
                    purchase_receipt_item: Some(text(&row, "name").to_string()),
                    is_fixed_asset: fixed_asset,
                    ..LandedCostItem::default()
                });
            }
        }
        for (idx, item) in (1_i64..).zip(items.iter_mut()) {
            item.base.idx = idx;
        }
        self.items = items;
        Ok(())
    }

    fn set_applicable_charges(&mut self, ctx: &Ctx<'_>) -> Result<()> {
        if self.taxes.is_empty() || s(&self.distribute_charges_based_on) == MANUAL || self.items.is_empty() {
            return Ok(());
        }
        let p = Precision::of(ctx);
        let basis = self.basis();
        let basis_precision = if self.based_on_qty() {
            p.float_precision()
        } else {
            p.currency_precision()
        };
        let charges = distribute(
            &basis,
            float(self.total_taxes_and_charges),
            basis_precision,
            p.currency_precision(),
            ctx.numbers.rounding,
        );
        let Some(charges) = charges else {
            let (based_on, other) = if self.based_on_qty() {
                ("Qty", "Amount")
            } else {
                ("Amount", "Qty")
            };
            return throw(format!(
                "Total {based_on} of all items is zero. Set 'Distribute Charges Based On' to {other}."
            ));
        };
        for (item, charge) in self.items.iter_mut().zip(charges) {
            item.applicable_charges = decimal(charge);
        }
        Ok(())
    }

    /// `set_vendor_invoice_amounts`, total, dan `validate_vendor_invoice_claims`.
    fn set_vendor_invoices(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let p = Precision::of(ctx);
        let has_invoice = ctx.registry.has("Purchase Invoice");
        let own = self.base.name.clone();
        let mut total = 0.0;
        let mut claimed: Vec<(String, f64)> = Vec::new();
        for row in &mut self.vendor_invoices {
            let invoice = s(&row.vendor_invoice).to_string();
            if row.amount.is_zero() && has_invoice && !invoice.is_empty() {
                row.amount = decimal(p.money(unclaimed(ctx, &invoice, &own)?));
            }
            total += float(row.amount);
            match claimed.iter_mut().find(|(name, _)| *name == invoice) {
                Some((_, amount)) => *amount += float(row.amount),
                None => claimed.push((invoice, float(row.amount))),
            }
        }
        self.total_vendor_invoices_cost = decimal(total);
        if !has_invoice {
            return Ok(());
        }
        for (invoice, amount) in claimed {
            let left = unclaimed(ctx, &invoice, &own)?;
            if p.money(amount) > p.money(left) {
                return throw(format!(
                    "Claimed amount <strong>{amount}</strong> for Vendor Invoice <strong>{invoice}</strong> exceeds its unclaimed amount <strong>{left}</strong>"
                ));
            }
        }
        Ok(())
    }

    /// `validate_applicable_charges_for_item`: total biaya baris harus sama dengan total biaya.
    fn check_applicable_charges(&mut self, ctx: &Ctx<'_>) -> Result<()> {
        let p = Precision::of(ctx);
        let manual = s(&self.distribute_charges_based_on) == MANUAL;
        let based_on = s(&self.distribute_charges_based_on).to_lowercase();
        let mut charges: Vec<f64> = self.items.iter().map(|r| float(r.applicable_charges)).collect();
        let basis = self.basis();
        let total_basis: f64 = if manual {
            charges.iter().sum()
        } else {
            basis.iter().sum()
        };
        if total_basis == 0.0 {
            return throw(format!(
                "Total {based_on} for all items is zero, maybe you should change 'Distribute Charges Based On'"
            ));
        }
        let total = float(self.total_taxes_and_charges);
        let diff = p.money(total - charges.iter().sum::<f64>());
        if diff.abs() >= 2.0 / 10f64.powi(i32::try_from(p.currency_precision()).unwrap_or(2)) {
            return throw(
                "Total Applicable Charges in Purchase Receipt Items table must be same as Total Taxes and Charges",
            );
        }
        let rows = rows_following_the_total(&basis);
        absorb_rounding_difference(
            &mut charges,
            &rows,
            diff,
            total,
            p.currency_precision(),
            ctx.numbers.rounding,
        );
        let total_sign = if total < 0.0 { -1.0 } else { 1.0 };
        for (i, (item, charge)) in self.items.iter_mut().zip(&charges).enumerate() {
            let expected = if rows.contains(&i) {
                total_sign
            } else {
                -total_sign
            };
            if *charge * expected < 0.0 {
                let wrong = if expected > 0.0 { "negative" } else { "positive" };
                return throw(format!(
                    "Row {}: Applicable Charges for Item <strong>{}</strong> cannot be {wrong}",
                    i + 1,
                    s(&item.item_code)
                ));
            }
            item.applicable_charges = decimal(*charge);
        }
        Ok(())
    }

    /// `update_landed_cost` dan `update_claimed_landed_cost`.
    fn update_receipts(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut done: Vec<&str> = Vec::new();
        for row in &self.purchase_receipts {
            let name = s(&row.receipt_document);
            if !done.contains(&name) {
                revalue_receipt(ctx, name)?;
                done.push(name);
            }
        }
        if !ctx.registry.has("Purchase Invoice") {
            return Ok(());
        }
        for row in &self.vendor_invoices {
            let Some(invoice) = set(&row.vendor_invoice) else {
                continue;
            };
            let claimed = claimed_amount(ctx, invoice, "")?;
            store::set_value(
                ctx.store,
                "Purchase Invoice",
                invoice,
                &[("claimed_landed_cost_amount", number(decimal(claimed)))],
            )?;
        }
        Ok(())
    }
}

/// `get_claimed_landed_cost`: jumlah invoice yang sudah diklaim voucher submit selain `exclude`.
fn claimed_amount(ctx: &mut Ctx<'_>, invoice: &str, exclude: &str) -> Result<f64> {
    let filters = [
        ("vendor_invoice", Value::from(invoice)),
        ("docstatus", Value::from(1)),
    ];
    Ok(ctx
        .store
        .find("Landed Cost Vendor Invoice", &filters)?
        .iter()
        .filter(|r| text(r, "parent") != exclude)
        .map(|r| num(r, "amount"))
        .sum())
}

fn unclaimed(ctx: &mut Ctx<'_>, invoice: &str, own: &str) -> Result<f64> {
    let total = num(&row_of(ctx, "Purchase Invoice", invoice)?, "base_total");
    Ok(total - claimed_amount(ctx, invoice, own)?)
}

/// Biaya landed cost per baris penerimaan dari voucher submit.
fn charges_by_row(ctx: &mut Ctx<'_>, receipt: &str) -> Result<HashMap<String, f64>> {
    let filters = [
        ("receipt_document", Value::from(receipt)),
        ("docstatus", Value::from(1)),
    ];
    let mut out: HashMap<String, f64> = HashMap::new();
    for row in ctx.store.find("Landed Cost Item", &filters)? {
        *out.entry(text(&row, "purchase_receipt_item").to_string())
            .or_default() += num(&row, "applicable_charges");
    }
    Ok(out)
}

/// Hitung ulang `valuation_rate` satu Purchase Receipt dari voucher submit, lalu nilai ulang ledgernya.
fn revalue_receipt(ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
    let mut receipt: PurchaseReceipt = document::get(ctx, name)?;
    let charges = charges_by_row(ctx, name)?;
    for row in &mut receipt.items {
        row.landed_cost_voucher_amount = decimal(charges.get(&row.base.name).copied().unwrap_or(0.0));
    }
    let mut doc = serde_json::to_value(&receipt)?;
    buying_controller::update_valuation_rate(ctx, RECEIPT, &mut doc)?;
    let receipt: PurchaseReceipt = serde_json::from_value(doc)?;

    let mut rates = HashMap::new();
    for row in &receipt.items {
        let rate = decimal(float(row.valuation_rate));
        store::set_value(
            ctx.store,
            "Purchase Receipt Item",
            &row.base.name,
            &[
                (
                    "landed_cost_voucher_amount",
                    number(row.landed_cost_voucher_amount),
                ),
                ("item_tax_amount", number(row.item_tax_amount)),
                ("valuation_rate", number(rate)),
            ],
        )?;
        rates.insert(row.base.name.clone(), float(rate));
        // `update_rate_in_serial_no_for_non_asset_items`
        if let Some(bundle) = set(&row.serial_and_batch_bundle) {
            for entry in ctx
                .store
                .find("Serial and Batch Entry", &[("parent", Value::from(bundle))])?
            {
                let serial = text(&entry, "serial_no");
                if !serial.is_empty() {
                    store::set_value(ctx.store, "Serial No", serial, &[("purchase_rate", number(rate))])?;
                }
            }
        }
    }
    let mut vouchers = vec![(RECEIPT.to_string(), name.to_string())];
    vouchers.extend(revalue_inwards(ctx, RECEIPT, name, &rates)?);
    repost(ctx, &vouchers)
}

/// Satu baris kredit GL landed cost sebuah baris penerimaan.
#[derive(Debug, Clone)]
pub(crate) struct Charge {
    pub(crate) account: String,
    pub(crate) cost_center: String,
    pub(crate) project: String,
    /// Dalam mata uang akun.
    pub(crate) amount: f64,
    pub(crate) base_amount: f64,
}

/// `get_item_account_wise_lcv_entries`: biaya per (baris penerimaan, akun beban).
pub(crate) fn account_wise_charges(ctx: &mut Ctx<'_>, receipt: &str) -> Result<HashMap<String, Vec<Charge>>> {
    let mut out: HashMap<String, Vec<Charge>> = HashMap::new();
    if !ctx.registry.has(LandedCostVoucher::DOCTYPE) {
        return Ok(out);
    }
    let filters = [
        ("receipt_document", Value::from(receipt)),
        ("docstatus", Value::from(1)),
    ];
    let mut vouchers: Vec<String> = ctx
        .store
        .find("Landed Cost Purchase Receipt", &filters)?
        .iter()
        .map(|r| text(r, "parent").to_string())
        .collect();
    vouchers.sort();
    vouchers.dedup();
    for name in vouchers {
        let voucher: LandedCostVoucher = document::get(ctx, &name)?;
        if voucher.base.docstatus != DocStatus::Submitted {
            continue;
        }
        let basis: Vec<f64> = if s(&voucher.distribute_charges_based_on) == MANUAL {
            voucher
                .items
                .iter()
                .map(|r| float(r.applicable_charges))
                .collect()
        } else {
            voucher.basis()
        };
        let total: f64 = basis.iter().sum();
        for (item, part) in voucher.items.iter().zip(&basis) {
            if s(&item.receipt_document) != receipt {
                continue;
            }
            let charges = out.entry(s(&item.purchase_receipt_item).to_string()).or_default();
            for tax in &voucher.taxes {
                let account = s(&tax.expense_account);
                let cost_center = set(&tax.cost_center).unwrap_or_else(|| s(&item.cost_center));
                let project = s(&tax.project);
                let at = match charges.iter().position(|c| {
                    c.account == account && c.cost_center == cost_center && c.project == project
                }) {
                    Some(at) => at,
                    None => {
                        charges.push(Charge {
                            account: account.to_string(),
                            cost_center: cost_center.to_string(),
                            project: project.to_string(),
                            amount: 0.0,
                            base_amount: 0.0,
                        });
                        charges.len() - 1
                    }
                };
                if total > 0.0 {
                    charges[at].amount += float(tax.amount) * part / total;
                    charges[at].base_amount += float(tax.base_amount) * part / total;
                } else {
                    let rate = match float(tax.exchange_rate) {
                        r if r != 0.0 => r,
                        _ => 1.0,
                    };
                    charges[at].amount += float(item.applicable_charges) / rate;
                    charges[at].base_amount += float(item.applicable_charges);
                }
            }
        }
    }
    Ok(out)
}

impl Controller for LandedCostVoucher {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.validate_receipts(ctx)?;
        self.set_charges(ctx)?;
        if self.items.is_empty() {
            self.get_items_from_purchase_receipts(ctx)?;
        }
        self.set_applicable_charges(ctx)?;
        self.set_vendor_invoices(ctx)
    }

    fn before_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.check_applicable_charges(ctx)
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.update_receipts(ctx)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.update_receipts(ctx)
    }
}
