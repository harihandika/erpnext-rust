//! Payment Entry (ACC-05-017, sebagian): terima dari Customer, bayar ke Supplier, atau transfer internal antar
//! akun kas/bank dalam mata uang company, dengan alokasi ke invoice. Port bagian inti `accounts/doctype/payment_entry/payment_entry.py` dan
//! `services/gl_composer.py`.
//!
//! Belum: Employee, valuta asing dan selisih kurs, pajak/potongan, deduction, uang muka di akun
//! terpisah, referensi Sales/Purchase Order dan Journal Entry, payment term, rekonsiliasi.

use erp_accounts_core::general_ledger::validate_accounting_period_on_doc_save;
use erp_accounts_core::general_ledger::{
    Posting, PostingOptions, delink_payment_ledger, make_gl_entries, reverse_gl_entries,
};
use erp_accounts_core::masters::validate_account_head;
use frappe_core::document::Controller;
use frappe_core::meta::DocStatus;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::{cint, flt};
use frappe_core::{Ctx, Result, store};

use crate::PaymentEntry;
use crate::bank::remove_from_bank_transaction;
use crate::common::{Money, Side, Voucher, decimal, float, row_of, s, set, text, throw};
use crate::dunning::{outstanding_snapshot, refresh_changed, update_dunnings_linked_to_payment};
use crate::sales_invoice::refresh_status;

impl PaymentEntry {
    fn receiving(&self) -> bool {
        s(&self.payment_type) == "Receive"
    }

    fn internal(&self) -> bool {
        s(&self.payment_type) == "Internal Transfer"
    }

    /// Akun pihak (piutang/utang) dan akun kas/bank.
    fn accounts(&self) -> (&str, &str) {
        if self.receiving() {
            (s(&self.paid_from), s(&self.paid_to))
        } else {
            (s(&self.paid_to), s(&self.paid_from))
        }
    }

    fn invoice_doctype(&self) -> &'static str {
        if self.receiving() {
            "Sales Invoice"
        } else {
            "Purchase Invoice"
        }
    }

    fn validate_header(&mut self, ctx: &mut Ctx<'_>) -> Result<String> {
        let Some(company) = set(&self.company).map(str::to_string) else {
            return throw("Company is required");
        };
        let currency = text(&row_of(ctx, "Company", &company)?, "default_currency").to_string();
        let party_side = match s(&self.payment_type) {
            "Receive" => Some(("Customer", "Receivable")),
            "Pay" => Some(("Supplier", "Payable")),
            "Internal Transfer" => None,
            _ => return throw("Payment Type must be one of Receive, Pay, or Internal Transfer"),
        };
        match party_side {
            Some((party_type, _)) => {
                if s(&self.party_type) != party_type || set(&self.party).is_none() {
                    return throw(format!("Party Type {party_type} and Party are required"));
                }
            }
            None => {
                // `set_missing_values`: transfer internal tanpa pihak dan tanpa alokasi.
                self.party_type = None;
                self.party = None;
                self.references.clear();
                if !s(&self.paid_from).is_empty() && s(&self.paid_from) == s(&self.paid_to) {
                    return throw(
                        "Paid From and Paid To accounts must be different for an Internal Transfer.",
                    );
                }
            }
        }
        if self.posting_date.is_none() {
            self.posting_date = Some(ctx.now().date());
        }
        if !self.taxes.is_empty() || !self.deductions.is_empty() {
            return throw("Taxes and deductions are not supported yet for Payment Entry");
        }
        for (i, account) in [s(&self.paid_from), s(&self.paid_to)].into_iter().enumerate() {
            if account.is_empty() {
                return throw("Paid From and Paid To accounts are required");
            }
            validate_account_head(ctx, i + 1, account, &company, "Payment")?;
            let own = text(&row_of(ctx, "Account", account)?, "account_currency").to_string();
            if !own.is_empty() && own != currency {
                return throw("Multi currency payments are not supported yet");
            }
        }
        self.paid_from_account_currency = Some(currency.clone());
        self.paid_to_account_currency = Some(currency.clone());
        let (bank_accounts, reference_account) = match party_side {
            Some((_, account_type)) => {
                let (party_account, bank_account) = self.accounts();
                if text(&row_of(ctx, "Account", party_account)?, "account_type") != account_type {
                    return throw(format!(
                        "Account {party_account} must be a {account_type} account"
                    ));
                }
                (vec![bank_account.to_string()], bank_account.to_string())
            }
            None => (
                vec![s(&self.paid_from).to_string(), s(&self.paid_to).to_string()],
                s(&self.paid_from).to_string(),
            ),
        };
        for account in &bank_accounts {
            let kind = text(&row_of(ctx, "Account", account)?, "account_type").to_string();
            if !matches!(kind.as_str(), "Bank" | "Cash") {
                return throw(format!("Account {account} must be a Bank or Cash account"));
            }
        }
        let kind = text(&row_of(ctx, "Account", &reference_account)?, "account_type").to_string();
        if kind == "Bank" && (set(&self.reference_no).is_none() || self.reference_date.is_none()) {
            return throw("Reference No and Reference Date is mandatory for Bank transaction");
        }
        if self.paid_amount <= Decimal::ZERO {
            return throw("Paid Amount must be greater than zero");
        }
        self.source_exchange_rate = Decimal::ONE;
        self.target_exchange_rate = Decimal::ONE;
        self.received_amount = self.paid_amount;
        self.base_paid_amount = self.paid_amount;
        self.base_received_amount = self.paid_amount;
        // `set_amounts_after_tax` tanpa pajak.
        self.paid_amount_after_tax = self.paid_amount;
        self.base_paid_amount_after_tax = self.paid_amount;
        self.received_amount_after_tax = self.paid_amount;
        self.base_received_amount_after_tax = self.paid_amount;
        Ok(currency)
    }

    fn validate_references(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.internal() {
            self.total_allocated_amount = Decimal::ZERO;
            self.base_total_allocated_amount = Decimal::ZERO;
            self.unallocated_amount = Decimal::ZERO;
            self.difference_amount = Decimal::ZERO;
            return Ok(());
        }
        let money = Money::of(ctx);
        let doctype = self.invoice_doctype();
        let (party_account, _) = self.accounts();
        let party_account = party_account.to_string();
        let party = s(&self.party).to_string();
        let company = s(&self.company).to_string();
        let mut seen: Vec<String> = Vec::new();
        let mut total = 0.0;
        for (i, row) in self.references.iter_mut().enumerate() {
            let idx = i + 1;
            let name = s(&row.reference_name).to_string();
            if s(&row.reference_doctype) != doctype {
                return throw(format!("Row #{idx}: Reference Doctype must be {doctype}"));
            }
            if seen.contains(&name) {
                return throw(format!(
                    "Row #{idx}: Duplicate entry in References {doctype} {name}"
                ));
            }
            seen.push(name.clone());
            let Some(invoice) = store::get(ctx.store, doctype, &name)? else {
                return throw(format!("Row #{idx}: {doctype} {name} does not exist"));
            };
            if invoice.get("docstatus").map_or(0, |v| cint(v, 0)) != 1 {
                return throw(format!("Row #{idx}: {doctype} {name} must be submitted"));
            }
            let (party_field, account_field) = if doctype == "Sales Invoice" {
                ("customer", "debit_to")
            } else {
                ("supplier", "credit_to")
            };
            if text(&invoice, "company") != company || text(&invoice, party_field) != party {
                return throw(format!(
                    "Row #{idx}: {doctype} {name} is not associated with {party}"
                ));
            }
            if text(&invoice, account_field) != party_account {
                return throw(format!(
                    "Row #{idx}: {doctype} {name} uses account {}, not {party_account}",
                    text(&invoice, account_field)
                ));
            }
            let number = |key: &str| invoice.get(key).map_or(0.0, |v| float(flt(v)));
            let outstanding = money.flt(number("outstanding_amount"));
            row.total_amount = decimal(number("grand_total"));
            row.outstanding_amount = decimal(outstanding);
            let allocated = money.flt(float(row.allocated_amount));
            if allocated <= 0.0 {
                return throw(format!("Row #{idx}: Allocated Amount must be greater than zero"));
            }
            if allocated > outstanding {
                return throw(format!(
                    "Row #{idx}: Allocated Amount cannot be greater than outstanding amount."
                ));
            }
            total = money.flt(total + allocated);
        }
        if total > money.flt(float(self.paid_amount)) {
            return throw("Total Allocated Amount cannot be greater than Paid Amount");
        }
        self.total_allocated_amount = decimal(total);
        self.base_total_allocated_amount = self.total_allocated_amount;
        self.unallocated_amount = decimal(money.flt(float(self.paid_amount) - total));
        self.difference_amount = Decimal::ZERO;
        Ok(())
    }

    /// `build_gl_map`: akun pihak per referensi (dan sisa), lawannya kas/bank.
    pub fn gl_map(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Posting>> {
        let company = s(&self.company).to_string();
        let currency = text(&row_of(ctx, "Company", &company)?, "default_currency").to_string();
        let (party_account, bank_account) = self.accounts();
        let party = s(&self.party).to_string();
        let remarks = set(&self.remarks).map_or_else(
            || format!("Amount {} {}", currency, self.paid_amount.normalize()),
            str::to_string,
        );
        let voucher = Voucher {
            doctype: "Payment Entry",
            name: &self.base.name,
            company: &company,
            posting_date: self.posting_date.unwrap_or_else(|| ctx.now().date()),
            remarks: &remarks,
            is_opening: set(&self.is_opening).unwrap_or("No"),
        };
        if self.internal() {
            return self.transfer_gl_map(ctx, &voucher, &currency);
        }
        // Terima: piutang dikredit (negatif); bayar: utang didebit.
        let sign = if self.receiving() { -1.0 } else { 1.0 };
        let cost_center = set(&self.cost_center).map(str::to_string);
        let mut allocations: Vec<(Option<&str>, f64)> = self
            .references
            .iter()
            .map(|r| (set(&r.reference_name), float(r.allocated_amount)))
            .collect();
        if !self.unallocated_amount.is_zero() {
            allocations.push((None, float(self.unallocated_amount)));
        }
        let mut gl_map: Vec<Posting> = Vec::new();
        for (reference, amount) in allocations {
            let value = sign * amount;
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account: party_account,
                    against: bank_account,
                    account_currency: &currency,
                    base: value,
                    in_account: value,
                    in_transaction: value,
                },
                (&currency, 1.0),
            )?;
            entry.party_type.clone_from(&self.party_type);
            entry.party = Some(party.clone());
            entry.cost_center.clone_from(&cost_center);
            entry.against_voucher_type = Some(
                reference
                    .map_or("Payment Entry", |_| self.invoice_doctype())
                    .into(),
            );
            entry.against_voucher = Some(reference.unwrap_or(&self.base.name).into());
            gl_map.push(entry.into());
        }
        let value = -sign * float(self.paid_amount);
        let mut bank = voucher.entry(
            ctx,
            &Side {
                account: bank_account,
                against: &party,
                account_currency: &currency,
                base: value,
                in_account: value,
                in_transaction: value,
            },
            (&currency, 1.0),
        )?;
        bank.cost_center = cost_center;
        gl_map.push(bank.into());
        Ok(gl_map)
    }

    /// `add_bank_gl_entries` transfer internal: kredit `paid_from`, debit `paid_to`.
    fn transfer_gl_map(
        &self,
        ctx: &mut Ctx<'_>,
        voucher: &Voucher<'_>,
        currency: &str,
    ) -> Result<Vec<Posting>> {
        let amount = float(self.paid_amount);
        let (from, to) = (s(&self.paid_from), s(&self.paid_to));
        let mut gl_map: Vec<Posting> = Vec::new();
        for (account, against, value) in [(from, to, -amount), (to, from, amount)] {
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account,
                    against,
                    account_currency: currency,
                    base: value,
                    in_account: value,
                    in_transaction: value,
                },
                (currency, 1.0),
            )?;
            entry.cost_center = set(&self.cost_center).map(str::to_string);
            gl_map.push(entry.into());
        }
        Ok(gl_map)
    }

    /// Sales Invoice yang direferensikan.
    fn sales_invoices(&self) -> Vec<String> {
        self.references
            .iter()
            .filter(|r| s(&r.reference_doctype) == "Sales Invoice")
            .map(|r| s(&r.reference_name).to_string())
            .collect()
    }

    /// Dunning yang bunga atau biayanya dilunasi lewat deduction.
    fn paid_dunnings(&self) -> Vec<String> {
        self.deductions
            .iter()
            .filter_map(|d| set(&d.dunning).map(str::to_string))
            .collect()
    }

    fn refresh_references(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for row in &self.references {
            refresh_status(ctx, s(&row.reference_doctype), s(&row.reference_name))?;
        }
        Ok(())
    }
}

impl Controller for PaymentEntry {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &["GL Entry", "Payment Ledger Entry"]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        validate_accounting_period_on_doc_save(ctx, Self::DOCTYPE, s(&self.company), self.posting_date)?;
        self.validate_header(ctx)?;
        self.validate_references(ctx)?;
        self.status = Some(
            match self.base.docstatus {
                DocStatus::Draft => "Draft",
                DocStatus::Submitted => "Submitted",
                DocStatus::Cancelled => "Cancelled",
            }
            .into(),
        );
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let before = outstanding_snapshot(ctx, &self.sales_invoices())?;
        let gl_map = self.gl_map(ctx)?;
        make_gl_entries(ctx, gl_map, PostingOptions::default())?;
        refresh_changed(ctx, &before)?;
        update_dunnings_linked_to_payment(ctx, &self.paid_dunnings())?;
        self.refresh_references(ctx)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        remove_from_bank_transaction(ctx, "Payment Entry", &self.base.name)?;
        let before = outstanding_snapshot(ctx, &self.sales_invoices())?;
        reverse_gl_entries(ctx, "Payment Entry", &self.base.name, PostingOptions::default())?;
        delink_payment_ledger(ctx, "Payment Entry", &self.base.name)?;
        refresh_changed(ctx, &before)?;
        update_dunnings_linked_to_payment(ctx, &self.paid_dunnings())?;
        store::set_value(
            ctx.store,
            "Payment Entry",
            &self.base.name,
            &[("status", Value::from("Cancelled"))],
        )?;
        self.refresh_references(ctx)
    }
}
