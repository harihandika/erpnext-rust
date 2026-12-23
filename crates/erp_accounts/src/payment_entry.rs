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
use frappe_core::document::Controller;
use frappe_core::format::money_in_words;
use frappe_core::meta::DocStatus;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::{cint, flt};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result};

use crate::PaymentEntry;
use crate::bank::remove_from_bank_transaction;
use crate::common::{Money, Side, Voucher, decimal, float, json, row_of, s, set, text, through_json, throw};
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
        // `set_received_amount`: pada satu mata uang, hanya transfer internal yang boleh menerima lebih kecil
        // (selisihnya biaya pada deductions).
        if party_side.is_some() || self.received_amount.is_zero() {
            self.received_amount = self.paid_amount;
        }
        if self.received_amount > self.paid_amount {
            return throw("Received Amount cannot be greater than Paid Amount");
        }
        self.base_paid_amount = self.paid_amount;
        self.base_received_amount = self.received_amount;
        // `set_amounts_after_tax` tanpa pajak.
        self.paid_amount_after_tax = self.paid_amount;
        self.base_paid_amount_after_tax = self.paid_amount;
        self.received_amount_after_tax = self.received_amount;
        self.base_received_amount_after_tax = self.received_amount;
        self.validate_deductions(ctx, &company, &currency)?;
        Ok(currency)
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

    /// `set_unallocated_amount` dan `set_difference_amount` untuk satu mata uang.
    fn set_amounts(&mut self, ctx: &mut Ctx<'_>) {
        let money = Money::of(ctx);
        let paid = float(self.paid_amount);
        let total = float(self.total_allocated_amount);
        let deductions: f64 = self.deductions.iter().map(|d| float(d.amount)).sum();
        let own: f64 = self
            .deductions
            .iter()
            .filter(|d| !d.is_exchange_gain_loss)
            .map(|d| float(d.amount))
            .sum();
        let (unallocated, difference) = match s(&self.payment_type) {
            "Receive" => {
                let unallocated = (paid + own - total).max(0.0);
                (unallocated, total + unallocated - paid)
            }
            "Pay" => {
                let unallocated = (paid - own - total).max(0.0);
                (unallocated, paid - total - unallocated)
            }
            _ => (0.0, paid - float(self.received_amount)),
        };
        self.unallocated_amount = decimal(money.flt(unallocated));
        self.difference_amount = decimal(money.flt(difference - deductions));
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
            let grand_total = if number("rounded_total") != 0.0 {
                number("rounded_total")
            } else {
                number("grand_total")
            };
            let outstanding = if kind == doctype {
                let account_field = if doctype == "Sales Invoice" {
                    "debit_to"
                } else {
                    "credit_to"
                };
                if text(&document, account_field) != party_account {
                    return throw(format!(
                        "Row #{idx}: {kind} {name} uses account {}, not {party_account}",
                        text(&document, account_field)
                    ));
                }
                money.flt(number("outstanding_amount"))
            } else {
                // order: sisa yang belum dibayar uang muka, dalam mata uang akun pihak
                let rate = if text(&document, "currency") == currency {
                    1.0
                } else {
                    number("conversion_rate")
                };
                money.flt(grand_total * rate - number("advance_paid"))
            };
            row.total_amount = decimal(number("grand_total"));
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
                let rate = if text(&document, "currency") == currency {
                    1.0
                } else {
                    number("conversion_rate")
                };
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
        }
        self.total_allocated_amount = decimal(total);
        self.base_total_allocated_amount = self.total_allocated_amount;
        Ok(())
    }

    /// `update_payment_schedule`: `paid_amount` dan sisa termin yang direferensikan.
    fn update_payment_schedule(&self, ctx: &mut Ctx<'_>, cancel: bool) -> Result<()> {
        let company = row_of(ctx, "Company", s(&self.company))?;
        let company_currency = text(&company, "default_currency").to_string();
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
            // alokasi dalam mata uang akun pihak (= company) ke mata uang dokumen
            let mut amount = float(row.allocated_amount);
            if text(&document, "currency") != company_currency {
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

    /// `set_total_advance_paid` order yang direferensikan: jumlah alokasi Payment Entry tersubmit.
    fn update_order_advances(&self, ctx: &mut Ctx<'_>, submitting: bool) -> Result<()> {
        let order_doctype = self.order_doctype();
        let money = Money::of(ctx);
        let mut orders: Vec<&str> = self
            .references
            .iter()
            .filter(|r| s(&r.reference_doctype) == order_doctype)
            .map(|r| s(&r.reference_name))
            .collect();
        orders.sort_unstable();
        orders.dedup();
        for order in orders {
            let mut total: f64 = if submitting {
                self.references
                    .iter()
                    .filter(|r| s(&r.reference_doctype) == order_doctype && s(&r.reference_name) == order)
                    .map(|r| float(r.allocated_amount))
                    .sum()
            } else {
                0.0
            };
            let filters = [
                ("reference_doctype", Value::from(order_doctype)),
                ("reference_name", Value::from(order)),
            ];
            for row in ctx.store.find("Payment Entry Reference", &filters)? {
                let parent = text(&row, "parent");
                if parent == self.base.name {
                    continue;
                }
                let submitted = store::get(ctx.store, "Payment Entry", parent)?
                    .is_some_and(|p| p.get("docstatus").map_or(0, |v| cint(v, 0)) == 1);
                if submitted {
                    total += row.get("allocated_amount").map_or(0.0, |v| float(flt(v)));
                }
            }
            store::set_value(
                ctx.store,
                order_doctype,
                order,
                &[("advance_paid", json(money.flt(total)))],
            )?;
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
        let mut allocations: Vec<(&str, &str, f64)> = self
            .references
            .iter()
            .map(|r| {
                let amount = float(r.allocated_amount);
                if s(&r.reference_doctype) == self.order_doctype() {
                    ("Payment Entry", self.base.name.as_str(), amount)
                } else {
                    (self.invoice_doctype(), s(&r.reference_name), amount)
                }
            })
            .collect();
        if !self.unallocated_amount.is_zero() {
            allocations.push((
                "Payment Entry",
                self.base.name.as_str(),
                float(self.unallocated_amount),
            ));
        }
        let mut gl_map: Vec<Posting> = Vec::new();
        for (kind, reference, amount) in allocations {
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
            if entry.cost_center.is_none() && kind == "Sales Invoice" {
                entry.cost_center = store::get(ctx.store, kind, reference)?
                    .map(|r| text(&r, "cost_center").to_string())
                    .filter(|c| !c.is_empty());
            }
            entry.against_voucher_type = Some(kind.into());
            entry.against_voucher = Some(reference.into());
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
        self.add_deductions(ctx, &voucher, &currency, &party, &mut gl_map)?;
        Ok(gl_map)
    }

    /// `add_deductions_gl_entries`: debit akun potongan (nilai negatif menjadi kredit).
    fn add_deductions(
        &self,
        ctx: &mut Ctx<'_>,
        voucher: &Voucher<'_>,
        currency: &str,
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
                    in_transaction: value,
                },
                (currency, 1.0),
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
        let mut gl_map: Vec<Posting> = Vec::new();
        let sides = [
            (from, to, -float(self.paid_amount)),
            (to, from, float(self.received_amount)),
        ];
        for (account, against, value) in sides {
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
        self.add_deductions(ctx, voucher, currency, from, &mut gl_map)?;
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
        self.set_amounts(ctx);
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
        let before = outstanding_snapshot(ctx, &self.sales_invoices())?;
        let gl_map = self.gl_map(ctx)?;
        make_gl_entries(ctx, gl_map, PostingOptions::default())?;
        refresh_changed(ctx, &before)?;
        update_dunnings_linked_to_payment(ctx, &self.paid_dunnings())?;
        self.update_order_advances(ctx, true)?;
        self.refresh_references(ctx)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        remove_from_bank_transaction(ctx, "Payment Entry", &self.base.name)?;
        let before = outstanding_snapshot(ctx, &self.sales_invoices())?;
        reverse_gl_entries(ctx, "Payment Entry", &self.base.name, PostingOptions::default())?;
        delink_payment_ledger(ctx, "Payment Entry", &self.base.name)?;
        self.update_payment_schedule(ctx, true)?;
        refresh_changed(ctx, &before)?;
        update_dunnings_linked_to_payment(ctx, &self.paid_dunnings())?;
        store::set_value(
            ctx.store,
            "Payment Entry",
            &self.base.name,
            &[("status", Value::from("Cancelled"))],
        )?;
        self.update_order_advances(ctx, false)?;
        self.refresh_references(ctx)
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
