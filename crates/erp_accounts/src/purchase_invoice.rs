//! Purchase Invoice (ACC-05-026, sebagian): pembelian tanpa stok. Port bagian inti
//! `accounts/doctype/purchase_invoice/purchase_invoice.py` dan `services/gl_composer.py`.
//!
//! Submit memposting utang (kredit), beban per item dan pajak (debit, atau kredit untuk `Deduct`), dan selisih
//! pembulatan; Payment Ledger menghitung `outstanding_amount`.
//!
//! Belum (ditolak atau tidak dikerjakan): `update_stock`, `is_paid`, retur, uang muka, write off, pajak
//! `Valuation`, pemotongan pajak, aset, deferred expense, transfer internal, Purchase Order/Receipt, price list
//! otomatis, payment schedule.

use erp_accounts_core::general_ledger::validate_accounting_period_on_doc_save;
use erp_accounts_core::general_ledger::{Posting, PostingOptions, make_gl_entries, reverse_gl_entries};
use erp_accounts_core::masters::validate_account_head;
use erp_transactions::accounts_controller;
use erp_transactions::order_links::{
    PI_PO, PI_PR, apply, refresh, require_fulfilment_link, to_rows, validate,
};
use erp_transactions::set_missing::set_missing_values;
use erp_transactions::taxes_and_totals::{Document, ItemWiseTax, Settings, calculate};
use frappe_core::document::Controller;
use frappe_core::format::money_in_words;
use frappe_core::meta::DocStatus;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::{self, Map, Value, json as object};
use frappe_core::num::flt;
use frappe_core::{Ctx, Result, single, store};

use crate::PurchaseInvoice;
use crate::bank::remove_from_bank_transaction;
use crate::budget::validate_posted_expenses;
use crate::common::{
    Money, Side, Voucher, clear_unset_prices, decimal, flag, float, json, row_of, s, set, text, through_json,
    throw,
};
use crate::sales_invoice::{invoice_status, party_total, refresh_status};

impl PurchaseInvoice {
    /// `validate_auto_set_posting_time`.
    fn set_posting_date(&mut self, ctx: &Ctx<'_>) {
        if !self.set_posting_time || self.posting_date.is_none() {
            let now = ctx.now();
            self.posting_date = Some(now.date());
            self.posting_time = Some(now.time());
        }
    }

    /// Pihak, akun, dan order yang uang mukanya boleh dipakai invoice ini.
    fn advance_target(&self) -> crate::advances::Target {
        let mut orders: Vec<String> = self
            .items
            .iter()
            .filter_map(|i| set(&i.purchase_order).map(str::to_string))
            .collect();
        orders.sort();
        orders.dedup();
        crate::advances::Target {
            company: s(&self.company).to_string(),
            party_type: "Supplier",
            party: s(&self.supplier).to_string(),
            account: s(&self.credit_to).to_string(),
            orders,
        }
    }

    /// `set_advances`: isi tabel `advances` dari uang muka terbuka. Totalnya harus sudah dihitung.
    pub fn set_advances(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.advances.clear();
        if self.is_return {
            return Ok(());
        }
        let target = self.advance_target();
        crate::advances::check_currency(ctx, &target)?;
        let total = if self.base_rounded_total.is_zero() {
            self.base_grand_total
        } else {
            self.base_rounded_total
        };
        let limit = float(total) - float(self.base_write_off_amount);
        let open = !self.only_include_allocated_payments;
        let rows = crate::advances::allocate(ctx, &target, open, limit)?;
        self.advances = serde_json::from_value(Value::Array(rows))?;
        Ok(())
    }

    fn apply_advances(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.is_return || self.advances.is_empty() {
            return Ok(());
        }
        let target = self.advance_target();
        crate::advances::check_currency(ctx, &target)?;
        let rows = to_rows(&self.advances)?;
        crate::advances::apply(ctx, &target, "Purchase Invoice", &self.base.name, &rows)
    }

    fn reject_unsupported(&self) -> Result<()> {
        for (used, what) in [
            (self.update_stock, "Update Stock"),
            (
                self.is_return && self.items.iter().any(|i| i.enable_deferred_expense),
                "Return of a deferred item",
            ),
            (self.apply_tds, "Tax Withholding"),
            (self.items.iter().any(|i| i.is_fixed_asset), "Fixed Asset"),
            (
                self.items
                    .iter()
                    .any(|i| set(&i.item_tax_template).is_some() && set(&i.item_tax_rate).is_none()),
                "Item Tax Template without item_tax_rate",
            ),
            (
                self.taxes.iter().any(|t| !matches!(s(&t.category), "" | "Total")),
                "Valuation tax",
            ),
        ] {
            if used {
                return throw(format!("{what} is not supported yet for Purchase Invoice"));
            }
        }
        Ok(())
    }

    fn set_defaults(&mut self, ctx: &mut Ctx<'_>) -> Result<String> {
        let Some(company_name) = set(&self.company).map(str::to_string) else {
            return throw("Company is required");
        };
        let company = row_of(ctx, "Company", &company_name)?;
        let company_currency = text(&company, "default_currency").to_string();
        if set(&self.supplier).is_none() {
            return throw("Supplier is required");
        }
        if self.items.is_empty() {
            return throw("Items table cannot be empty");
        }
        let default = |field: &str| Some(text(&company, field).to_string()).filter(|v| !v.is_empty());
        if set(&self.currency).is_none() {
            self.currency = Some(company_currency.clone());
        }
        if s(&self.currency) == company_currency {
            self.conversion_rate = 1.into();
        } else if self.conversion_rate.is_zero() {
            return throw("Conversion Rate is required");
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
        if self.due_date.is_none() {
            self.due_date = self.posting_date;
        }
        if self.due_date < self.posting_date {
            return throw("Due Date cannot be before Posting Date");
        }
        if set(&self.is_opening).is_none() {
            self.is_opening = Some("No".into());
        }
        if set(&self.credit_to).is_none() {
            self.credit_to = default("default_payable_account");
        }
        let Some(credit_to) = set(&self.credit_to) else {
            return throw("Credit To account is required");
        };
        // validate_credit_to_acc
        let account = row_of(ctx, "Account", credit_to)?;
        if text(&account, "company") != company_name {
            return throw(format!(
                "Credit To account {credit_to} does not belong to company {company_name}"
            ));
        }
        if text(&account, "report_type") != "Balance Sheet" {
            return throw("Please ensure that the Credit To account is a Balance Sheet account.");
        }
        if text(&account, "account_type") != "Payable" || flag(&account, "is_group") {
            return throw(format!(
                "Please ensure that the Credit To account {credit_to} is a Payable account."
            ));
        }
        let party_currency = match text(&account, "account_currency") {
            "" => company_currency.clone(),
            c => c.to_string(),
        };
        if party_currency != company_currency && party_currency != s(&self.currency) {
            return throw(format!(
                "Party Account {credit_to} currency ({party_currency}) and document currency ({}) should be same",
                s(&self.currency)
            ));
        }
        self.party_account_currency = Some(party_currency);
        // nomor tagihan supplier tidak boleh ganda
        if let Some(bill_no) = set(&self.bill_no) {
            let filters = [
                ("bill_no", Value::from(bill_no)),
                ("supplier", Value::from(s(&self.supplier))),
                ("docstatus", Value::from(1)),
            ];
            let check = ctx.registry.has("Accounts Settings")
                && frappe_core::num::cint(
                    &single::get_value(ctx, "Accounts Settings", "check_supplier_invoice_uniqueness")?,
                    0,
                ) != 0;
            if check {
                if let Some(other) = ctx
                    .store
                    .find("Purchase Invoice", &filters)?
                    .iter()
                    .find(|r| text(r, "name") != self.base.name)
                {
                    return throw(format!(
                        "Supplier Invoice No exists in Purchase Invoice {}",
                        text(other, "name")
                    ));
                }
            }
        }
        let expense = default("default_expense_account");
        let not_billed = default("stock_received_but_not_billed");
        let perpetual = flag(&company, "enable_perpetual_inventory");
        // cost center header dibiarkan kosong seperti Python; hanya baris yang memakai bawaan Company
        let cost_center = set(&self.cost_center)
            .map(str::to_string)
            .or_else(|| default("cost_center"));
        for (i, item) in self.items.iter_mut().enumerate() {
            let mut stock_item = false;
            if let Some(code) = set(&item.item_code) {
                let Some(row) = store::get(ctx.store, "Item", code)? else {
                    return throw(format!("Row #{}: Item {code} not found.", i + 1));
                };
                stock_item = flag(&row, "is_stock_item");
                if set(&item.item_name).is_none() {
                    item.item_name = Some(text(&row, "item_name").to_string());
                }
                if set(&item.stock_uom).is_none() {
                    item.stock_uom = Some(text(&row, "stock_uom").to_string()).filter(|v| !v.is_empty());
                }
            }
            if set(&item.uom).is_none() {
                item.uom.clone_from(&item.stock_uom);
            }
            if item.conversion_factor.is_zero() {
                item.conversion_factor = 1.into();
            }
            item.stock_qty = item.qty * item.conversion_factor;
            if item.qty.is_zero() {
                return throw(format!("Row #{}: Quantity cannot be zero", i + 1));
            }
            if item.qty.is_sign_negative() && !self.is_return {
                return throw(format!("Row #{}: Quantity must be positive", i + 1));
            }
            // `set_expense_account`: item stok pada perpetual inventory selalu ke Stock Received But Not Billed,
            // apa pun akun kiriman klien; kalau tidak, akun itu tidak pernah nol dan biaya tercatat dua kali.
            if stock_item && perpetual && set(&self.is_opening) != Some("Yes") {
                if not_billed.is_none() {
                    return throw("Please set Stock Received But Not Billed account in Company");
                }
                item.expense_account.clone_from(&not_billed);
            } else if set(&item.expense_account).is_none() {
                item.expense_account.clone_from(&expense);
            }
            if set(&item.cost_center).is_none() {
                item.cost_center.clone_from(&cost_center);
            }
            let Some(account) = set(&item.expense_account) else {
                return throw(format!("Row #{}: Expense Account is required", i + 1));
            };
            validate_account_head(ctx, i + 1, account, &company_name, "Expense")?;
        }
        for (i, tax) in self.taxes.iter().enumerate() {
            validate_account_head(
                ctx,
                i + 1,
                s(&tax.account_head),
                &company_name,
                "Taxes and Charges",
            )?;
        }
        Ok(company_currency)
    }

    /// Rincian pajak per item (tidak disimpan): dihitung ulang dari salinan dokumen.
    pub(crate) fn item_wise_taxes(&self, ctx: &mut Ctx<'_>) -> Result<Vec<ItemWiseTax>> {
        let company = row_of(ctx, "Company", s(&self.company))?;
        let currency = company.get("default_currency").and_then(Value::as_str);
        self.clone().calculate(ctx, currency.unwrap_or(""))
    }

    fn calculate(&mut self, ctx: &mut Ctx<'_>, company_currency: &str) -> Result<Vec<ItemWiseTax>> {
        let mut settings = Settings {
            company_currency: company_currency.to_string(),
            rounding: ctx.numbers.rounding,
            currency_precision: Money::of(ctx).precision,
            float_precision: ctx.numbers.float_precision.filter(|p| *p > 0).unwrap_or(3),
            saving: true,
            ..Settings::default()
        };
        if ctx.registry.has("Accounts Settings") {
            let row_wise = single::get_value(ctx, "Accounts Settings", "round_row_wise_tax")?;
            settings.round_row_wise_tax = frappe_core::num::cint(&row_wise, 0) != 0;
        }
        if ctx.registry.has("Currency") {
            let currency = row_of(ctx, "Currency", s(&self.currency))?;
            settings.smallest_currency_fraction_value = currency
                .get("smallest_currency_fraction_value")
                .map_or(0.0, |v| float(flt(v)));
        }
        let mut items = Vec::new();
        for item in &self.items {
            let mut row = Map::new();
            macro_rules! read {
                ($($field:ident),*) => {$( row.insert(stringify!($field).into(), json(float(item.$field))); )*};
            }
            item_fields!(read);
            row.insert("margin_type".into(), Value::from(s(&item.margin_type)));
            if let Some(rates) = set(&item.item_tax_rate) {
                row.insert("item_tax_rate".into(), serde_json::from_str(rates)?);
            }
            items.push(Value::Object(row));
        }
        let taxes: Vec<Value> = self
            .taxes
            .iter()
            .map(|tax| {
                let charge = s(&tax.charge_type);
                let row_id: usize = s(&tax.row_id).parse().unwrap_or(0);
                object!({
                    "charge_type": if charge.is_empty() { "Actual" } else { charge },
                    "row_id": (row_id > 0).then_some(row_id),
                    "account_head": s(&tax.account_head),
                    "rate": float(tax.rate),
                    "tax_amount": float(tax.tax_amount),
                    "category": "Total",
                    "add_deduct_tax": if s(&tax.add_deduct_tax) == "Deduct" { "Deduct" } else { "Add" },
                    "included_in_print_rate": tax.included_in_print_rate,
                    "dont_recompute_tax": tax.dont_recompute_tax,
                })
            })
            .collect();
        let mut document: Document = serde_json::from_value(object!({
            "doctype": "Purchase Invoice",
            "currency": s(&self.currency),
            "party_account_currency": s(&self.party_account_currency),
            "conversion_rate": float(self.conversion_rate),
            "items": items,
            "taxes": taxes,
            "apply_discount_on": s(&self.apply_discount_on),
            "additional_discount_percentage": float(self.additional_discount_percentage),
            "discount_amount": float(self.discount_amount),
            "disable_rounded_total": self.disable_rounded_total,
            "is_return": self.is_return,
            "return_against": s(&self.return_against),
            "update_outstanding_for_self": self.update_outstanding_for_self,
            "paid_amount": float(self.paid_amount),
            "base_paid_amount": float(self.base_paid_amount),
            "write_off_amount": float(self.write_off_amount),
            "advances": self.advances.iter().map(|a| float(a.allocated_amount)).collect::<Vec<f64>>(),
        }))?;
        calculate(&mut document, &settings)?;
        for (item, out) in self.items.iter_mut().zip(&document.items) {
            macro_rules! write {
                ($($field:ident),*) => {$( item.$field = decimal(out.$field); )*};
            }
            item_fields!(write);
            item.item_tax_amount = decimal(out.item_tax_amount);
        }
        for (tax, out) in self.taxes.iter_mut().zip(&document.taxes) {
            macro_rules! write_tax {
                ($($field:ident),*) => {$( tax.$field = decimal(out.$field); )*};
            }
            write_tax!(
                tax_amount,
                tax_amount_after_discount_amount,
                net_amount,
                total,
                base_tax_amount,
                base_tax_amount_after_discount_amount,
                base_net_amount,
                base_total
            );
        }
        macro_rules! write_totals {
            ($($field:ident),*) => {$( self.$field = decimal(document.$field); )*};
        }
        total_fields!(write_totals);
        self.total_advance = decimal(document.total_advance);
        self.base_write_off_amount = decimal(document.base_write_off_amount);
        write_totals!(
            taxes_and_charges_added,
            taxes_and_charges_deducted,
            base_taxes_and_charges_added,
            base_taxes_and_charges_deducted
        );
        Ok(std::mem::take(&mut document.item_wise_tax_details))
    }

    /// `build_gl_map`: utang, beban per item, pajak, dan pembulatan.
    pub fn gl_map(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Posting>> {
        let company = s(&self.company).to_string();
        let company_row = row_of(ctx, "Company", &company)?;
        let company_currency = text(&company_row, "default_currency").to_string();
        let money = Money::of(ctx);
        let currency = s(&self.currency).to_string();
        let supplier = s(&self.supplier).to_string();
        let remarks = set(&self.remarks).map_or_else(
            || match set(&self.bill_no) {
                Some(bill) => format!("Against Supplier Invoice {bill}"),
                None => "No Remarks".to_string(),
            },
            str::to_string,
        );
        let voucher = Voucher {
            doctype: "Purchase Invoice",
            name: &self.base.name,
            company: &company,
            posting_date: self.posting_date.unwrap_or_else(|| ctx.now().date()),
            remarks: &remarks,
            is_opening: set(&self.is_opening).unwrap_or("No"),
        };
        let transaction = (currency.as_str(), float(self.conversion_rate));
        let pick = |account_currency: &str, base: f64, amount: f64| {
            if account_currency == company_currency {
                base
            } else {
                amount
            }
        };
        let account_currency = |ctx: &mut Ctx<'_>, account: &str| -> Result<String> {
            let row = row_of(ctx, "Account", account)?;
            let own = match text(&row, "account_currency") {
                "" => company_currency.clone(),
                c => c.to_string(),
            };
            if own != company_currency && own != currency {
                return throw(format!(
                    "Account: {account} with currency: {own} can not be selected"
                ));
            }
            Ok(own)
        };
        let mut gl_map: Vec<Posting> = Vec::new();

        let rounded = !self.rounding_adjustment.is_zero() && !self.rounded_total.is_zero();
        let grand = float(if rounded {
            self.rounded_total
        } else {
            self.grand_total
        });
        let base_rounded = !self.base_rounding_adjustment.is_zero() && !self.base_rounded_total.is_zero();
        let base_grand = money.flt(float(if base_rounded {
            self.base_rounded_total
        } else {
            self.base_grand_total
        }));
        if grand != 0.0 {
            let party_currency = s(&self.party_account_currency);
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account: s(&self.credit_to),
                    against: s(&self.against_expense_account),
                    account_currency: party_currency,
                    base: -base_grand,
                    in_account: -pick(party_currency, base_grand, grand),
                    in_transaction: -grand,
                },
                transaction,
            )?;
            entry.party_type = Some("Supplier".into());
            entry.party = Some(supplier.clone());
            entry.due_date = self.due_date;
            entry.against_voucher = Some(self.outstanding_voucher());
            entry.against_voucher_type = Some("Purchase Invoice".into());
            entry.cost_center.clone_from(&self.cost_center);
            gl_map.push(entry.into());
        }
        for item in &self.items {
            let base = money.flt(float(item.base_net_amount));
            if base == 0.0 {
                continue;
            }
            let amount = money.flt(float(item.net_amount));
            let account = if item.enable_deferred_expense {
                s(&item.deferred_expense_account)
            } else {
                s(&item.expense_account)
            };
            let own = account_currency(ctx, account)?;
            let ctx_rounding = money.rounding;
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account,
                    against: &supplier,
                    account_currency: &own,
                    base,
                    // `set_balance_in_account_currency`: akun valuta asing memakai `flt(base / kurs, 2)`
                    in_account: pick(
                        &own,
                        base,
                        frappe_core::float::rounded(base / float(self.conversion_rate), 2, ctx_rounding),
                    ),
                    in_transaction: amount,
                },
                transaction,
            )?;
            entry.cost_center.clone_from(&item.cost_center);
            gl_map.push(entry.into());
        }
        for tax in &self.taxes {
            let base = money.flt(float(tax.base_tax_amount_after_discount_amount));
            if base == 0.0 {
                continue;
            }
            let amount = money.flt(float(tax.tax_amount_after_discount_amount));
            let sign = if s(&tax.add_deduct_tax) == "Deduct" {
                -1.0
            } else {
                1.0
            };
            let account = s(&tax.account_head);
            let own = account_currency(ctx, account)?;
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account,
                    against: &supplier,
                    account_currency: &own,
                    base: sign * base,
                    in_account: sign * pick(&own, base, amount),
                    in_transaction: sign * amount,
                },
                transaction,
            )?;
            entry.cost_center = set(&tax.cost_center)
                .or_else(|| set(&self.cost_center))
                // baris pajak tanpa cost center: bawaan Company (Python: default field `:Company`)
                .or_else(|| Some(text(&company_row, "cost_center")).filter(|c| !c.is_empty()))
                .map(str::to_string);
            gl_map.push(entry.into());
        }
        // make_payment_gl_entries dan make_write_off_gl_entry: keduanya melunasi utang
        let party_currency = s(&self.party_account_currency);
        let paid = self.is_paid && !self.paid_amount.is_zero();
        let settlements = [
            (
                set(&self.cash_bank_account).filter(|_| paid),
                (float(self.paid_amount), float(self.base_paid_amount)),
                set(&self.cost_center),
            ),
            (
                set(&self.write_off_account).filter(|_| !self.write_off_amount.is_zero()),
                (float(self.write_off_amount), float(self.base_write_off_amount)),
                set(&self.cost_center).or_else(|| set(&self.write_off_cost_center)),
            ),
        ];
        for (account, (amount, base), center) in settlements {
            let Some(account) = account else {
                continue;
            };
            let own = account_currency(ctx, account)?;
            let base = money.flt(base);
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account: s(&self.credit_to),
                    against: account,
                    account_currency: party_currency,
                    base,
                    in_account: pick(party_currency, base, amount),
                    in_transaction: amount,
                },
                transaction,
            )?;
            entry.party_type = Some("Supplier".into());
            entry.party = Some(supplier.clone());
            entry.against_voucher = Some(self.base.name.clone());
            entry.against_voucher_type = Some("Purchase Invoice".into());
            entry.cost_center.clone_from(&self.cost_center);
            gl_map.push(entry.into());
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account,
                    against: &supplier,
                    account_currency: &own,
                    base: -base,
                    in_account: -pick(&own, base, amount),
                    in_transaction: -amount,
                },
                transaction,
            )?;
            entry.cost_center = center.map(str::to_string);
            gl_map.push(entry.into());
        }
        if !self.rounding_adjustment.is_zero() && !self.base_rounding_adjustment.is_zero() {
            let account = text(&company_row, "round_off_account").to_string();
            let center = text(&company_row, "round_off_cost_center").to_string();
            if account.is_empty() {
                return throw(format!(
                    "Please mention 'Round Off Account' in Company: {company}"
                ));
            }
            let own = account_currency(ctx, &account)?;
            let base = money.flt(float(self.base_rounding_adjustment));
            let amount = money.flt(float(self.rounding_adjustment));
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account: &account,
                    against: &supplier,
                    account_currency: &own,
                    base,
                    in_account: pick(&own, base, amount),
                    in_transaction: amount,
                },
                transaction,
            )?;
            entry.cost_center = set(&self.cost_center)
                .map(str::to_string)
                .or_else(|| Some(center).filter(|c| !c.is_empty()));
            gl_map.push(entry.into());
        }
        Ok(gl_map)
    }

    fn payable_total(&self) -> f64 {
        party_total(
            s(&self.party_account_currency) != s(&self.currency),
            (float(self.grand_total), float(self.rounded_total)),
            (float(self.base_grand_total), float(self.base_rounded_total)),
        )
    }
}

impl PurchaseInvoice {
    /// Voucher yang outstanding-nya diubah entri utang.
    fn outstanding_voucher(&self) -> String {
        match set(&self.return_against) {
            Some(against) if self.is_return && !self.update_outstanding_for_self => against.to_string(),
            _ => self.base.name.clone(),
        }
    }

    fn validate_return(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(against) = set(&self.return_against).map(str::to_string) else {
            return Ok(());
        };
        let lines: Vec<crate::returns::Line> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                (
                    i + 1,
                    s(&item.item_code).to_string(),
                    s(&item.purchase_invoice_item).to_string(),
                    float(item.qty),
                    float(item.conversion_factor),
                )
            })
            .collect();
        let doc = crate::returns::Return {
            doctype: Self::DOCTYPE,
            name: &self.base.name,
            against: &against,
            company: s(&self.company),
            party: s(&self.supplier),
            posting_date: self.posting_date,
            currency: s(&self.currency),
            conversion_rate: float(self.conversion_rate),
        };
        crate::returns::validate(ctx, &doc, &lines)?;
        let total = if self.rounded_total.is_zero() {
            self.grand_total
        } else {
            self.rounded_total
        };
        if !self.update_outstanding_for_self
            && !self.is_paid
            && crate::returns::exceeds_outstanding(ctx, Self::DOCTYPE, &against, float(total))?
        {
            self.update_outstanding_for_self = true;
        }
        Ok(())
    }

    /// `validate_cash`, `validate_write_off_account`, `_cost_center`, `_amount`.
    fn validate_payment_and_write_off(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let total = if self.rounded_total.is_zero() {
            self.grand_total
        } else {
            self.rounded_total
        };
        if self.is_paid {
            if set(&self.cash_bank_account).is_none() && !self.paid_amount.is_zero() {
                return throw("Cash or Bank Account is mandatory for making payment entry");
            }
            if float(self.paid_amount) + float(self.write_off_amount) - float(total) > 0.001 {
                return throw("Paid amount + Write Off Amount can not be greater than Grand Total");
            }
        }
        let company = s(&self.company);
        let Some(account) = set(&self.write_off_account) else {
            if !self.write_off_amount.is_zero() {
                return throw("Please enter Write Off Account");
            }
            return Ok(());
        };
        let row = row_of(ctx, "Account", account)?;
        if text(&row, "report_type") != "Profit and Loss"
            || crate::common::flag(&row, "is_group")
            || text(&row, "company") != company
        {
            return throw("Please enter a valid Write Off Account");
        }
        if let Some(center) = set(&self.write_off_cost_center) {
            let row = row_of(ctx, "Cost Center", center)?;
            if crate::common::flag(&row, "is_group") || text(&row, "company") != company {
                return throw("Please enter a valid Write Off Cost Center");
            }
        }
        if float(self.write_off_amount).abs() > float(total).abs() {
            return throw(format!("Write Off Amount cannot be greater than {total}"));
        }
        Ok(())
    }

    /// Jumlah tertagih di order dan dokumen Purchase Receipt, serta statusnya.
    fn apply_links(&self, ctx: &mut Ctx<'_>, submitting: bool) -> Result<()> {
        let lines = to_rows(&self.items)?;
        apply(ctx, &self.base.name, submitting, &lines, &[PI_PO, PI_PR])?;
        let mut done: Vec<&str> = Vec::new();
        for line in &lines {
            let name = line.get("purchase_receipt").and_then(Value::as_str).unwrap_or("");
            if !name.is_empty() && !done.contains(&name) {
                done.push(name);
                refresh(ctx, "Purchase Receipt", name)?;
            }
        }
        Ok(())
    }
}

impl Controller for PurchaseInvoice {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &["GL Entry", "Payment Ledger Entry", "Stock Ledger Entry"]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        validate_accounting_period_on_doc_save(ctx, Self::DOCTYPE, s(&self.company), self.posting_date)?;
        self.reject_unsupported()?;
        // `AccountsController.validate`: `set_missing_values`, hitung, lalu validasi bersama (price list, tahun
        // buku, pajak, jadwal pembayaran termasuk dari Order, pihak, letter head, Pricing Rule transaksi)
        self.set_posting_date(ctx);
        through_json(self, |doc| {
            clear_unset_prices(doc);
            set_missing_values(ctx, Self::DOCTYPE, doc, true)
        })?;
        let company_currency = self.set_defaults(ctx)?;
        if !self.is_paid {
            self.paid_amount = 0.into();
        }
        self.base_paid_amount =
            decimal(Money::of(ctx).flt(float(self.paid_amount) * float(self.conversion_rate)));
        if self.allocate_advances_automatically {
            self.advances.clear();
            self.calculate(ctx, &company_currency)?;
            self.set_advances(ctx)?;
        }
        self.calculate(ctx, &company_currency)?;
        self.validate_payment_and_write_off(ctx)?;
        for (i, item) in self.items.iter_mut().enumerate() {
            let row = crate::deferred::ServiceRow {
                idx: i + 1,
                item: (Self::DOCTYPE, &item.base.name),
                enabled: item.enable_deferred_expense,
                start: item.service_start_date,
                end: item.service_end_date,
                stop: item.service_stop_date,
            };
            let on = (s(&self.company), Self::DOCTYPE);
            let account = &mut item.deferred_expense_account;
            crate::deferred::validate_row(ctx, &row, self.posting_date, on, account)?;
        }
        through_json(self, |doc| {
            accounts_controller::validate(ctx, Self::DOCTYPE, doc, &company_currency)
        })?;
        if self.is_return {
            self.validate_return(ctx)?;
        }
        let lines = to_rows(&self.items)?;
        let header = (s(&self.company), s(&self.currency), s(&self.supplier));
        if !self.is_return {
            validate(ctx, header, &lines, &[PI_PO, PI_PR])?;
            require_fulfilment_link(
                ctx,
                &lines,
                PI_PO,
                "Purchase Receipt Item",
                "pr_detail",
                "purchase_order_item",
            )?;
        }
        let mut against: Vec<&str> = Vec::new();
        for item in &self.items {
            if let Some(account) = set(&item.expense_account) {
                if !against.contains(&account) {
                    against.push(account);
                }
            }
        }
        self.against_expense_account = Some(against.join(","));
        let shown = if self.rounded_total.is_zero() {
            self.grand_total
        } else {
            self.rounded_total
        };
        self.in_words = Some(money_in_words(ctx, shown, self.currency.as_deref())?);
        let status = match self.base.docstatus {
            DocStatus::Draft => "Draft",
            DocStatus::Cancelled => "Cancelled",
            DocStatus::Submitted => invoice_status(
                float(self.outstanding_amount),
                self.payable_total(),
                self.due_date,
                ctx.now().date(),
            ),
        };
        self.status = Some(status.into());
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let gl_map = self.gl_map(ctx)?;
        make_gl_entries(ctx, gl_map, PostingOptions::default())?;
        validate_posted_expenses(ctx, "Purchase Invoice", &self.base.name)?;
        self.apply_advances(ctx)?;
        refresh_status(ctx, "Purchase Invoice", &self.base.name)?;
        if self.is_return {
            if let Some(against) = set(&self.return_against) {
                return refresh_status(ctx, "Purchase Invoice", against);
            }
            return Ok(());
        }
        self.apply_links(ctx, true)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        remove_from_bank_transaction(ctx, "Purchase Invoice", &self.base.name)?;
        let company = s(&self.company);
        crate::unreconcile::unlink_on_cancel(ctx, company, "Purchase Invoice", &self.base.name)?;
        reverse_gl_entries(
            ctx,
            "Purchase Invoice",
            &self.base.name,
            PostingOptions::default(),
        )?;
        store::set_value(
            ctx.store,
            "Purchase Invoice",
            &self.base.name,
            &[("status", Value::from("Cancelled"))],
        )?;
        if self.is_return {
            if let Some(against) = set(&self.return_against) {
                return refresh_status(ctx, "Purchase Invoice", against);
            }
            return Ok(());
        }
        self.apply_links(ctx, false)
    }
}
