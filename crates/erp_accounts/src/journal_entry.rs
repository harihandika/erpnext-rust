//! Journal Entry (ACC-05-012, sebagian). Port `accounts/doctype/journal_entry/journal_entry.py` dan
//! `services/gl_composer.py`.
//!
//! Submit memposting General Ledger (dan Payment Ledger untuk akun piutang/utang); cancel membalikkannya.
//!
//! Referensi Sales/Purchase Invoice (outstanding dan status) dan Sales/Purchase Order (uang muka) divalidasi
//! seperti `JournalEntryReferenceValidator`.
//!
//! Belum: kurs otomatis untuk akun valuta asing (rate harus diisi atau ada di Currency Exchange), pemotongan
//! pajak, aset, inter company, invoice discounting, akun stok saat perpetual inventory, batas kredit,
//! `get_outstanding_invoices`, dan rujukan selain invoice, order, Journal Entry, dan revaluasi kurs.

mod api;

use erp_accounts_core::GlEntry;
use erp_accounts_core::controllers::get_fiscal_year;
use erp_accounts_core::general_ledger::validate_accounting_period_on_doc_save;
use erp_accounts_core::general_ledger::{
    Posting, PostingOptions, delink_payment_ledger, make_gl_entries, reverse_gl_entries,
};
use erp_accounts_core::masters::validate_account_head;
use frappe_core::document::{self, Controller};
use frappe_core::float::rounded;
use frappe_core::format::money_in_words;
use frappe_core::meta::DocStatus;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::{FromPrimitive, ToPrimitive};
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::method::Method;
use frappe_core::num::cint;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Perm, Registry, Result, single};

use crate::bank::remove_from_bank_transaction;
use crate::budget::validate_posted_expenses;
use crate::common::{exchange_rate, require, set_advance_paid};
use crate::dunning::{outstanding_snapshot, refresh_changed};
use crate::sales_invoice::refresh_status;
use crate::{JournalEntry, JournalEntryAccount};

fn set(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn float(value: Decimal) -> f64 {
    value.to_f64().unwrap_or(0.0)
}

fn decimal(value: f64) -> Decimal {
    Decimal::from_f64(value).map_or(Decimal::ZERO, |d| d.round_dp(9).normalize())
}

fn row_of(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Row> {
    Ok(store::get(ctx.store, doctype, name)?.unwrap_or_default())
}

/// Presisi field mata uang dan `flt(x, p)` memakai metode pembulatan sistem.
struct Money {
    precision: u32,
    rounding: frappe_core::num::Rounding,
}

impl Money {
    fn of(ctx: &Ctx<'_>) -> Money {
        Money {
            precision: ctx
                .numbers
                .currency_precision
                .unwrap_or(ctx.numbers.number_format_precision),
            rounding: ctx.numbers.rounding,
        }
    }

    fn flt(&self, value: f64) -> f64 {
        rounded(value, self.precision, self.rounding)
    }
}

fn company_currency(ctx: &mut Ctx<'_>, company: &str) -> Result<String> {
    Ok(text(&row_of(ctx, "Company", company)?, "default_currency").to_string())
}

/// Jenis akun pihak: dari master Party Type, atau bawaan ERPNext.
fn party_account_type(ctx: &mut Ctx<'_>, party_type: &str) -> Result<Option<String>> {
    if ctx.registry.has("Party Type") {
        if let Some(row) = store::get(ctx.store, "Party Type", party_type)? {
            return Ok(Some(text(&row, "account_type").to_string()));
        }
    }
    Ok(match party_type {
        "Customer" => Some("Receivable".into()),
        "Supplier" => Some("Payable".into()),
        "Employee" | "Shareholder" => Some(String::new()),
        _ => None,
    })
}

impl JournalEntry {
    fn system_gain_loss(&self) -> bool {
        s(&self.voucher_type) == "Exchange Gain Or Loss" && self.multi_currency && self.is_system_generated
    }

    fn zero_allowed(&self) -> bool {
        s(&self.voucher_type) == "Exchange Gain Or Loss" && self.multi_currency
    }

    fn validate_party(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for (i, d) in self.accounts.iter().enumerate() {
            let idx = i + 1;
            let account_type = match set(&d.party_type) {
                Some(party_type) => match party_account_type(ctx, party_type)? {
                    Some(t) => Some((party_type, t)),
                    None => return throw(format!("Row {idx}: {party_type} is not a valid Party Type")),
                },
                None => None,
            };
            let kind = text(&row_of(ctx, "Account", s(&d.account))?, "account_type").to_string();
            if !matches!(kind.as_str(), "Receivable" | "Payable") {
                continue;
            }
            match account_type {
                Some((party_type, party_kind)) if set(&d.party).is_some() => {
                    if party_kind != kind && party_type != "Employee" {
                        return throw(format!(
                            "Row {idx}: Account {} and Party Type {party_type} have different account types",
                            s(&d.account)
                        ));
                    }
                }
                _ if !self.party_not_required => {
                    return throw(format!(
                        "Row {idx}: Party Type and Party is required for Receivable / Payable account {}",
                        s(&d.account)
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn validate_advance(&self) -> Result<()> {
        for (i, d) in self.accounts.iter().enumerate() {
            let idx = i + 1;
            let reference = s(&d.reference_type);
            if matches!(reference, "Sales Invoice" | "Purchase Invoice" | "Journal Entry") {
                continue;
            }
            let party_type = s(&d.party_type);
            let advance = s(&d.is_advance);
            let normal = (party_type == "Customer" && d.credit > Decimal::ZERO)
                || (party_type == "Supplier" && d.debit > Decimal::ZERO);
            if !normal && matches!(reference, "Sales Order" | "Purchase Order") && advance != "Yes" {
                return throw(format!(
                    "Row {idx}: Payment against Sales/Purchase Order should always be marked as advance"
                ));
            }
            if advance == "Yes" {
                if party_type == "Customer" && d.debit > Decimal::ZERO {
                    return throw(format!("Row {idx}: Advance against Customer must be credit"));
                }
                if party_type == "Supplier" && d.credit > Decimal::ZERO {
                    return throw(format!("Row {idx}: Advance against Supplier must be debit"));
                }
            }
        }
        Ok(())
    }

    /// Mata uang dan kurs per baris, lalu nilai dalam mata uang company.
    fn set_amounts(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company_currency = company_currency(ctx, s(&self.company))?;
        let money = Money::of(ctx);
        let mut foreign = false;
        for d in &mut self.accounts {
            let account = row_of(ctx, "Account", s(&d.account))?;
            d.account_currency = Some(match text(&account, "account_currency") {
                "" => company_currency.clone(),
                currency => currency.to_string(),
            });
            d.account_type = Some(text(&account, "account_type").to_string());
            foreign |= s(&d.account_currency) != company_currency;
        }
        if foreign && !self.multi_currency {
            return throw("Please check Multi Currency option to allow accounts with other currency");
        }
        for (i, d) in self.accounts.iter_mut().enumerate() {
            if s(&d.account_currency) == company_currency {
                d.exchange_rate = Decimal::ONE;
            } else if d.exchange_rate.is_zero() || d.exchange_rate == Decimal::ONE {
                if let Some(rate) =
                    exchange_rate(ctx, s(&d.account_currency), &company_currency, self.posting_date)?
                {
                    d.exchange_rate = rate;
                }
            }
            if d.exchange_rate.is_zero() {
                return throw(format!("Row {}: Exchange Rate is mandatory", i + 1));
            }
        }
        if self.zero_allowed() {
            return Ok(());
        }
        for d in &mut self.accounts {
            let debit = money.flt(float(d.debit_in_account_currency));
            let credit = money.flt(float(d.credit_in_account_currency));
            d.debit_in_account_currency = decimal(debit);
            d.credit_in_account_currency = decimal(credit);
            d.debit = decimal(money.flt(debit * float(d.exchange_rate)));
            d.credit = decimal(money.flt(credit * float(d.exchange_rate)));
        }
        Ok(())
    }

    fn set_totals(&mut self, ctx: &Ctx<'_>) -> Result<()> {
        let money = Money::of(ctx);
        let (mut debit, mut credit) = (0.0, 0.0);
        for d in &self.accounts {
            if !d.debit.is_zero() && !d.credit.is_zero() {
                return throw("You cannot credit and debit same account at the same time");
            }
            debit = money.flt(debit + money.flt(float(d.debit)));
            credit = money.flt(credit + money.flt(float(d.credit)));
        }
        self.total_debit = decimal(debit);
        self.total_credit = decimal(credit);
        self.difference = decimal(money.flt(debit - credit));
        Ok(())
    }

    /// Nama dokumen rujukan per jenis, tanpa duplikat.
    fn referenced(&self, doctype: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for d in &self.accounts {
            let name = s(&d.reference_name);
            if s(&d.reference_type) == doctype && !name.is_empty() && !out.iter().any(|n| n == name) {
                out.push(name.to_string());
            }
        }
        out
    }

    /// `JournalEntryReferenceValidator`: arah, pihak dan akun tiap baris rujukan, lalu total per dokumen
    /// terhadap sisa invoice atau nilai order.
    fn validate_references(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let money = Money::of(ctx);
        let company_currency = company_currency(ctx, s(&self.company))?;
        // (jenis, nama, akun, total)
        let mut totals: Vec<(String, String, String, f64)> = Vec::new();
        for (i, row) in self.accounts.iter_mut().enumerate() {
            let idx = i + 1;
            if set(&row.reference_type).is_none() {
                row.reference_name = None;
            }
            if set(&row.reference_name).is_none() {
                row.reference_type = None;
                continue;
            }
            let kind = s(&row.reference_type).to_string();
            let name = s(&row.reference_name).to_string();
            // booking tangguhan: akunnya mengikuti baris invoice, tanpa pihak dan tanpa total rujukan
            if crate::deferred::is_deferred_voucher(s(&self.voucher_type))
                && matches!(kind.as_str(), "Sales Invoice" | "Purchase Invoice")
            {
                if let Some(detail) = set(&row.reference_detail_no) {
                    let debit = row.debit > Decimal::ZERO;
                    let expected = crate::deferred::booking_account(ctx, &kind, detail, debit)?;
                    if expected != s(&row.account) || set(&row.party).is_some() {
                        return throw(format!(
                            "Row {idx}: Account does not match the deferred booking of {kind} {name}"
                        ));
                    }
                    continue;
                }
            }
            let (party_field, account_field) = match kind.as_str() {
                "Sales Invoice" => ("customer", Some("debit_to")),
                "Purchase Invoice" => ("supplier", Some("credit_to")),
                "Sales Order" => ("customer", None),
                "Purchase Order" => ("supplier", None),
                _ => continue,
            };
            if kind == "Sales Order" && row.debit > Decimal::ZERO {
                return throw(format!("Row {idx}: Debit entry can not be linked with a {kind}"));
            }
            if kind == "Purchase Order" && row.credit > Decimal::ZERO {
                return throw(format!("Row {idx}: Credit entry can not be linked with a {kind}"));
            }
            let amount = if matches!(kind.as_str(), "Sales Order" | "Sales Invoice") {
                float(row.credit_in_account_currency)
            } else {
                float(row.debit_in_account_currency)
            };
            match totals.iter_mut().find(|t| t.0 == kind && t.1 == name) {
                Some(entry) => {
                    entry.2 = s(&row.account).to_string();
                    entry.3 += amount;
                }
                None => totals.push((kind.clone(), name.clone(), s(&row.account).to_string(), amount)),
            }
            let document = if ctx.registry.has(&kind) {
                store::get(ctx.store, &kind, &name)?
            } else {
                None
            };
            let Some(document) = document else {
                return throw(format!("Row {idx}: Invalid reference {name}"));
            };
            let party = text(&document, party_field);
            match account_field {
                Some(field) => {
                    let expected = crate::invoice_discounting::invoice_party_account(
                        ctx,
                        &kind,
                        &name,
                        text(&document, field),
                    )?;
                    if s(&self.voucher_type) != "Exchange Gain Or Loss"
                        && (party != s(&row.party) || expected != s(&row.account))
                    {
                        let (label, account_label) = if field == "debit_to" {
                            ("Customer", "Debit To")
                        } else {
                            ("Supplier", "Credit To")
                        };
                        return throw(format!(
                            "Row {idx}: Party / Account does not match with {label} / {account_label} in {kind} {name}"
                        ));
                    }
                }
                None => {
                    if party != s(&row.party) {
                        return throw(format!(
                            "Row {idx}: {} {} does not match with {kind}",
                            s(&row.party_type),
                            s(&row.party)
                        ));
                    }
                }
            }
        }
        let note = matches!(s(&self.voucher_type), "Debit Note" | "Credit Note");
        for (kind, name, account, total) in &totals {
            let document = row_of(ctx, kind, name)?;
            let number = |key: &str| document.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)));
            let submitted = cint(document.get("docstatus").unwrap_or(&Value::Null), 0) == 1;
            if matches!(kind.as_str(), "Sales Order" | "Purchase Order") {
                if !submitted {
                    return throw(format!("{kind} {name} is not submitted"));
                }
                if number("per_billed") >= 100.0 {
                    return throw(format!("{kind} {name} is fully billed"));
                }
                if text(&document, "status") == "Closed" {
                    return throw(format!("{kind} {name} is closed"));
                }
                let account_currency =
                    text(&row_of(ctx, "Account", account)?, "account_currency").to_string();
                let voucher_total = if account_currency.is_empty() || account_currency == company_currency {
                    number("base_grand_total")
                } else {
                    number("grand_total")
                };
                if money.flt(voucher_total) < money.flt(number("advance_paid") + total) {
                    return throw(format!(
                        "Advance paid against {kind} {name} cannot be greater than Grand Total {}",
                        money.flt(voucher_total)
                    ));
                }
                continue;
            }
            if note {
                continue;
            }
            if !submitted {
                return throw(format!("{kind} {name} is not submitted"));
            }
            let outstanding = number("outstanding_amount");
            if *total != 0.0 && money.flt(outstanding) < money.flt(*total) {
                return throw(format!(
                    "Payment against {kind} {name} cannot be greater than Outstanding Amount {}",
                    money.flt(outstanding)
                ));
            }
            // `_validate_block_invoice`
            if kind == "Purchase Invoice" && cint(document.get("on_hold").unwrap_or(&Value::Null), 0) != 0 {
                let release = text(&document, "release_date");
                if release.is_empty() || release > ctx.now().date().to_string().as_str() {
                    return throw(format!("{kind} {name} is blocked and on hold until {release}."));
                }
            }
        }
        Ok(())
    }

    /// Status invoice, Dunning, dan uang muka order setelah Payment Ledger berubah.
    fn update_references(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for doctype in ["Sales Invoice", "Purchase Invoice"] {
            for name in self.referenced(doctype) {
                refresh_status(ctx, doctype, &name)?;
            }
        }
        for doctype in ["Sales Order", "Purchase Order"] {
            for name in self.referenced(doctype) {
                set_advance_paid(ctx, doctype, &name)?;
            }
        }
        Ok(())
    }

    /// `validate_against_jv`.
    fn validate_against_journal(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for (i, row) in self.accounts.iter().enumerate() {
            if s(&row.reference_type) != "Journal Entry" {
                continue;
            }
            let account = s(&row.account);
            let reference = s(&row.reference_name);
            if !self.system_gain_loss() {
                let root_type = text(&row_of(ctx, "Account", account)?, "root_type").to_string();
                if root_type == "Asset" && row.debit > Decimal::ZERO {
                    return throw(format!(
                        "Row #{}: For {account}, you can select reference document only if account gets credited",
                        i + 1
                    ));
                }
                if root_type == "Liability" && row.credit > Decimal::ZERO {
                    return throw(format!(
                        "Row #{}: For {account}, you can select reference document only if account gets debited",
                        i + 1
                    ));
                }
            }
            if reference == self.base.name {
                return throw("You can not enter current voucher in 'Against Journal Entry' column");
            }
            let filters = [
                ("account", Value::from(account)),
                ("docstatus", Value::from(1)),
                ("parent", Value::from(reference)),
            ];
            let against: Vec<Row> = ctx
                .store
                .find("Journal Entry Account", &filters)?
                .into_iter()
                .filter(|r| matches!(text(r, "reference_type"), "" | "Sales Order" | "Purchase Order"))
                .collect();
            if against.is_empty() {
                if s(&self.voucher_type) != "Exchange Gain Or Loss" {
                    return throw(format!(
                        "Journal Entry {reference} does not have account {account} or already matched against other voucher"
                    ));
                }
                continue;
            }
            let side = if row.credit > Decimal::ZERO {
                "debit"
            } else {
                "credit"
            };
            let unmatched = against.iter().any(|r| {
                r.get(side)
                    .is_some_and(|v| frappe_core::num::flt(v) > Decimal::ZERO)
            });
            if !unmatched && !self.system_gain_loss() {
                return throw(format!(
                    "Against Journal Entry {reference} does not have any unmatched {side} entry"
                ));
            }
        }
        Ok(())
    }

    fn set_against_account(&mut self) {
        let names = |pick: fn(&JournalEntryAccount) -> Decimal, accounts: &[JournalEntryAccount]| {
            let mut out: Vec<String> = Vec::new();
            for d in accounts.iter().filter(|d| pick(d) > Decimal::ZERO) {
                let name = set(&d.party).unwrap_or_else(|| s(&d.account)).to_string();
                if !out.contains(&name) {
                    out.push(name);
                }
            }
            out.join(", ")
        };
        let debited = names(|d| d.debit, &self.accounts);
        let credited = names(|d| d.credit, &self.accounts);
        for d in &mut self.accounts {
            if d.debit > Decimal::ZERO {
                d.against_account = Some(credited.clone());
            }
            if d.credit > Decimal::ZERO {
                d.against_account = Some(debited.clone());
            }
        }
    }

    /// `set_print_format_fields`.
    fn set_print_fields(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let (mut party_type, mut party) = (String::new(), String::new());
        let (mut bank, mut party_amount) = (Decimal::ZERO, Decimal::ZERO);
        let (mut bank_currency, mut party_currency) = (String::new(), String::new());
        for row in &self.accounts {
            let amount = if row.debit_in_account_currency.is_zero() {
                row.credit_in_account_currency
            } else {
                row.debit_in_account_currency
            };
            if matches!(s(&row.party_type), "Customer" | "Supplier") && set(&row.party).is_some() {
                party_type = s(&row.party_type).into();
                if party.is_empty() {
                    party = s(&row.party).into();
                }
                if party == s(&row.party) {
                    party_amount += amount;
                    party_currency = s(&row.account_currency).into();
                }
            } else {
                let kind = text(&row_of(ctx, "Account", s(&row.account))?, "account_type").to_string();
                if matches!(kind.as_str(), "Bank" | "Cash") {
                    bank += amount;
                    bank_currency = s(&row.account_currency).into();
                }
            }
        }
        let (mut total, mut currency) = (Decimal::ZERO, None);
        if !party_type.is_empty() && !party.is_empty() {
            let field = if party_type == "Customer" {
                "customer_name"
            } else {
                "supplier_name"
            };
            let name = if ctx.registry.has(&party_type) {
                text(&row_of(ctx, &party_type, &party)?, field).to_string()
            } else {
                String::new()
            };
            self.pay_to_recd_from = Some(if name.is_empty() { party } else { name });
            (total, currency) = if bank.is_zero() {
                (party_amount, Some(party_currency))
            } else {
                (bank, Some(bank_currency))
            };
        }
        self.total_amount = total;
        self.total_amount_in_words = Some(money_in_words(ctx, total, currency.as_deref())?);
        self.total_amount_currency = currency;
        Ok(())
    }

    /// `build_gl_map`.
    pub fn gl_map(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Posting>> {
        let company = s(&self.company).to_string();
        let date = self.posting_date.unwrap_or_else(|| ctx.now().date());
        let fiscal_year = get_fiscal_year(ctx, date, Some(&company))?.0;
        let money = Money::of(ctx);
        let mut transaction_currency = company_currency(ctx, &company)?;
        let mut transaction_rate = 1.0;
        if self.multi_currency {
            if let Some(row) = self
                .accounts
                .iter()
                .find(|r| s(&r.account_currency) != transaction_currency)
            {
                transaction_currency = s(&row.account_currency).to_string();
                transaction_rate = float(row.exchange_rate);
            }
        }
        let mut gl_map = Vec::new();
        for d in &self.accounts {
            if d.debit.is_zero() && d.credit.is_zero() && s(&self.voucher_type) != "Exchange Gain Or Loss" {
                continue;
            }
            let (debit, credit) = (money.flt(float(d.debit)), money.flt(float(d.credit)));
            let in_account = (
                money.flt(float(d.debit_in_account_currency)),
                money.flt(float(d.credit_in_account_currency)),
            );
            let in_transaction = if transaction_currency == s(&d.account_currency) {
                in_account
            } else {
                (debit / transaction_rate, credit / transaction_rate)
            };
            let remarks: Vec<&str> = [set(&d.user_remark), set(&self.remark)]
                .into_iter()
                .flatten()
                .collect();
            let advance = matches!(s(&d.reference_type), "Sales Order" | "Purchase Order");
            let mut entry = GlEntry {
                company: self.company.clone(),
                posting_date: Some(date),
                fiscal_year: Some(fiscal_year.clone()),
                voucher_type: Some("Journal Entry".into()),
                voucher_no: Some(self.base.name.clone()),
                voucher_subtype: self.voucher_type.clone(),
                is_opening: Some(set(&self.is_opening).unwrap_or("No").into()),
                account: d.account.clone(),
                party_type: d.party_type.clone(),
                party: d.party.clone(),
                due_date: self.due_date,
                against: d.against_account.clone(),
                debit: decimal(debit),
                credit: decimal(credit),
                account_currency: d.account_currency.clone(),
                debit_in_account_currency: decimal(in_account.0),
                credit_in_account_currency: decimal(in_account.1),
                transaction_currency: Some(transaction_currency.clone()),
                transaction_exchange_rate: decimal(transaction_rate),
                debit_in_transaction_currency: decimal(in_transaction.0),
                credit_in_transaction_currency: decimal(in_transaction.1),
                against_voucher_type: d.reference_type.clone(),
                against_voucher: d.reference_name.clone(),
                remarks: Some(remarks.join("\n")),
                voucher_detail_no: d.reference_detail_no.clone(),
                cost_center: d.cost_center.clone(),
                project: d.project.clone(),
                finance_book: self.finance_book.clone(),
                ..GlEntry::default()
            };
            for (key, value) in [
                ("advance_voucher_type", &d.advance_voucher_type),
                ("advance_voucher_no", &d.advance_voucher_no),
            ] {
                if let Some(value) = set(value) {
                    entry.extra.insert(key.into(), Value::from(value));
                }
            }
            if advance {
                entry.against_voucher_type = Some("Journal Entry".into());
                entry.against_voucher = Some(self.base.name.clone());
            }
            gl_map.push(entry.into());
        }
        Ok(gl_map)
    }

    fn posting_options(ctx: &mut Ctx<'_>) -> Result<PostingOptions> {
        let mut options = PostingOptions::default();
        if ctx.registry.has("Accounts Settings") {
            let merge = single::get_value(ctx, "Accounts Settings", "merge_similar_account_heads")?;
            options.merge_entries = cint(&merge, 0) != 0;
        }
        Ok(options)
    }
}

impl Controller for JournalEntry {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &[
            "GL Entry",
            "Stock Ledger Entry",
            "Payment Ledger Entry",
            "Advance Payment Ledger Entry",
        ]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        validate_accounting_period_on_doc_save(ctx, Self::DOCTYPE, s(&self.company), self.posting_date)?;
        if s(&self.voucher_type) == "Opening Entry" {
            self.is_opening = Some("Yes".into());
        }
        if set(&self.is_opening).is_none() {
            self.is_opening = Some("No".into());
        }
        self.clearance_date = None;
        if self.accounts.is_empty() {
            return throw("Accounts table cannot be blank.");
        }
        let company = s(&self.company).to_string();
        for (i, d) in self.accounts.iter().enumerate() {
            if let Some(account) = set(&d.account) {
                validate_account_head(ctx, i + 1, account, &company, "Journal Entry")?;
            }
        }
        self.validate_party(ctx)?;
        self.validate_advance()?;
        if let Some(row) = self.accounts.iter().find(|d| {
            !matches!(
                s(&d.reference_type),
                "" | "Journal Entry"
                    | "Exchange Rate Revaluation"
                    | "Sales Invoice"
                    | "Purchase Invoice"
                    | "Sales Order"
                    | "Purchase Order"
                    | "Invoice Discounting"
            ) && !(s(&d.reference_type) == "Payment Entry" && self.zero_allowed())
        }) {
            return throw(format!(
                "Reference Type {} is not supported yet for Journal Entry",
                s(&row.reference_type)
            ));
        }
        self.set_amounts(ctx)?;
        if !self.zero_allowed() {
            if let Some(i) = self
                .accounts
                .iter()
                .position(|d| d.debit.is_zero() && d.credit.is_zero())
            {
                return throw(format!(
                    "Row {}: Both Debit and Credit values cannot be zero",
                    i + 1
                ));
            }
        }
        self.set_totals(ctx)?;
        self.validate_against_journal(ctx)?;
        self.validate_references(ctx)?;
        if self.base.docstatus == DocStatus::Draft {
            self.set_against_account();
        }
        if let Some(cheque) = set(&self.cheque_no) {
            let Some(date) = self.cheque_date else {
                return Err(Error::validation_kind(
                    "MandatoryError",
                    "Please enter Reference date",
                ));
            };
            if !self.custom_remark {
                self.remark = Some(format!("Reference #{cheque} dated {}", date.format("%d-%m-%Y")));
            }
        }
        self.set_print_fields(ctx)?;
        if set(&self.title).is_none() {
            self.title = set(&self.pay_to_recd_from)
                .map(str::to_string)
                .or_else(|| self.accounts.first().and_then(|a| a.account.clone()));
        }
        Ok(())
    }

    fn before_submit(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if !self.zero_allowed() && !self.difference.is_zero() {
            return throw(format!(
                "Total Debit must be equal to Total Credit. The difference is {}",
                self.difference.normalize()
            ));
        }
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // validate_cheque_info
        if s(&self.voucher_type) == "Bank Entry"
            && (set(&self.cheque_no).is_none() || self.cheque_date.is_none())
        {
            return throw("Reference No & Reference Date is required for Bank Entry");
        }
        if self.cheque_date.is_some() && set(&self.cheque_no).is_none() {
            return throw("Reference No is mandatory if you entered Reference Date");
        }
        let options = Self::posting_options(ctx)?;
        let gl_map = self.gl_map(ctx)?;
        let before = outstanding_snapshot(ctx, &self.referenced("Sales Invoice"))?;
        make_gl_entries(ctx, gl_map, options)?;
        validate_posted_expenses(ctx, "Journal Entry", &self.base.name)?;
        refresh_changed(ctx, &before)?;
        crate::invoice_discounting::update_from_journal(ctx, self)?;
        self.update_references(ctx)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        remove_from_bank_transaction(ctx, "Journal Entry", &self.base.name)?;
        let options = Self::posting_options(ctx)?;
        let before = outstanding_snapshot(ctx, &self.referenced("Sales Invoice"))?;
        reverse_gl_entries(ctx, "Journal Entry", &self.base.name, options)?;
        // baris hasil rekonsiliasi tidak ditemukan lewat GL Entry, yang masih tanpa voucher lawan
        delink_payment_ledger(ctx, "Journal Entry", &self.base.name)?;
        refresh_changed(ctx, &before)?;
        crate::invoice_discounting::update_from_journal(ctx, self)?;
        self.update_references(ctx)
    }
}

/// `map_reverse_journal_entry` (ACC-06-003): draft pembalik (debit dan kredit ditukar) dari jurnal tersubmit.
/// Field `no_copy` tidak ikut; `cheque_no`/`cheque_date` disalin hanya untuk Bank Entry.
pub fn map_reverse_journal_entry(ctx: &mut Ctx<'_>, source: &str) -> Result<JournalEntry> {
    let original: JournalEntry = document::get(ctx, source)?;
    if let Some(of) = set(&original.reversal_of) {
        return Err(Error::validation(format!(
            "{source} is already a Reverse Journal Entry of {of}. Cancel it instead of reversing it."
        )));
    }
    let filters = [
        ("reversal_of", Value::from(source)),
        ("docstatus", Value::from(1)),
    ];
    if let Some(existing) = ctx.store.find(JournalEntry::DOCTYPE, &filters)?.first() {
        let name = existing.get("name").and_then(Value::as_str).unwrap_or("");
        return Err(Error::validation(format!(
            "A Reverse Journal Entry {name} already exists for this Journal Entry."
        )));
    }
    if original.base.docstatus != DocStatus::Submitted {
        return Err(Error::validation(
            "Cannot map because following condition fails: docstatus=1",
        ));
    }
    let mut doc = serde_json::to_value(&original)?;
    let identity = [
        "name",
        "docstatus",
        "creation",
        "modified",
        "owner",
        "modified_by",
        "amended_from",
    ];
    let no_copy = [
        "title",
        "posting_date",
        "user_remark",
        "total_debit",
        "total_credit",
        "difference",
        "total_amount_currency",
        "total_amount",
        "total_amount_in_words",
        "clearance_date",
        "remark",
        "pay_to_recd_from",
        "select_print_heading",
        "payment_order",
        "auto_repeat",
        "from_template",
        "is_system_generated",
        "party_not_required",
    ];
    if let Some(map) = doc.as_object_mut() {
        for key in identity.iter().chain(&no_copy) {
            map.remove(*key);
        }
        if s(&original.voucher_type) != "Bank Entry" {
            map.remove("cheque_no");
            map.remove("cheque_date");
        }
    }
    let line_no_copy = [
        "parent",
        "reference_due_date",
        "is_advance",
        "user_remark",
        "against_account",
        "reference_detail_no",
        "advance_voucher_type",
        "advance_voucher_no",
    ];
    if let Some(lines) = doc.get_mut("accounts").and_then(Value::as_array_mut) {
        for line in lines.iter_mut().filter_map(Value::as_object_mut) {
            for key in identity.iter().chain(&line_no_copy) {
                line.remove(*key);
            }
            for (debit, credit) in [
                ("debit", "credit"),
                ("debit_in_account_currency", "credit_in_account_currency"),
            ] {
                let (a, b) = (line.remove(debit), line.remove(credit));
                line.insert(debit.into(), b.unwrap_or(Value::from(0)));
                line.insert(credit.into(), a.unwrap_or(Value::from(0)));
            }
        }
    }
    doc["reversal_of"] = Value::from(source);
    doc["posting_date"] = Value::from(ctx.now().date().to_string());
    Ok(serde_json::from_value(doc)?)
}

/// Endpoint Journal Entry.
pub fn register(reg: &mut Registry) {
    api::register(reg);
    reg.whitelist(
        "erpnext.accounts.doctype.journal_entry.mapper.make_reverse_journal_entry",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let source = args.get("source_name").and_then(Value::as_str).unwrap_or("");
            require(ctx, JournalEntry::DOCTYPE, Perm::Read, source)?;
            require(ctx, JournalEntry::DOCTYPE, Perm::Create, "")?;
            Ok(serde_json::to_value(map_reverse_journal_entry(ctx, source)?)?)
        })
        .methods(&["POST"]),
    );
}
