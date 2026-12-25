//! Payment Entry (ACC-05-017, sebagian): terima dari Customer, bayar ke Supplier, atau transfer internal antar
//! akun kas/bank dalam mata uang company, dengan alokasi ke invoice (per termin bila diisi), uang muka terhadap
//! Sales/Purchase Order, dan baris deductions (biaya bank, bunga Dunning). Port bagian inti
//! `accounts/doctype/payment_entry/payment_entry.py` dan `services/gl_composer.py`.
//!
//! Belum: Employee, valuta asing dan selisih kurs, pajak, diskon termin, uang muka di akun terpisah, Advance
//! Payment Ledger (`advance_paid` order dihitung dari referensi Payment Entry), referensi Journal Entry.

use erp_accounts_core::general_ledger::validate_accounting_period_on_doc_save;
use erp_accounts_core::general_ledger::{
    Posting, PostingOptions, delink_payment_ledger, make_gl_entries, reverse_gl_entries,
};
use erp_accounts_core::masters::validate_account_head;
use erp_transactions::accounts_controller::ensure_supplier_is_not_blocked;
use erp_transactions::party::{find_party_account, validate_party_frozen_disabled};
use frappe_core::document::{self, Controller};
use frappe_core::format::money_in_words;
use frappe_core::meta::DocStatus;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json as object};
use frappe_core::num::{cint, flt};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result};

use crate::bank::remove_from_bank_transaction;
use crate::budget::validate_posted_expenses;
use crate::common::{
    Money, Side, Voucher, decimal, exchange_rate, float, json, row_of, s, set, set_advance_paid, text,
    through_json, throw,
};
use crate::default_accounts::get_default_account;
use crate::dunning::{outstanding_snapshot, refresh_changed, update_dunnings_linked_to_payment};
use crate::payment_request::{update_entry_requests, validate_entry_requests};
use crate::sales_invoice::refresh_status;
use crate::{JournalEntry, PaymentEntry, PaymentEntryDeduction};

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

    fn order_doctype(&self) -> &'static str {
        if self.receiving() {
            "Sales Order"
        } else {
            "Purchase Order"
        }
    }

    /// `set_missing_values` bagian pihak: pihak harus ada, namanya disalin, dan akun pihak diisi bila kosong.
    fn set_party_details(&mut self, ctx: &mut Ctx<'_>, company: &str) -> Result<()> {
        let party_type = s(&self.party_type).to_string();
        let party = s(&self.party).to_string();
        let Some(row) = store::get(ctx.store, &party_type, &party)? else {
            return throw(format!("{party_type} {party} does not exist"));
        };
        let name = text(&row, &format!("{}_name", party_type.to_ascii_lowercase()));
        self.party_name = Some(if name.is_empty() {
            party.clone()
        } else {
            name.to_string()
        });
        let empty = if self.receiving() {
            set(&self.paid_from).is_none()
        } else {
            set(&self.paid_to).is_none()
        };
        if empty {
            let account = find_party_account(ctx, &party_type, &party, company)?;
            if self.receiving() {
                self.paid_from = account;
            } else {
                self.paid_to = account;
            }
        }
        Ok(())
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
                self.set_party_details(ctx, &company)?;
                let doctype = Self::DOCTYPE;
                through_json(self, |doc| ensure_supplier_is_not_blocked(ctx, doctype, doc))?;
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
        if !self.taxes.is_empty() {
            return throw("Taxes are not supported yet for Payment Entry");
        }
        for (i, account) in [s(&self.paid_from), s(&self.paid_to)].into_iter().enumerate() {
            if account.is_empty() {
                return throw("Paid From and Paid To accounts are required");
            }
            validate_account_head(ctx, i + 1, account, &company, "Payment")?;
        }
        let mut own = [currency.clone(), currency.clone()];
        for (account, slot) in [s(&self.paid_from), s(&self.paid_to)].into_iter().zip(&mut own) {
            let found = text(&row_of(ctx, "Account", account)?, "account_currency").to_string();
            if !found.is_empty() {
                *slot = found;
            }
        }
        let [from, to] = own;
        self.paid_from_account_currency = Some(from);
        self.paid_to_account_currency = Some(to);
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
        self.set_rates_and_amounts(ctx, &currency, party_side.is_some())?;
        self.validate_deductions(ctx, &company, &currency)?;
        Ok(currency)
    }

    /// `set_exchange_rate`, `set_received_amount`, dan `set_amounts_in_company_currency` (tanpa pajak).
    fn set_rates_and_amounts(
        &mut self,
        ctx: &mut Ctx<'_>,
        company_currency: &str,
        party: bool,
    ) -> Result<()> {
        let from = s(&self.paid_from_account_currency).to_string();
        let to = s(&self.paid_to_account_currency).to_string();
        let date = self.posting_date;
        let rate_of = |ctx: &mut Ctx<'_>, currency: &str, given: Decimal| -> Result<Decimal> {
            if currency == company_currency {
                return Ok(Decimal::ONE);
            }
            if !given.is_zero() {
                return Ok(given);
            }
            match exchange_rate(ctx, currency, company_currency, date)? {
                Some(rate) if !rate.is_zero() => Ok(rate),
                _ => throw(format!(
                    "Exchange Rate is mandatory: {currency} to {company_currency}"
                )),
            }
        };
        self.source_exchange_rate = rate_of(ctx, &from, self.source_exchange_rate)?;
        self.target_exchange_rate = if from == to {
            self.source_exchange_rate
        } else {
            rate_of(ctx, &to, self.target_exchange_rate)?
        };
        let money = Money::of(ctx);
        self.base_paid_amount =
            decimal(money.flt(float(self.paid_amount) * float(self.source_exchange_rate)));
        if from == to {
            // pada satu mata uang, hanya transfer internal yang boleh menerima lebih kecil (selisihnya biaya
            // pada deductions)
            if party || self.received_amount.is_zero() {
                self.received_amount = self.paid_amount;
            }
            if self.received_amount > self.paid_amount {
                return throw("Received Amount cannot be greater than Paid Amount");
            }
        } else if self.received_amount.is_zero() {
            let converted = float(self.base_paid_amount) / float(self.target_exchange_rate);
            self.received_amount = decimal(money.flt(converted));
        }
        self.base_received_amount =
            decimal(money.flt(float(self.received_amount) * float(self.target_exchange_rate)));
        self.paid_amount_after_tax = self.paid_amount;
        self.base_paid_amount_after_tax = self.base_paid_amount;
        self.received_amount_after_tax = self.received_amount;
        self.base_received_amount_after_tax = self.base_received_amount;
        Ok(())
    }

    /// Kurs akun pihak (`get_exchange_rate`): sisi piutang/utang.
    fn party_rate(&self) -> f64 {
        if self.receiving() {
            float(self.source_exchange_rate)
        } else {
            float(self.target_exchange_rate)
        }
    }

    fn party_currency(&self) -> &str {
        if self.receiving() {
            s(&self.paid_from_account_currency)
        } else {
            s(&self.paid_to_account_currency)
        }
    }

    /// `set_exchange_gain_loss`: beda nilai kirim dan terima (dalam mata uang company) menjadi satu baris
    /// deductions otomatis.
    fn set_exchange_deduction(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let money = Money::of(ctx);
        let other: f64 = if self.internal() {
            self.deductions
                .iter()
                .filter(|d| !d.is_exchange_gain_loss)
                .map(|d| float(d.amount))
                .sum()
        } else {
            0.0
        };
        let gain_loss = money.flt(float(self.base_paid_amount) - float(self.base_received_amount) - other);
        let existing = self.deductions.iter().position(|d| d.is_exchange_gain_loss);
        if let Some(first) = existing {
            let mut index = 0;
            self.deductions.retain(|d| {
                index += 1;
                !d.is_exchange_gain_loss || index - 1 == first
            });
        }
        if gain_loss == 0.0 {
            if let Some(first) = existing {
                self.deductions.remove(first);
            }
            return Ok(());
        }
        if let Some(first) = existing {
            self.deductions[first].amount = decimal(gain_loss);
            return Ok(());
        }
        let company = s(&self.company).to_string();
        let cost_center = text(&row_of(ctx, "Company", &company)?, "cost_center").to_string();
        let same = s(&self.paid_from_account_currency) == s(&self.paid_to_account_currency);
        let mut account = None;
        if same {
            account = get_default_account(ctx, &company, "BANK_CHARGES", false)?;
        }
        if account.is_none() {
            account = get_default_account(ctx, &company, "EXCHANGE_GAIN_LOSS", false)?;
        }
        // Tanpa default, selisihnya tetap di Difference Amount dan submit ditolak.
        if let Some(account) = account.filter(|_| !cost_center.is_empty()) {
            self.deductions.push(PaymentEntryDeduction {
                account: Some(account),
                cost_center: Some(cost_center),
                amount: decimal(gain_loss),
                is_exchange_gain_loss: true,
                ..PaymentEntryDeduction::default()
            });
        }
        Ok(())
    }

    /// Jurnal selisih kurs untuk rujukan yang kurs invoicenya berbeda dari kurs pembayaran.
    fn book_exchange_gain_loss(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company = s(&self.company).to_string();
        let account = self.accounts().0.to_string();
        for (i, row) in self.references.iter().enumerate() {
            let gain_loss = float(row.exchange_gain_loss);
            if gain_loss == 0.0 {
                continue;
            }
            let kind = s(&row.reference_doctype);
            // piutang untung = debit; utang dibalik
            let debit = (gain_loss > 0.0) != (kind == "Purchase Invoice");
            let (party_side, other_side) = if debit {
                ("debit", "credit")
            } else {
                ("credit", "debit")
            };
            let purpose = if other_side == "credit" {
                "EXCHANGE_GAIN"
            } else {
                "EXCHANGE_LOSS"
            };
            let gain_account = get_default_account(ctx, &company, purpose, true)?.unwrap_or_default();
            let mut cost_center = s(&self.cost_center).to_string();
            if cost_center.is_empty() {
                cost_center = text(&row_of(ctx, "Company", &company)?, "cost_center").to_string();
            }
            let amount = json(gain_loss.abs());
            let mut first = object!({
                "account": account, "party_type": s(&self.party_type), "party": s(&self.party),
                "exchange_rate": 1, "cost_center": cost_center, "reference_type": kind,
                "reference_name": s(&row.reference_name), "reference_detail_no": (i + 1).to_string(),
            });
            let mut second = object!({
                "account": gain_account, "exchange_rate": 1, "cost_center": cost_center,
                "reference_type": "Payment Entry", "reference_name": self.base.name,
                "reference_detail_no": (i + 1).to_string(),
            });
            first[party_side] = amount.clone();
            second[other_side] = amount;
            let mut journal: JournalEntry = serde_json::from_value(object!({
                "voucher_type": "Exchange Gain Or Loss", "company": company, "naming_series": "ACC-JV-.YYYY.-",
                "posting_date": self.posting_date.map(|d| d.to_string()),
                "multi_currency": 1, "is_system_generated": 1, "accounts": [first, second],
            }))?;
            let previous = ctx.flags.ignore_permissions;
            ctx.flags.ignore_permissions = true;
            let done = document::insert(ctx, &mut journal);
            let done = done.and_then(|()| document::submit(ctx, &mut journal));
            ctx.flags.ignore_permissions = previous;
            done?;
        }
        Ok(())
    }

    fn cancel_exchange_gain_loss(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for row in &self.references {
            let reference = (s(&row.reference_doctype), s(&row.reference_name));
            crate::unreconcile::cancel_exchange_journals(ctx, ("Payment Entry", &self.base.name), reference)?;
        }
        Ok(())
    }

    fn validate_deductions(&mut self, ctx: &mut Ctx<'_>, company: &str, currency: &str) -> Result<()> {
        let default_cost_center = text(&row_of(ctx, "Company", company)?, "cost_center").to_string();
        for (i, row) in self.deductions.iter_mut().enumerate() {
            let idx = i + 1;
            let Some(account) = set(&row.account).map(str::to_string) else {
                return throw(format!(
                    "Row #{idx}: Account is required in Payment Deductions or Loss"
                ));
            };
            validate_account_head(ctx, idx, &account, company, "Payment Deductions or Loss")?;
            let own = text(&row_of(ctx, "Account", &account)?, "account_currency").to_string();
            if !own.is_empty() && own != currency {
                return throw(format!("Currency for {account} must be {currency}"));
            }
            if set(&row.cost_center).is_none() && !default_cost_center.is_empty() {
                row.cost_center = Some(default_cost_center.clone());
            }
            if set(&row.cost_center).is_none() {
                return throw(format!(
                    "Row #{idx}: Cost Center is required in Payment Deductions or Loss"
                ));
            }
        }
        self.validate_dunning_deductions(ctx)
    }

    /// `validate_dunning_deductions`: bunga dan biaya Dunning dibukukan ke akun pendapatan Dunning, bernilai
    /// negatif, pada penerimaan dari Customer yang sama.
    fn validate_dunning_deductions(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for (i, row) in self.deductions.iter().enumerate() {
            let idx = i + 1;
            let Some(name) = set(&row.dunning) else {
                continue;
            };
            let dunning = store::get(ctx.store, "Dunning", name)?;
            let Some(dunning) = dunning.filter(|d| d.get("docstatus").map_or(0, |v| cint(v, 0)) == 1) else {
                return throw(format!("Row #{idx}: Dunning {name} must be submitted."));
            };
            if !self.receiving() || s(&self.party_type) != "Customer" {
                return throw(format!(
                    "Row #{idx}: Dunning charges require a Receive payment from a Customer."
                ));
            }
            if text(&dunning, "customer") != s(&self.party) {
                return throw(format!(
                    "Row #{idx}: Dunning {name} belongs to a different customer."
                ));
            }
            if text(&dunning, "company") != s(&self.company) {
                return throw(format!(
                    "Row #{idx}: Dunning {name} belongs to a different company."
                ));
            }
            let income = text(&dunning, "income_account");
            if s(&row.account) != income {
                return throw(format!(
                    "Row #{idx}: Dunning charges must use the income account {income} configured on Dunning {name}."
                ));
            }
            if row.amount >= Decimal::ZERO {
                return throw(format!(
                    "Row #{idx}: Dunning charges must have a negative deduction amount."
                ));
            }
        }
        Ok(())
    }

    /// `set_unallocated_amount`, `set_exchange_gain_loss`, dan `set_difference_amount`.
    fn set_amounts(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let money = Money::of(ctx);
        let base_paid = float(self.base_paid_amount);
        let base_received = float(self.base_received_amount);
        let total = float(self.base_total_allocated_amount);
        let own: f64 = self
            .deductions
            .iter()
            .filter(|d| !d.is_exchange_gain_loss)
            .map(|d| float(d.amount))
            .sum();
        let base_unallocated = match s(&self.payment_type) {
            "Receive" => base_paid + own - total,
            "Pay" => base_received - own - total,
            _ => 0.0,
        };
        let rate = match self.party_rate() {
            r if r != 0.0 => r,
            _ => 1.0,
        };
        let unallocated = money.flt(base_unallocated.max(0.0) / rate);
        self.unallocated_amount = decimal(unallocated);
        self.set_exchange_deduction(ctx)?;
        let deductions: f64 = self.deductions.iter().map(|d| float(d.amount)).sum();
        let base_party = total + unallocated * rate;
        // sisa pembulatan saldo yang belum dialokasikan
        let mut rounding = if self.internal() {
            0.0
        } else {
            base_unallocated - unallocated * rate
        };
        if rounding < 0.0 && float(self.total_allocated_amount) > money.flt((total + base_unallocated) / rate)
        {
            rounding = 0.0;
        }
        if s(&self.payment_type) == "Pay" {
            rounding = -rounding;
        }
        let difference = match s(&self.payment_type) {
            "Receive" => base_party - base_received,
            "Pay" => base_paid - base_party,
            _ => base_paid - base_received,
        };
        self.difference_amount = decimal(money.flt(difference - deductions + money.flt(rounding)));
        Ok(())
    }

    fn validate_references(&mut self, ctx: &mut Ctx<'_>, currency: &str) -> Result<()> {
        if self.internal() {
            self.total_allocated_amount = Decimal::ZERO;
            self.base_total_allocated_amount = Decimal::ZERO;
            return Ok(());
        }
        let money = Money::of(ctx);
        let (doctype, order_doctype) = (self.invoice_doctype(), self.order_doctype());
        let (party_account, _) = self.accounts();
        let party_account = party_account.to_string();
        let party = s(&self.party).to_string();
        let company = s(&self.company).to_string();
        let party_field = s(&self.party_type).to_ascii_lowercase();
        let party_currency = self.party_currency().to_string();
        let party_rate = self.party_rate();
        let mut base_total = 0.0;
        let mut seen: Vec<(String, String)> = Vec::new();
        // alokasi per dokumen (beberapa baris termin boleh menunjuk invoice yang sama)
        let mut per_document: Vec<(String, f64)> = Vec::new();
        let mut total = 0.0;
        for (i, row) in self.references.iter_mut().enumerate() {
            let idx = i + 1;
            let name = s(&row.reference_name).to_string();
            let kind = s(&row.reference_doctype).to_string();
            if kind != doctype && kind != order_doctype {
                return throw(format!(
                    "Row #{idx}: Reference Doctype must be one of {order_doctype} or {doctype}"
                ));
            }
            let term = s(&row.payment_term).to_string();
            if seen.contains(&(name.clone(), term.clone())) {
                return throw(format!("Row #{idx}: Duplicate entry in References {kind} {name}"));
            }
            seen.push((name.clone(), term.clone()));
            let document = if ctx.registry.has(&kind) {
                store::get(ctx.store, &kind, &name)?
            } else {
                None
            };
            let Some(document) = document else {
                return throw(format!("Row #{idx}: {kind} {name} does not exist"));
            };
            if document.get("docstatus").map_or(0, |v| cint(v, 0)) != 1 {
                return throw(format!("Row #{idx}: {kind} {name} must be submitted"));
            }
            if text(&document, "company") != company || text(&document, &party_field) != party {
                return throw(format!(
                    "Row #{idx}: {kind} {name} is not associated with {party}"
                ));
            }
            let number = |key: &str| document.get(key).map_or(0.0, |v| float(flt(v)));
            let in_document = text(&document, "currency") == party_currency;
            // nilai dokumen dalam mata uang akun pihak
            let (rounded, grand) = if in_document || party_currency != currency {
                ("rounded_total", "grand_total")
            } else {
                ("base_rounded_total", "base_grand_total")
            };
            let grand_total = if number(rounded) != 0.0 {
                number(rounded)
            } else {
                number(grand)
            };
            let conversion = match number("conversion_rate") {
                r if r != 0.0 => r,
                _ => 1.0,
            };
            let outstanding = if kind == doctype {
                let account_field = if doctype == "Sales Invoice" {
                    "debit_to"
                } else {
                    "credit_to"
                };
                let expected = crate::invoice_discounting::invoice_party_account(
                    ctx,
                    doctype,
                    &name,
                    text(&document, account_field),
                )?;
                if expected != party_account {
                    return throw(format!(
                        "Row #{idx}: {kind} {name} uses account {expected}, not {party_account}"
                    ));
                }
                money.flt(number("outstanding_amount"))
            } else {
                // order: sisa yang belum dibayar uang muka, dalam mata uang akun pihak
                money.flt(grand_total - number("advance_paid"))
            };
            row.total_amount = decimal(grand_total);
            row.exchange_rate = decimal(if party_currency == currency {
                1.0
            } else {
                conversion
            });
            row.outstanding_amount = decimal(outstanding);
            let allocated = money.flt(float(row.allocated_amount));
            if allocated <= 0.0 {
                return throw(format!("Row #{idx}: Allocated Amount must be greater than zero"));
            }
            let used = match per_document.iter_mut().find(|(n, _)| *n == name) {
                Some((_, used)) => {
                    *used += allocated;
                    *used
                }
                None => {
                    per_document.push((name.clone(), allocated));
                    allocated
                }
            };
            if money.flt(used) > outstanding {
                return throw(format!(
                    "Row #{idx}: Allocated Amount cannot be greater than outstanding amount."
                ));
            }
            if !term.is_empty() {
                let schedule = term_rows(ctx, &kind, &name, &term)?;
                if schedule.is_empty() {
                    return throw(format!("Payment term {term} not used in {name}"));
                }
                let rate = if in_document { 1.0 } else { conversion };
                let open: f64 = schedule
                    .iter()
                    .map(|r| r.get("outstanding").map_or(0.0, |v| float(flt(v))))
                    .sum();
                if allocated > money.flt(open * rate) {
                    return throw(format!(
                        "Row #{idx}: Allocated amount {allocated} is greater than outstanding amount {} for Payment Term {term}",
                        money.flt(open * rate)
                    ));
                }
            }
            total = money.flt(total + allocated);
            let base = money.flt(allocated * party_rate);
            base_total += base;
            let booked = money.flt(allocated * float(row.exchange_rate));
            row.exchange_gain_loss = decimal(if kind == doctype {
                money.flt(base - booked)
            } else {
                0.0
            });
        }
        self.total_allocated_amount = decimal(total);
        self.base_total_allocated_amount = decimal(money.flt(base_total));
        Ok(())
    }

    /// `update_payment_schedule`: `paid_amount` dan sisa termin yang direferensikan.
    fn update_payment_schedule(&self, ctx: &mut Ctx<'_>, cancel: bool) -> Result<()> {
        let money = Money::of(ctx);
        for row in &self.references {
            let Some(term) = set(&row.payment_term) else {
                continue;
            };
            let (kind, name) = (s(&row.reference_doctype), s(&row.reference_name));
            let document = row_of(ctx, kind, name)?;
            let rate = match document.get("conversion_rate").map_or(0.0, |v| float(flt(v))) {
                r if r != 0.0 => r,
                _ => 1.0,
            };
            // alokasi dalam mata uang akun pihak ke mata uang dokumen
            let mut amount = float(row.allocated_amount);
            if text(&document, "currency") != self.party_currency() {
                amount /= rate;
            }
            let schedule = term_rows(ctx, kind, name, term)?;
            if schedule.is_empty() {
                return throw(format!("Payment term {term} not used in {name}"));
            }
            for entry in schedule {
                let number = |key: &str| entry.get(key).map_or(0.0, |v| float(flt(v)));
                let change = if cancel {
                    -amount.min(number("paid_amount"))
                } else {
                    amount
                };
                let values = [
                    ("paid_amount", json(money.flt(number("paid_amount") + change))),
                    (
                        "base_paid_amount",
                        json(money.flt(number("base_paid_amount") + change * rate)),
                    ),
                    ("outstanding", json(money.flt(number("outstanding") - change))),
                    (
                        "base_outstanding",
                        json(money.flt(number("base_outstanding") - change * rate)),
                    ),
                ];
                store::set_value(ctx.store, "Payment Schedule", text(&entry, "name"), &values)?;
            }
        }
        Ok(())
    }

    /// `set_total_advance_paid` order yang direferensikan.
    fn update_order_advances(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let order_doctype = self.order_doctype();
        for row in &self.references {
            if s(&row.reference_doctype) == order_doctype {
                set_advance_paid(ctx, order_doctype, s(&row.reference_name))?;
            }
        }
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
        // (DocType rujukan, nama, alokasi); uang muka order dibukukan terhadap Payment Entry sendiri
        // (DocType rujukan, nama, alokasi, order untuk Advance Payment Ledger)
        let mut allocations: Vec<(&str, &str, f64, Option<&str>)> = self
            .references
            .iter()
            .map(|r| {
                let amount = float(r.allocated_amount);
                if s(&r.reference_doctype) == self.order_doctype() {
                    let order = Some(s(&r.reference_name));
                    ("Payment Entry", self.base.name.as_str(), amount, order)
                } else {
                    (self.invoice_doctype(), s(&r.reference_name), amount, None)
                }
            })
            .collect();
        if !self.unallocated_amount.is_zero() {
            allocations.push((
                "Payment Entry",
                self.base.name.as_str(),
                float(self.unallocated_amount),
                None,
            ));
        }
        let mut gl_map: Vec<Posting> = Vec::new();
        let transaction = self.transaction_currency(&currency);
        let party_currency = self.party_currency();
        let money = Money::of(ctx);
        for (kind, reference, amount, order) in allocations {
            let value = sign * amount;
            let base = sign * money.flt(amount * self.party_rate());
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account: party_account,
                    against: bank_account,
                    account_currency: party_currency,
                    base,
                    in_account: value,
                    in_transaction: in_transaction(party_currency, value, base, &transaction),
                },
                (&transaction.0, transaction.1),
            )?;
            entry.party_type.clone_from(&self.party_type);
            entry.party = Some(party.clone());
            entry.cost_center.clone_from(&cost_center);
            if entry.cost_center.is_none() && kind == "Sales Invoice" {
                entry.cost_center = store::get(ctx.store, kind, reference)?
                    .map(|r| text(&r, "cost_center").to_string())
                    .filter(|c| !c.is_empty());
            }
            entry.against_voucher_type = Some(kind.into());
            entry.against_voucher = Some(reference.into());
            if let Some(order) = order {
                for (key, value) in [
                    ("advance_voucher_type", self.order_doctype()),
                    ("advance_voucher_no", order),
                ] {
                    entry.extra.insert(key.into(), Value::from(value));
                }
            }
            gl_map.push(entry.into());
        }
        let (amount, base) = if self.receiving() {
            (float(self.received_amount), float(self.base_received_amount))
        } else {
            (-float(self.paid_amount), -float(self.base_paid_amount))
        };
        let bank_currency = if self.receiving() {
            s(&self.paid_to_account_currency)
        } else {
            s(&self.paid_from_account_currency)
        };
        let mut bank = voucher.entry(
            ctx,
            &Side {
                account: bank_account,
                against: &party,
                account_currency: bank_currency,
                base,
                in_account: amount,
                in_transaction: in_transaction(bank_currency, amount, base, &transaction),
            },
            (&transaction.0, transaction.1),
        )?;
        bank.cost_center = cost_center;
        gl_map.push(bank.into());
        self.add_deductions(ctx, &voucher, &currency, &transaction, &party, &mut gl_map)?;
        Ok(gl_map)
    }

    /// `set_transaction_currency_and_rate`: mata uang asing pada `paid_from`, lalu `paid_to`.
    fn transaction_currency(&self, company_currency: &str) -> (String, f64) {
        let from = s(&self.paid_from_account_currency);
        let to = s(&self.paid_to_account_currency);
        if !from.is_empty() && from != company_currency {
            (from.to_string(), float(self.source_exchange_rate))
        } else if !to.is_empty() && to != company_currency {
            (to.to_string(), float(self.target_exchange_rate))
        } else {
            (company_currency.to_string(), 1.0)
        }
    }

    /// `add_deductions_gl_entries`: debit akun potongan (nilai negatif menjadi kredit).
    fn add_deductions(
        &self,
        ctx: &mut Ctx<'_>,
        voucher: &Voucher<'_>,
        currency: &str,
        transaction: &(String, f64),
        against: &str,
        gl_map: &mut Vec<Posting>,
    ) -> Result<()> {
        for row in &self.deductions {
            if row.amount.is_zero() {
                continue;
            }
            let value = float(row.amount);
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account: s(&row.account),
                    against,
                    account_currency: currency,
                    base: value,
                    in_account: value,
                    in_transaction: in_transaction(currency, value, value, transaction),
                },
                (&transaction.0, transaction.1),
            )?;
            entry.cost_center.clone_from(&row.cost_center);
            gl_map.push(entry.into());
        }
        Ok(())
    }

    /// `add_bank_gl_entries` transfer internal: kredit `paid_from`, debit `paid_to`.
    fn transfer_gl_map(
        &self,
        ctx: &mut Ctx<'_>,
        voucher: &Voucher<'_>,
        currency: &str,
    ) -> Result<Vec<Posting>> {
        let (from, to) = (s(&self.paid_from), s(&self.paid_to));
        let transaction = self.transaction_currency(currency);
        let mut gl_map: Vec<Posting> = Vec::new();
        let sides = [
            (
                from,
                to,
                s(&self.paid_from_account_currency),
                -float(self.paid_amount),
                -float(self.base_paid_amount),
            ),
            (
                to,
                from,
                s(&self.paid_to_account_currency),
                float(self.received_amount),
                float(self.base_received_amount),
            ),
        ];
        for (account, against, own, amount, base) in sides {
            let mut entry = voucher.entry(
                ctx,
                &Side {
                    account,
                    against,
                    account_currency: own,
                    base,
                    in_account: amount,
                    in_transaction: in_transaction(own, amount, base, &transaction),
                },
                (&transaction.0, transaction.1),
            )?;
            entry.cost_center = set(&self.cost_center).map(str::to_string);
            gl_map.push(entry.into());
        }
        self.add_deductions(ctx, voucher, currency, &transaction, from, &mut gl_map)?;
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

    /// `update_outstanding_amounts` (`set_missing_ref_details(force=True)`): sisa tagihan tiap referensi dibaca
    /// ulang setelah ledger berubah, saat submit dan batal.
    fn update_reference_outstanding(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let money = Money::of(ctx);
        let order = self.order_doctype();
        for row in &mut self.references {
            if row.allocated_amount.is_zero() {
                continue;
            }
            let kind = s(&row.reference_doctype);
            let Some(document) = store::get(ctx.store, kind, s(&row.reference_name))? else {
                continue;
            };
            let number = |key: &str| document.get(key).map_or(0.0, |v| float(flt(v)));
            let outstanding = money.flt(if kind == order {
                float(row.total_amount) - number("advance_paid")
            } else {
                number("outstanding_amount")
            });
            row.outstanding_amount = decimal(outstanding);
            store::set_value(
                ctx.store,
                "Payment Entry Reference",
                &row.base.name,
                &[("outstanding_amount", json(outstanding))],
            )?;
        }
        Ok(())
    }

    fn refresh_references(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for row in &self.references {
            if s(&row.reference_doctype) == self.invoice_doctype() {
                refresh_status(ctx, s(&row.reference_doctype), s(&row.reference_name))?;
            }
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
        let currency = self.validate_header(ctx)?;
        self.validate_references(ctx, &currency)?;
        validate_entry_requests(ctx, self)?;
        self.set_amounts(ctx)?;
        let (amount, currency) = if self.receiving() {
            (self.received_amount, &self.paid_to_account_currency)
        } else {
            (self.paid_amount, &self.paid_from_account_currency)
        };
        let currency = currency.clone();
        self.in_words = Some(money_in_words(ctx, amount, currency.as_deref())?);
        self.base_in_words.clone_from(&self.in_words);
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
        if !self.difference_amount.is_zero() {
            return throw(format!(
                "Difference Amount is {}. Add a row under Deductions or Loss, or change the amounts until it is zero.",
                self.difference_amount.normalize()
            ));
        }
        if !self.internal() {
            validate_party_frozen_disabled(ctx, s(&self.company), s(&self.party_type), s(&self.party))?;
        }
        self.update_payment_schedule(ctx, false)?;
        update_entry_requests(ctx, self, false)?;
        let before = outstanding_snapshot(ctx, &self.sales_invoices())?;
        let gl_map = self.gl_map(ctx)?;
        make_gl_entries(ctx, gl_map, PostingOptions::default())?;
        validate_posted_expenses(ctx, "Payment Entry", &self.base.name)?;
        self.book_exchange_gain_loss(ctx)?;
        refresh_changed(ctx, &before)?;
        update_dunnings_linked_to_payment(ctx, &self.paid_dunnings())?;
        self.update_order_advances(ctx)?;
        self.update_reference_outstanding(ctx)?;
        self.refresh_references(ctx)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        remove_from_bank_transaction(ctx, "Payment Entry", &self.base.name)?;
        let before = outstanding_snapshot(ctx, &self.sales_invoices())?;
        self.cancel_exchange_gain_loss(ctx)?;
        reverse_gl_entries(ctx, "Payment Entry", &self.base.name, PostingOptions::default())?;
        delink_payment_ledger(ctx, "Payment Entry", &self.base.name)?;
        self.update_payment_schedule(ctx, true)?;
        crate::payment_order::clear_payment_reference(ctx, &self.base.name)?;
        update_entry_requests(ctx, self, true)?;
        refresh_changed(ctx, &before)?;
        update_dunnings_linked_to_payment(ctx, &self.paid_dunnings())?;
        store::set_value(
            ctx.store,
            "Payment Entry",
            &self.base.name,
            &[("status", Value::from("Cancelled"))],
        )?;
        self.update_order_advances(ctx)?;
        self.update_reference_outstanding(ctx)?;
        self.refresh_references(ctx)
    }
}

/// Nilai dalam mata uang transaksi: sama dengan nilai akun bila mata uangnya sama, selain itu dari nilai
/// company dibagi kurs transaksi.
fn in_transaction(currency: &str, in_account: f64, base: f64, transaction: &(String, f64)) -> f64 {
    if currency == transaction.0 || transaction.1 == 0.0 {
        in_account
    } else {
        base / transaction.1
    }
}

/// Baris Payment Schedule dokumen dengan `payment_term` tertentu.
fn term_rows(ctx: &mut Ctx<'_>, doctype: &str, name: &str, term: &str) -> Result<Vec<Row>> {
    ctx.store.find(
        "Payment Schedule",
        &[
            ("parenttype", Value::from(doctype)),
            ("parent", Value::from(name)),
            ("payment_term", Value::from(term)),
        ],
    )
}
