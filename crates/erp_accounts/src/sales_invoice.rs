//! Sales Invoice (ACC-05-029, sebagian): penjualan biasa tanpa stok. Port bagian inti
//! `accounts/doctype/sales_invoice/sales_invoice.py` dan `services/gl_composer.py`, dengan perhitungan dari
//! `erp_transactions::taxes_and_totals`.
//!
//! Submit memposting piutang (debit), pendapatan dan pajak (kredit), dan selisih pembulatan; Payment Ledger
//! menghitung `outstanding_amount`.
//!
//! Default pihak, nilai baris, Pricing Rule, dan jadwal pembayaran (termasuk dari Order) lewat
//! `erp_transactions::set_missing` dan `accounts_controller`.
//!
//! POS (`is_pos`): pembayaran, kembalian, write off, dan sesi kasir ada di [`crate::pos`].
//!
//! Belum (ditolak atau tidak dikerjakan): `update_stock`, retur, debit note, uang muka,
//! deferred revenue, aset tetap, transfer internal, discount accounting, batas kredit, pemotongan pajak.

use erp_accounts_core::general_ledger::validate_accounting_period_on_doc_save;
use erp_accounts_core::general_ledger::{Posting, PostingOptions, make_gl_entries, reverse_gl_entries};
use erp_accounts_core::masters::validate_account_head;
use erp_transactions::accounts_controller;
use erp_transactions::order_links::{
    SI_DN, SI_SO, apply, refresh, require_fulfilment_link, to_rows, validate,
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

use crate::SalesInvoice;
use crate::bank::remove_from_bank_transaction;
use crate::budget::validate_posted_expenses;
use crate::common::{
    Money, Side, Voucher, clear_unset_prices, decimal, flag, float, json, row_of, s, set, text, through_json,
    throw,
};
use crate::loyalty::{check_redemption_total, on_invoice_cancel, on_invoice_submit, set_redemption};
use crate::pos;

const TAX_FIELDS: &[&str] = &[
    "tax_amount",
    "tax_amount_after_discount_amount",
    "net_amount",
    "total",
    "base_tax_amount",
    "base_tax_amount_after_discount_amount",
    "base_net_amount",
    "base_total",
];

fn value_text<'v>(v: &'v Value, key: &str) -> &'v str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn value_float(v: &Value, key: &str) -> f64 {
    v.get(key).map_or(0.0, |n| float(flt(n)))
}

impl SalesInvoice {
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
            .filter_map(|i| set(&i.sales_order).map(str::to_string))
            .collect();
        orders.sort();
        orders.dedup();
        crate::advances::Target {
            company: s(&self.company).to_string(),
            party_type: "Customer",
            party: s(&self.customer).to_string(),
            account: s(&self.debit_to).to_string(),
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
        crate::advances::apply(ctx, &target, "Sales Invoice", &self.base.name, &rows)
    }

    /// `is_consolidated` hanya untuk invoice gabungan POS Invoice Merge Log: tiap baris harus berasal dari
    /// POS Invoice tersubmit yang belum digabung ke invoice lain.
    fn check_consolidated(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !self.is_consolidated {
            return Ok(());
        }
        for item in &self.items {
            let name = s(&item.pos_invoice);
            let source = if name.is_empty() {
                Default::default()
            } else {
                row_of(ctx, "POS Invoice", name)?
            };
            let consolidated = text(&source, "consolidated_invoice");
            let free = consolidated.is_empty() || consolidated == self.base.name;
            if source
                .get("docstatus")
                .map_or(0, |v| frappe_core::num::cint(v, 0))
                != 1
                || !free
            {
                return throw("A consolidated invoice can only be created by a POS Invoice Merge Log");
            }
        }
        Ok(())
    }

    /// `set_missing_values` untuk form: POS Profile, item dan pihak, lalu akun piutang dari Company.
    pub(crate) fn fill_missing(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.set_posting_date(ctx);
        pos::apply_profile(ctx, self)?;
        through_json(self, |doc| {
            clear_unset_prices(doc);
            set_missing_values(ctx, Self::DOCTYPE, doc, true)
        })?;
        self.set_defaults(ctx)?;
        pos::set_payment_accounts(ctx, self)
    }

    fn reject_unsupported(&self) -> Result<()> {
        for (used, what) in [
            (self.update_stock, "Update Stock"),
            (self.is_return && self.is_pos, "POS Return"),
            (
                self.is_return && self.items.iter().any(|i| i.enable_deferred_revenue),
                "Return of a deferred item",
            ),
            (!self.is_pos && !self.write_off_amount.is_zero(), "Write Off"),
            (self.is_cash_or_non_trade_discount, "Cash Discount"),
            (
                self.items
                    .iter()
                    .any(|i| set(&i.item_tax_template).is_some() && set(&i.item_tax_rate).is_none()),
                "Item Tax Template without item_tax_rate",
            ),
        ] {
            if used {
                return throw(format!("{what} is not supported yet for Sales Invoice"));
            }
        }
        Ok(())
    }

    /// Nilai bawaan dari Company dan akun piutang.
    fn set_defaults(&mut self, ctx: &mut Ctx<'_>) -> Result<String> {
        let Some(company_name) = set(&self.company).map(str::to_string) else {
            return throw("Company is required");
        };
        let company = row_of(ctx, "Company", &company_name)?;
        let company_currency = text(&company, "default_currency").to_string();
        if set(&self.customer).is_none() {
            return throw("Customer is required");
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
        if self.due_date.is_none() {
            self.due_date = self.posting_date;
        }
        if self.due_date < self.posting_date {
            return throw("Due Date cannot be before Posting Date");
        }
        if set(&self.is_opening).is_none() {
            self.is_opening = Some("No".into());
        }
        if set(&self.debit_to).is_none() {
            self.debit_to = default("default_receivable_account");
        }
        let Some(debit_to) = set(&self.debit_to) else {
            return throw("Debit To account is required");
        };
        // validate_debit_to_acc
        let account = row_of(ctx, "Account", debit_to)?;
        if text(&account, "company") != company_name {
            return throw(format!(
                "Debit To account {debit_to} does not belong to company {company_name}"
            ));
        }
        if text(&account, "report_type") != "Balance Sheet" {
            return throw("Please ensure Debit To account is a Balance Sheet account.");
        }
        if text(&account, "account_type") != "Receivable" || flag(&account, "is_group") {
            return throw("Please ensure Debit To account is a Receivable account.");
        }
        let party_currency = match text(&account, "account_currency") {
            "" => company_currency.clone(),
            c => c.to_string(),
        };
        if party_currency != company_currency && party_currency != s(&self.currency) {
            return throw(format!(
                "Party Account {debit_to} currency ({party_currency}) and document currency ({}) should be same",
                s(&self.currency)
            ));
        }
        self.party_account_currency = Some(party_currency);
        if ctx.registry.has("Customer") {
            if let Some(customer) = store::get(ctx.store, "Customer", s(&self.customer))? {
                self.customer_name = Some(text(&customer, "customer_name").to_string());
            }
        }
        let income = default("default_income_account");
        // cost center header dibiarkan kosong seperti Python; hanya baris yang memakai bawaan Company
        let cost_center = set(&self.cost_center)
            .map(str::to_string)
            .or_else(|| default("cost_center"));
        for (i, item) in self.items.iter_mut().enumerate() {
            if let Some(code) = set(&item.item_code) {
                let Some(row) = store::get(ctx.store, "Item", code)? else {
                    return throw(format!("Row #{}: Item {code} not found.", i + 1));
                };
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
            if set(&item.income_account).is_none() {
                item.income_account.clone_from(&income);
            }
            if set(&item.cost_center).is_none() {
                item.cost_center.clone_from(&cost_center);
            }
            let Some(account) = set(&item.income_account) else {
                return throw(format!("Row #{}: Income Account is required", i + 1));
            };
            validate_account_head(ctx, i + 1, account, &company_name, "Income")?;
        }
        for (i, tax) in self.taxes.iter().enumerate() {
            validate_account_head(
                ctx,
                i + 1,
                value_text(tax, "account_head"),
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

    /// Jalankan `calculate_taxes_and_totals` dan salin hasilnya ke dokumen.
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
                let charge = value_text(tax, "charge_type");
                let row_id = tax.get("row_id").map_or(0, |v| frappe_core::num::cint(v, 0));
                object!({
                    "charge_type": if charge.is_empty() { "Actual" } else { charge },
                    "row_id": (row_id > 0).then_some(row_id),
                    "account_head": value_text(tax, "account_head"),
                    "rate": value_float(tax, "rate"),
                    "tax_amount": value_float(tax, "tax_amount"),
                    "included_in_print_rate": tax.get("included_in_print_rate")
                        .is_some_and(|v| frappe_core::num::cint(v, 0) != 0),
                    "dont_recompute_tax": tax.get("dont_recompute_tax")
                        .is_some_and(|v| frappe_core::num::cint(v, 0) != 0),
                })
            })
            .collect();
        let payments: Vec<Value> = self
            .payments
            .iter()
            .map(|p| object!({"amount": float(p.amount), "base_amount": 0.0, "type": s(&p.r#type)}))
            .collect();
        let mut document: Document = serde_json::from_value(object!({
            "doctype": "Sales Invoice",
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
            "is_pos": self.is_pos,
            "payments": payments,
            "is_consolidated": self.is_consolidated,
            "rounding_adjustment": float(self.rounding_adjustment),
            "base_rounding_adjustment": float(self.base_rounding_adjustment),
            "rounded_total": float(self.rounded_total),
            "base_rounded_total": float(self.base_rounded_total),
            "write_off_amount": float(self.write_off_amount),
            "advances": self.advances.iter().map(|a| float(a.allocated_amount)).collect::<Vec<f64>>(),
            "base_write_off_amount": float(self.base_write_off_amount),
            "write_off_outstanding_amount_automatically": self.write_off_outstanding_amount_automatically,
            "change_adjustment": float(self.change_adjustment),
            "redeem_loyalty_points": self.redeem_loyalty_points,
            "loyalty_amount": float(self.loyalty_amount),
        }))?;
        calculate(&mut document, &settings)?;

        for (item, out) in self.items.iter_mut().zip(&document.items) {
            macro_rules! write {
                ($($field:ident),*) => {$( item.$field = decimal(out.$field); )*};
            }
            item_fields!(write);
        }
        for (tax, out) in self.taxes.iter_mut().zip(&document.taxes) {
            let out = serde_json::to_value(out)?;
            if let Some(row) = tax.as_object_mut() {
                for field in TAX_FIELDS {
                    row.insert(
                        (*field).into(),
                        out.get(*field).cloned().unwrap_or(Value::from(0)),
                    );
                }
            }
        }
        macro_rules! write_totals {
            ($($field:ident),*) => {$( self.$field = decimal(document.$field); )*};
        }
        total_fields!(write_totals);
        self.total_advance = decimal(document.total_advance);
        self.paid_amount = decimal(document.paid_amount);
        self.base_paid_amount = decimal(document.base_paid_amount);
        if self.is_pos {
            for (payment, out) in self.payments.iter_mut().zip(&document.payments) {
                payment.base_amount = decimal(out.base_amount);
            }
            self.change_amount = decimal(document.change_amount);
            self.base_change_amount = decimal(document.base_change_amount);
            self.change_adjustment = decimal(document.change_adjustment);
            self.base_change_adjustment = decimal(document.base_change_adjustment);
            self.write_off_amount = decimal(document.write_off_amount);
            self.base_write_off_amount = decimal(document.base_write_off_amount);
        }
        Ok(std::mem::take(&mut document.item_wise_tax_details))
    }

    /// `build_gl_map`: piutang, pajak, pendapatan per item, dan pembulatan.
    pub fn gl_map(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Posting>> {
        let company = s(&self.company).to_string();
        let company_row = row_of(ctx, "Company", &company)?;
        let company_currency = text(&company_row, "default_currency").to_string();
        let money = Money::of(ctx);
        let currency = s(&self.currency).to_string();
        let rate = float(self.conversion_rate);
        let customer = s(&self.customer).to_string();
        let remarks = set(&self.remarks).unwrap_or("No Remarks").to_string();
        let voucher = Voucher {
            doctype: "Sales Invoice",
            name: &self.base.name,
            company: &company,
            posting_date: self.posting_date.unwrap_or_else(|| ctx.now().date()),
            remarks: &remarks,
            is_opening: set(&self.is_opening).unwrap_or("No"),
        };
        let transaction = (currency.as_str(), rate);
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

        // make_customer_gl_entry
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
        let debit_to = s(&self.debit_to);
        let against_income = s(&self.against_income_account);
        if grand != 0.0 {
            let party_currency = s(&self.party_account_currency);
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account: debit_to,
                    against: against_income,
                    account_currency: party_currency,
                    base: base_grand,
                    in_account: pick(party_currency, base_grand, grand),
                    in_transaction: grand,
                },
                transaction,
            )?;
            entry.party_type = Some("Customer".into());
            entry.party = Some(customer.clone());
            entry.due_date = self.due_date;
            entry.against_voucher = Some(self.outstanding_voucher());
            entry.against_voucher_type = Some("Sales Invoice".into());
            entry.cost_center.clone_from(&self.cost_center);
            gl_map.push(entry.into());
        }
        // make_tax_gl_entries
        for tax in &self.taxes {
            let base = money.flt(value_float(tax, "base_tax_amount_after_discount_amount"));
            if value_float(tax, "base_tax_amount_after_discount_amount") == 0.0 {
                continue;
            }
            let amount = money.flt(value_float(tax, "tax_amount_after_discount_amount"));
            let account = value_text(tax, "account_head");
            let own = account_currency(ctx, account)?;
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account,
                    against: &customer,
                    account_currency: &own,
                    base: -base,
                    in_account: -pick(&own, base, amount),
                    in_transaction: -amount,
                },
                transaction,
            )?;
            entry.cost_center = Some(value_text(tax, "cost_center").to_string())
                .filter(|c| !c.is_empty())
                .or_else(|| self.cost_center.clone())
                // baris pajak tanpa cost center: bawaan Company (Python: default field `:Company`)
                .or_else(|| Some(text(&company_row, "cost_center").to_string()).filter(|c| !c.is_empty()));
            gl_map.push(entry.into());
        }
        // make_item_gl_entries
        for item in &self.items {
            let base = money.flt(float(item.base_net_amount));
            if base == 0.0 {
                continue;
            }
            let amount = money.flt(float(item.net_amount));
            let account = if item.enable_deferred_revenue {
                s(&item.deferred_revenue_account)
            } else {
                s(&item.income_account)
            };
            let own = account_currency(ctx, account)?;
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account,
                    against: &customer,
                    account_currency: &own,
                    base: -base,
                    in_account: -pick(&own, base, amount),
                    in_transaction: -amount,
                },
                transaction,
            )?;
            entry.cost_center.clone_from(&item.cost_center);
            gl_map.push(entry.into());
        }
        // make_loyalty_point_redemption_gle
        if self.redeem_loyalty_points && self.loyalty_points != 0 {
            let amount = money.flt(float(self.loyalty_amount));
            let Some(expense) = set(&self.loyalty_redemption_account) else {
                return throw("Loyalty Redemption Account is required");
            };
            let party_currency = s(&self.party_account_currency);
            let in_party = pick(party_currency, amount, money.flt(amount / rate));
            let against = format!("Expense account - {expense} for the Loyalty Program");
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account: debit_to,
                    against: &against,
                    account_currency: party_currency,
                    base: -amount,
                    in_account: -in_party,
                    in_transaction: -amount,
                },
                transaction,
            )?;
            entry.party_type = Some("Customer".into());
            entry.party = Some(customer.clone());
            entry.against_voucher = Some(self.base.name.clone());
            entry.against_voucher_type = Some("Sales Invoice".into());
            entry.cost_center.clone_from(&self.cost_center);
            gl_map.push(entry.into());
            let own = account_currency(ctx, expense)?;
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account: expense,
                    against: &customer,
                    account_currency: &own,
                    base: amount,
                    in_account: pick(&own, amount, money.flt(amount / rate)),
                    in_transaction: amount,
                },
                transaction,
            )?;
            entry.cost_center = set(&self.cost_center)
                .or_else(|| set(&self.loyalty_redemption_cost_center))
                .map(str::to_string);
            gl_map.push(entry.into());
        }
        pos::postings(ctx, self, &voucher, &company_currency, &mut gl_map)?;
        // make_gle_for_rounding_adjustment
        let adjustment = money.flt(float(self.rounding_adjustment));
        if adjustment != 0.0 && !self.base_rounding_adjustment.is_zero() {
            let base = money.flt(float(self.base_rounding_adjustment));
            let account = text(&company_row, "round_off_account").to_string();
            let center = text(&company_row, "round_off_cost_center").to_string();
            if account.is_empty() {
                return throw(format!(
                    "Please mention 'Round Off Account' in Company: {company}"
                ));
            }
            let own = account_currency(ctx, &account)?;
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account: &account,
                    against: &customer,
                    account_currency: &own,
                    base: -base,
                    in_account: -pick(&own, base, adjustment),
                    in_transaction: -adjustment,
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

    fn set_status(&mut self, ctx: &Ctx<'_>) {
        self.status = Some(
            match self.base.docstatus {
                DocStatus::Draft => "Draft",
                DocStatus::Cancelled => "Cancelled",
                DocStatus::Submitted => invoice_status(
                    float(self.outstanding_amount),
                    party_total(
                        s(&self.party_account_currency) != s(&self.currency),
                        (float(self.grand_total), float(self.rounded_total)),
                        (float(self.base_grand_total), float(self.base_rounded_total)),
                    ),
                    self.due_date,
                    ctx.now().date(),
                ),
            }
            .to_string(),
        );
    }
}

/// `get_total_in_party_account_currency`: total yang sebanding dengan `outstanding_amount`. `document` dan `base`
/// = `(grand_total, rounded_total)`.
pub(crate) fn party_total(use_base: bool, document: (f64, f64), base: (f64, f64)) -> f64 {
    let (grand, rounded) = if use_base { base } else { document };
    if rounded == 0.0 { grand } else { rounded }
}

/// Status invoice yang sudah submit (`set_status`).
pub(crate) fn invoice_status(
    outstanding: f64,
    total: f64,
    due_date: Option<frappe_core::meta::chrono::NaiveDate>,
    today: frappe_core::meta::chrono::NaiveDate,
) -> &'static str {
    if outstanding <= 0.0 {
        "Paid"
    } else if due_date.is_some_and(|d| d < today) {
        "Overdue"
    } else if outstanding < total {
        "Partly Paid"
    } else {
        "Unpaid"
    }
}

impl SalesInvoice {
    /// Jumlah tertagih di order dan dokumen Delivery Note, serta statusnya.
    fn apply_links(&self, ctx: &mut Ctx<'_>, submitting: bool) -> Result<()> {
        let lines = to_rows(&self.items)?;
        apply(ctx, &self.base.name, submitting, &lines, &[SI_SO, SI_DN])?;
        let mut done: Vec<&str> = Vec::new();
        for line in &lines {
            let name = line.get("delivery_note").and_then(Value::as_str).unwrap_or("");
            if !name.is_empty() && !done.contains(&name) {
                done.push(name);
                refresh(ctx, "Delivery Note", name)?;
            }
        }
        Ok(())
    }
}

impl SalesInvoice {
    /// Voucher yang outstanding-nya diubah entri piutang.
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
        let original = row_of(ctx, Self::DOCTYPE, &against)?;
        if !text(&original, "loyalty_program").is_empty() {
            return throw("Return of an invoice with a Loyalty Program is not supported yet");
        }
        self.loyalty_program = None;
        let lines: Vec<crate::returns::Line> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                (
                    i + 1,
                    s(&item.item_code).to_string(),
                    s(&item.sales_invoice_item).to_string(),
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
            party: s(&self.customer),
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
            && crate::returns::exceeds_outstanding(ctx, Self::DOCTYPE, &against, float(total))?
        {
            self.update_outstanding_for_self = true;
        }
        Ok(())
    }
}

impl Controller for SalesInvoice {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &["GL Entry", "Payment Ledger Entry", "Stock Ledger Entry"]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        validate_accounting_period_on_doc_save(ctx, Self::DOCTYPE, s(&self.company), self.posting_date)?;
        self.reject_unsupported()?;
        if set(&self.loyalty_program).is_none() && ctx.registry.has("Customer") {
            if let Some(customer) = set(&self.customer) {
                let row = row_of(ctx, "Customer", customer)?;
                self.loyalty_program =
                    Some(text(&row, "loyalty_program").to_string()).filter(|p| !p.is_empty());
            }
        }
        // `AccountsController.validate`: `set_missing_values`, hitung, lalu validasi bersama (price list, tahun
        // buku, pajak, jadwal pembayaran termasuk dari Order, pihak, letter head, Pricing Rule transaksi)
        self.set_posting_date(ctx);
        self.check_consolidated(ctx)?;
        pos::apply_profile(ctx, self)?;
        through_json(self, |doc| {
            clear_unset_prices(doc);
            set_missing_values(ctx, Self::DOCTYPE, doc, true)
        })?;
        let company_currency = self.set_defaults(ctx)?;
        // `set_loyalty_amount`: total menghitung nilai penukaran sebagai terbayar
        set_redemption(ctx, self)?;
        pos::set_payment_accounts(ctx, self)?;
        if self.allocate_advances_automatically {
            self.advances.clear();
            self.calculate(ctx, &company_currency)?;
            self.set_advances(ctx)?;
        }
        self.calculate(ctx, &company_currency)?;
        check_redemption_total(self)?;
        if self.is_return {
            self.validate_return(ctx)?;
        }
        for (i, item) in self.items.iter_mut().enumerate() {
            let row = crate::deferred::ServiceRow {
                idx: i + 1,
                item: (Self::DOCTYPE, &item.base.name),
                enabled: item.enable_deferred_revenue,
                start: item.service_start_date,
                end: item.service_end_date,
                stop: item.service_stop_date,
            };
            let on = (s(&self.company), Self::DOCTYPE);
            let account = &mut item.deferred_revenue_account;
            crate::deferred::validate_row(ctx, &row, self.posting_date, on, account)?;
        }
        pos::check(ctx, self)?;
        pos::check_session(ctx, self, self.base.docstatus == DocStatus::Submitted)?;
        through_json(self, |doc| {
            accounts_controller::validate(ctx, Self::DOCTYPE, doc, &company_currency)
        })?;
        if !self.is_return {
            let lines = to_rows(&self.items)?;
            let header = (s(&self.company), s(&self.currency), s(&self.customer));
            validate(ctx, header, &lines, &[SI_SO, SI_DN])?;
            require_fulfilment_link(ctx, &lines, SI_SO, "Delivery Note Item", "dn_detail", "so_detail")?;
        }
        let mut against: Vec<&str> = Vec::new();
        for item in &self.items {
            if let Some(account) = set(&item.income_account) {
                if !against.contains(&account) {
                    against.push(account);
                }
            }
        }
        self.against_income_account = Some(against.join(","));
        let shown = if self.rounded_total.is_zero() {
            self.grand_total
        } else {
            self.rounded_total
        };
        self.in_words = Some(money_in_words(ctx, shown, self.currency.as_deref())?);
        self.set_status(ctx);
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let gl_map = self.gl_map(ctx)?;
        make_gl_entries(ctx, gl_map, PostingOptions::default())?;
        validate_posted_expenses(ctx, "Sales Invoice", &self.base.name)?;
        self.apply_advances(ctx)?;
        if !self.is_return {
            on_invoice_submit(ctx, self)?;
        }
        refresh_status(ctx, "Sales Invoice", &self.base.name)?;
        if self.is_return {
            if let Some(against) = set(&self.return_against) {
                return refresh_status(ctx, "Sales Invoice", against);
            }
            return Ok(());
        }
        self.apply_links(ctx, true)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // invoice POS yang sudah masuk POS Closing Entry dibatalkan lewat closing-nya
        if self.is_created_using_pos {
            if let Some(closing) = set(&self.pos_closing_entry) {
                let entry = row_of(ctx, "POS Closing Entry", closing)?;
                if entry.get("docstatus").map_or(0, |v| frappe_core::num::cint(v, 0)) == 1 {
                    return throw(format!(
                        "To cancel this Sales Invoice you need to cancel the POS Closing Entry {closing}."
                    ));
                }
            }
        }
        on_invoice_cancel(ctx, self)?;
        remove_from_bank_transaction(ctx, "Sales Invoice", &self.base.name)?;
        let company = s(&self.company);
        crate::unreconcile::unlink_on_cancel(ctx, company, "Sales Invoice", &self.base.name)?;
        reverse_gl_entries(ctx, "Sales Invoice", &self.base.name, PostingOptions::default())?;
        store::set_value(
            ctx.store,
            "Sales Invoice",
            &self.base.name,
            &[("status", Value::from("Cancelled"))],
        )?;
        if self.is_return {
            if let Some(against) = set(&self.return_against) {
                return refresh_status(ctx, "Sales Invoice", against);
            }
            return Ok(());
        }
        self.apply_links(ctx, false)
    }
}

/// Samakan `status` invoice dengan `outstanding_amount` hasil Payment Ledger.
pub(crate) fn refresh_status(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<()> {
    let row = row_of(ctx, doctype, name)?;
    if row.get("docstatus").map_or(0, |v| frappe_core::num::cint(v, 0)) != 1 {
        return Ok(());
    }
    let number = |key: &str| row.get(key).map_or(0.0, |v| float(flt(v)));
    let due = frappe_core::meta::chrono::NaiveDate::parse_from_str(text(&row, "due_date"), "%Y-%m-%d").ok();
    let total = party_total(
        text(&row, "party_account_currency") != text(&row, "currency"),
        (number("grand_total"), number("rounded_total")),
        (number("base_grand_total"), number("base_rounded_total")),
    );
    let mut status = invoice_status(number("outstanding_amount"), total, due, ctx.now().date()).to_string();
    if status == "Paid" {
        if let Some(settled) = crate::returns::settled_status(ctx, doctype, &row)? {
            status = settled.to_string();
        }
    }
    if doctype == "Sales Invoice"
        && status != "Paid"
        && crate::invoice_discounting::discounted(&row)
        && crate::invoice_discounting::is_disbursed(ctx, name)?
    {
        status.push_str(" and Discounted");
    }
    store::set_value(ctx.store, doctype, name, &[("status", Value::from(status))])
}
