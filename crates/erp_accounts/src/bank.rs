//! Bank Transaction (ACC-05-004), Bank Clearance (ACC-03-002), dan fungsi clearance date yang dipakai Bank
//! Reconciliation Tool. Port `bank_transaction.py` dan `bank_clearance.py`.
//!
//! Belum: `save_version` pada voucher saat clearance
//! date berubah, dan permission per voucher.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use frappe_core::document::{self, Controller};
use frappe_core::format::fmt_money;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::method::Method;
use frappe_core::num::{cint, flt};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Perm, Registry, Result, single};

use crate::common::{Money, decimal, doc_arg, flag, float, require, row_of, s, set, text, throw};
use crate::{BankClearance, BankClearanceDetail, BankTransaction, BankTransactionPayments};

/// `bank_reconciliation_doctypes` di hooks.py.
pub const RECONCILIATION_DOCTYPES: [&str; 4] = [
    "Payment Entry",
    "Journal Entry",
    "Purchase Invoice",
    "Sales Invoice",
];

thread_local! {
    /// Bank Transaction yang sedang diubah dari transaksi lain (`flags.updating_linked_bank_transaction`).
    static LINKED_UPDATES: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

fn is_linked_update(name: &str) -> bool {
    LINKED_UPDATES.with(|set| set.borrow().contains(name))
}

pub(crate) fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(flt(v)))
}

pub(crate) fn date_of(row: &Row, key: &str) -> Option<NaiveDate> {
    let value = text(row, key);
    NaiveDate::parse_from_str(value.get(..10).unwrap_or(value), "%Y-%m-%d").ok()
}

pub(crate) fn submitted(row: &Row) -> bool {
    row.get("docstatus").is_some_and(|v| cint(v, 0) == 1)
}

pub(crate) fn date_value(date: Option<NaiveDate>) -> Value {
    date.map_or(Value::Null, |d| Value::from(d.to_string()))
}

/// Akun GL satu Bank Account.
pub(crate) fn gl_account_of(ctx: &mut Ctx<'_>, bank_account: &str) -> Result<String> {
    Ok(text(&row_of(ctx, "Bank Account", bank_account)?, "account").to_string())
}

// ---------------------------------------------------------------------------------------------------------
// Alokasi

/// `get_related_bank_gl_entries`: nilai GL akun bank per voucher.
fn related_bank_gl_entries(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<HashMap<String, f64>> {
    let rows = ctx.store.find(
        "GL Entry",
        &[
            ("voucher_type", Value::from(doctype)),
            ("voucher_no", Value::from(name)),
            ("is_cancelled", Value::from(0)),
        ],
    )?;
    let mut out: HashMap<String, f64> = HashMap::new();
    let mut bank_accounts: HashMap<String, bool> = HashMap::new();
    for row in rows {
        let account = text(&row, "account").to_string();
        let is_bank = match bank_accounts.get(&account) {
            Some(known) => *known,
            None => {
                let known = text(&row_of(ctx, "Account", &account)?, "account_type") == "Bank";
                bank_accounts.insert(account.clone(), known);
                known
            }
        };
        if is_bank {
            *out.entry(account).or_insert(0.0) +=
                (num(&row, "credit_in_account_currency") - num(&row, "debit_in_account_currency")).abs();
        }
    }
    Ok(out)
}

/// Total alokasi dan tanggal transaksi terakhir satu voucher pada satu akun GL.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Allocation {
    pub total: f64,
    pub latest_date: Option<NaiveDate>,
}

/// `get_total_allocated_amount` satu voucher, per akun GL bank.
pub(crate) fn total_allocated_amount(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
) -> Result<HashMap<String, Allocation>> {
    let rows = ctx.store.find(
        BankTransactionPayments::DOCTYPE,
        &[
            ("payment_document", Value::from(doctype)),
            ("payment_entry", Value::from(name)),
        ],
    )?;
    let mut out: HashMap<String, Allocation> = HashMap::new();
    for row in rows {
        let transaction = row_of(ctx, BankTransaction::DOCTYPE, text(&row, "parent"))?;
        if !submitted(&transaction) {
            continue;
        }
        let account = gl_account_of(ctx, text(&transaction, "bank_account"))?;
        let entry = out.entry(account).or_default();
        entry.total += num(&row, "allocated_amount");
        entry.latest_date = entry.latest_date.max(date_of(&transaction, "date"));
    }
    Ok(out)
}

impl BankTransaction {
    fn handle_excluded_fee(&mut self) -> Result<()> {
        let excluded = float(self.excluded_fee);
        if excluded <= 0.0 {
            return Ok(());
        }
        let (deposit, withdrawal) = (float(self.deposit), float(self.withdrawal));
        if deposit > 0.0 && deposit - excluded < 0.0 {
            return throw("The Excluded Fee is bigger than the Deposit it is deducted from.");
        }
        if deposit > 0.0 && withdrawal > 0.0 {
            return throw(
                "Only one of Deposit or Withdrawal should be non-zero when applying an Excluded Fee.",
            );
        }
        if deposit > 0.0 {
            self.deposit = decimal(deposit - excluded);
        } else if withdrawal >= 0.0 {
            self.withdrawal = decimal(withdrawal + excluded);
        }
        self.included_fee = decimal(float(self.included_fee) + excluded);
        self.excluded_fee = decimal(0.0);
        Ok(())
    }

    fn update_allocated_amount(&mut self, ctx: &Ctx<'_>) {
        let money = Money::of(ctx);
        let allocated: f64 = self
            .payment_entries
            .iter()
            .map(|p| float(p.allocated_amount))
            .sum();
        let unallocated = (float(self.withdrawal) - float(self.deposit)).abs() - allocated;
        self.allocated_amount = decimal(money.flt(allocated));
        self.unallocated_amount = decimal(money.flt(unallocated));
    }

    fn status_now(&self) -> &'static str {
        match self.base.docstatus {
            DocStatus::Draft => "Pending",
            DocStatus::Cancelled => "Cancelled",
            DocStatus::Submitted if float(self.unallocated_amount) > 0.0 => "Unreconciled",
            DocStatus::Submitted => "Reconciled",
        }
    }

    fn write_status(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        store::set_value(
            ctx.store,
            Self::DOCTYPE,
            &self.base.name,
            &[("status", Value::from(self.status_now()))],
        )
    }

    fn validate_duplicate_references(&self) -> Result<()> {
        let mut seen = HashSet::new();
        for row in &self.payment_entries {
            let reference = (s(&row.payment_document), s(&row.payment_entry));
            if !seen.insert(reference) {
                return throw(format!(
                    "{} {} is allocated twice in this Bank Transaction",
                    reference.0, reference.1
                ));
            }
        }
        Ok(())
    }

    fn validate_currency(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let (Some(currency), Some(bank_account)) = (set(&self.currency), set(&self.bank_account)) else {
            return Ok(());
        };
        let account = gl_account_of(ctx, bank_account)?;
        if account.is_empty() {
            return Ok(());
        }
        let account_currency = text(&row_of(ctx, "Account", &account)?, "account_currency").to_string();
        if currency != account_currency {
            return throw(format!(
                "Transaction currency: <strong>{currency}</strong> cannot be different from Bank Account(<strong>{bank_account}</strong>) currency: <strong>{account_currency}</strong>"
            ));
        }
        Ok(())
    }

    /// `get_clearance_details`: (jumlah yang bisa dialokasikan, perlu clearance, tanggal clearance).
    fn clearance_details(
        &self,
        ctx: &mut Ctx<'_>,
        entry: &BankTransactionPayments,
        gl_account: &str,
    ) -> Result<(f64, bool, Option<NaiveDate>)> {
        let (doctype, name) = (s(&entry.payment_document), s(&entry.payment_entry));
        if doctype == Self::DOCTYPE {
            let other = row_of(ctx, Self::DOCTYPE, name)?;
            let other_account = gl_account_of(ctx, text(&other, "bank_account"))?;
            if other_account != gl_account {
                return throw(format!(
                    "Bank Account {other_account} in Bank Transaction {name} is not matching with Bank Account {gl_account}"
                ));
            }
            return Ok((num(&other, "unallocated_amount").abs(), true, self.date));
        }
        let mut entries = related_bank_gl_entries(ctx, doctype, name)?;
        let Some(amount) = entries.remove(gl_account) else {
            return throw(format!(
                "{doctype} {name} is not affecting bank account {gl_account}"
            ));
        };
        if amount <= 0.0 {
            return throw(format!(
                "Invalid amount in accounting entries of {doctype} {name} for Account {gl_account}: {amount}"
            ));
        }
        let mut allocations = total_allocated_amount(ctx, doctype, name)?;
        let matching = allocations.remove(gl_account).unwrap_or_default();
        let money = Money::of(ctx);
        let allocable = money.flt(amount - matching.total);
        let should_clear = entries.iter().all(|(account, value)| {
            let allocated = allocations.get(account).map_or(0.0, |a| a.total);
            *value == allocated
        });
        let clearance = self.date.max(matching.latest_date);
        Ok((allocable, should_clear, clearance))
    }

    /// `allocate_payment_entries`: baris beralokasi 0 diisi sebesar sisa voucher, paling banyak sisa transaksi.
    pub(crate) fn allocate_payment_entries(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if is_linked_update(&self.base.name) || self.payment_entries.is_empty() {
            return Ok(());
        }
        let money = Money::of(ctx);
        let mut remaining = float(self.unallocated_amount);
        let gl_account = gl_account_of(ctx, s(&self.bank_account))?;
        let mut kept = Vec::new();
        for mut entry in std::mem::take(&mut self.payment_entries) {
            if !entry.allocated_amount.is_zero() {
                kept.push(entry);
                continue;
            }
            let (allocable, should_clear, clearance) = self.clearance_details(ctx, &entry, &gl_account)?;
            if allocable < 0.0 {
                let amount = fmt_money(ctx, decimal(-allocable), None, self.currency.as_deref())?;
                return throw(format!(
                    "Voucher <strong>{}</strong> is over-allocated by <strong>{amount}</strong>",
                    s(&entry.payment_entry)
                ));
            }
            if remaining <= 0.0 {
                continue;
            }
            if allocable == 0.0 {
                if should_clear {
                    self.clear_linked_payment_entry(ctx, &entry, clearance)?;
                }
                continue;
            }
            let should_clear = should_clear && allocable <= remaining;
            let allocated = allocable.min(remaining);
            entry.allocated_amount = decimal(allocated);
            remaining = money.flt(remaining - allocated);
            if s(&entry.payment_document) == Self::DOCTYPE {
                self.update_linked_bank_transaction(ctx, s(&entry.payment_entry), Some(allocated))?;
            } else if should_clear {
                self.clear_linked_payment_entry(ctx, &entry, clearance)?;
            }
            kept.push(entry);
        }
        self.payment_entries = kept;
        self.update_allocated_amount(ctx);
        Ok(())
    }

    fn clear_linked_payment_entry(
        &self,
        ctx: &mut Ctx<'_>,
        entry: &BankTransactionPayments,
        clearance: Option<NaiveDate>,
    ) -> Result<()> {
        let doctype = s(&entry.payment_document);
        if !RECONCILIATION_DOCTYPES.contains(&doctype) {
            return Ok(());
        }
        set_clearance_date(ctx, doctype, s(&entry.payment_entry), clearance, None)
    }

    fn delink_payment_entry(&self, ctx: &mut Ctx<'_>, entry: &BankTransactionPayments) -> Result<()> {
        if s(&entry.payment_document) == Self::DOCTYPE {
            self.update_linked_bank_transaction(ctx, s(&entry.payment_entry), None)
        } else {
            self.clear_linked_payment_entry(ctx, entry, None)
        }
    }

    /// `update_linked_bank_transaction`: transaksi bank kedua yang melunasi transaksi ini (mis. refund).
    fn update_linked_bank_transaction(
        &self,
        ctx: &mut Ctx<'_>,
        other: &str,
        allocated: Option<f64>,
    ) -> Result<()> {
        let mut doc: BankTransaction = document::get(ctx, other)?;
        match allocated {
            Some(amount) if amount != 0.0 => {
                doc.payment_entries.push(BankTransactionPayments {
                    payment_document: Some(Self::DOCTYPE.into()),
                    payment_entry: Some(self.base.name.clone()),
                    allocated_amount: decimal(amount),
                    ..BankTransactionPayments::default()
                });
                document::save(ctx, &mut doc)
            }
            _ => {
                let before = doc.payment_entries.len();
                doc.payment_entries.retain(|p| {
                    !(s(&p.payment_document) == Self::DOCTYPE && s(&p.payment_entry) == self.base.name)
                });
                if doc.payment_entries.len() == before {
                    return Ok(());
                }
                LINKED_UPDATES.with(|set| set.borrow_mut().insert(other.to_string()));
                let saved = document::save(ctx, &mut doc);
                LINKED_UPDATES.with(|set| set.borrow_mut().remove(other));
                saved
            }
        }
    }

    fn delink_old_payment_entries(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if is_linked_update(&self.base.name) {
            return Ok(());
        }
        let Some(old) = document::previous(ctx, self)? else {
            return Ok(());
        };
        let kept: HashSet<&str> = self
            .payment_entries
            .iter()
            .map(|p| p.base.name.as_str())
            .collect();
        for entry in old
            .payment_entries
            .iter()
            .filter(|p| !kept.contains(p.base.name.as_str()))
        {
            self.delink_payment_entry(ctx, entry)?;
        }
        Ok(())
    }

    /// `add_payment_entries`: voucher ditambahkan dengan alokasi 0; alokasi dilakukan saat save.
    pub(crate) fn add_payment_entries(
        &mut self,
        vouchers: &[(String, String)],
        is_new_voucher: bool,
    ) -> Result<()> {
        if float(self.unallocated_amount) <= 0.0 {
            return throw(format!(
                "Bank Transaction {} is already fully reconciled",
                self.base.name
            ));
        }
        for (doctype, name) in vouchers {
            self.payment_entries.push(BankTransactionPayments {
                payment_document: Some(doctype.clone()),
                payment_entry: Some(name.clone()),
                reconciliation_type: Some(
                    if is_new_voucher {
                        "Voucher Created"
                    } else {
                        "Matched"
                    }
                    .to_string(),
                ),
                ..BankTransactionPayments::default()
            });
        }
        Ok(())
    }

    /// `auto_set_party`: nomor rekening atau IBAN dulu, lalu nama dan deskripsi (bila fuzzy matching aktif).
    fn auto_set_party(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if set(&self.party_type).is_some() && set(&self.party).is_some() {
            return Ok(());
        }
        let number = set(&self.bank_party_account_number).map(str::to_string);
        let iban = set(&self.bank_party_iban).map(str::to_string);
        let matches = |row: &Row, number_field: &str| {
            number.as_deref().is_some_and(|n| text(row, number_field) == n)
                || iban.as_deref().is_some_and(|i| text(row, "iban") == i)
        };
        let account = ctx.store.find("Bank Account", &[])?.into_iter().find(|r| {
            !text(r, "party_type").is_empty() && !text(r, "party").is_empty() && matches(r, "bank_account_no")
        });
        let account = account.filter(|_| number.is_some() || iban.is_some());
        if let Some(row) = account {
            self.party_type = Some(text(&row, "party_type").to_string());
            self.party = Some(text(&row, "party").to_string());
        } else if ctx.registry.has("Employee") && (number.is_some() || iban.is_some()) {
            let employee = ctx
                .store
                .find("Employee", &[])?
                .into_iter()
                .find(|r| matches(r, "bank_ac_no"));
            if let Some(row) = employee {
                self.party_type = Some("Employee".into());
                self.party = Some(text(&row, "name").to_string());
            }
        }
        let fuzzy = single::get_value(ctx, "Accounts Settings", "enable_fuzzy_matching")?;
        if set(&self.party).is_none() && cint(&fuzzy, 0) != 0 {
            let found = crate::party_match::match_party(
                ctx,
                s(&self.bank_party_name),
                s(&self.description),
                !self.deposit.is_zero(),
            )?;
            if let Some((kind, party)) = found {
                self.party_type = Some(kind);
                self.party = Some(party);
            }
        }
        Ok(())
    }
}

impl Controller for BankTransaction {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &["GL Entry"]
    }

    fn before_validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.handle_excluded_fee()?;
        self.update_allocated_amount(ctx);
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.status = Some(self.status_now().to_string());
        if !self.included_fee.is_zero() && !self.withdrawal.is_zero() && self.included_fee > self.withdrawal {
            return throw("Included fee is bigger than the withdrawal itself.");
        }
        self.validate_duplicate_references()?;
        self.validate_currency(ctx)
    }

    fn before_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.allocate_payment_entries(ctx)?;
        self.status = Some(self.status_now().to_string());
        let matching = ctx.registry.has("Accounts Settings")
            && cint(
                &single::get_value(ctx, "Accounts Settings", "enable_party_matching")?,
                0,
            ) != 0;
        if matching {
            self.auto_set_party(ctx)?;
        }
        Ok(())
    }

    fn before_update_after_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.validate_duplicate_references()?;
        self.update_allocated_amount(ctx);
        self.delink_old_payment_entries(ctx)?;
        self.allocate_payment_entries(ctx)
    }

    fn on_update_after_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.write_status(ctx)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        for entry in &self.payment_entries {
            self.delink_payment_entry(ctx, entry)?;
        }
        self.write_status(ctx)
    }
}

/// `remove_from_bank_transaction`: voucher yang dibatalkan dilepas dari semua Bank Transaction.
pub fn remove_from_bank_transaction(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<()> {
    if !ctx.registry.has(BankTransaction::DOCTYPE) {
        return Ok(());
    }
    let rows = ctx.store.find(
        BankTransactionPayments::DOCTYPE,
        &[
            ("payment_document", Value::from(doctype)),
            ("payment_entry", Value::from(name)),
        ],
    )?;
    let mut parents: Vec<String> = rows.iter().map(|r| text(r, "parent").to_string()).collect();
    parents.sort();
    parents.dedup();
    for parent in parents {
        let mut doc: BankTransaction = document::get(ctx, &parent)?;
        if doc.base.docstatus == DocStatus::Cancelled {
            continue;
        }
        doc.payment_entries
            .retain(|p| !(s(&p.payment_document) == doctype && s(&p.payment_entry) == name));
        document::save(ctx, &mut doc)?;
    }
    Ok(())
}

/// `unreconcile_transaction`: lepas semua voucher; voucher yang dibuat dari rekonsiliasi dibatalkan.
pub fn unreconcile_transaction(ctx: &mut Ctx<'_>, transaction: &str) -> Result<()> {
    let mut doc: BankTransaction = document::get(ctx, transaction)?;
    let created: Vec<(String, String)> = doc
        .payment_entries
        .iter()
        .filter(|p| s(&p.reconciliation_type) == "Voucher Created")
        .map(|p| {
            (
                s(&p.payment_document).to_string(),
                s(&p.payment_entry).to_string(),
            )
        })
        .collect();
    doc.payment_entries.clear();
    document::save(ctx, &mut doc)?;
    for (doctype, name) in created {
        cancel_voucher(ctx, &doctype, &name)?;
    }
    Ok(())
}

/// `BankTransaction.remove_payment_entries`: lepas semua voucher tanpa membatalkannya.
pub fn remove_payment_entries(ctx: &mut Ctx<'_>, transaction: &str) -> Result<()> {
    let mut doc: BankTransaction = document::get(ctx, transaction)?;
    doc.payment_entries.clear();
    document::save(ctx, &mut doc)
}

/// `unreconcile_transaction_entry`: lepas satu voucher.
pub fn unreconcile_transaction_entry(
    ctx: &mut Ctx<'_>,
    transaction: &str,
    voucher_type: &str,
    voucher: &str,
) -> Result<()> {
    let mut doc: BankTransaction = document::get(ctx, transaction)?;
    let Some(entry) = doc
        .payment_entries
        .iter()
        .find(|p| s(&p.payment_document) == voucher_type && s(&p.payment_entry) == voucher)
    else {
        return Ok(());
    };
    if s(&entry.reconciliation_type) == "Voucher Created" {
        return cancel_voucher(ctx, voucher_type, voucher);
    }
    doc.payment_entries
        .retain(|p| !(s(&p.payment_document) == voucher_type && s(&p.payment_entry) == voucher));
    document::save(ctx, &mut doc)
}

fn cancel_voucher(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<()> {
    match doctype {
        "Journal Entry" => {
            let mut doc: crate::JournalEntry = document::get(ctx, name)?;
            document::cancel(ctx, &mut doc)
        }
        "Payment Entry" => {
            let mut doc: crate::PaymentEntry = document::get(ctx, name)?;
            document::cancel(ctx, &mut doc)
        }
        other => throw(format!("Cannot cancel {other} {name} from a Bank Transaction")),
    }
}

// ---------------------------------------------------------------------------------------------------------
// Clearance date

/// Baris pembayaran POS Sales Invoice pada akun `account` (semua bila `None`).
fn invoice_payments(ctx: &mut Ctx<'_>, invoice: &str, account: Option<&str>) -> Result<Vec<Row>> {
    if !ctx.registry.has("Sales Invoice Payment") {
        return Ok(Vec::new());
    }
    Ok(ctx
        .store
        .find("Sales Invoice Payment", &[("parent", Value::from(invoice))])?
        .into_iter()
        .filter(|r| account.is_none_or(|a| text(r, "account") == a))
        .collect())
}

/// `set_clearance_date`.
pub fn set_clearance_date(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
    clearance: Option<NaiveDate>,
    account: Option<&str>,
) -> Result<()> {
    let value = date_value(clearance);
    if doctype == "Sales Invoice" {
        for row in invoice_payments(ctx, name, account)? {
            if num(&row, "amount") != 0.0 {
                store::set_value(
                    ctx.store,
                    "Sales Invoice Payment",
                    text(&row, "name"),
                    &[("clearance_date", value.clone())],
                )?;
            }
        }
        return Ok(());
    }
    store::set_value(ctx.store, doctype, name, &[("clearance_date", value)])
}

fn clearance_changed(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    voucher: &Row,
    clearance: Option<NaiveDate>,
    account: Option<&str>,
) -> Result<bool> {
    if doctype == "Sales Invoice" {
        return Ok(invoice_payments(ctx, text(voucher, "name"), account)?
            .iter()
            .filter(|r| num(r, "amount") != 0.0)
            .any(|r| date_of(r, "clearance_date") != clearance));
    }
    Ok(date_of(voucher, "clearance_date") != clearance)
}

/// `validate_clearance_date`.
pub fn validate_clearance_date(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
    clearance: Option<NaiveDate>,
    account: Option<&str>,
    row_idx: Option<usize>,
    cheque_date: Option<NaiveDate>,
) -> Result<()> {
    let voucher = row_of(ctx, doctype, name)?;
    let label = match row_idx {
        Some(idx) => format!("Row {idx}"),
        None => format!("{doctype} {name}"),
    };
    if !submitted(&voucher) {
        return throw(format!("{label}: Only submitted vouchers can be cleared."));
    }
    if !clearance_changed(ctx, doctype, &voucher, clearance, account)? {
        return Ok(());
    }
    if let Some(clearance) = clearance {
        if date_of(&voucher, "posting_date").is_some_and(|d| clearance < d) {
            return throw(format!("{label}: Clearance date cannot be before posting date."));
        }
        let cheque = cheque_date
            .or_else(|| date_of(&voucher, "cheque_date"))
            .or_else(|| date_of(&voucher, "reference_date"));
        if cheque.is_some_and(|d| clearance < d) {
            return throw(format!("{label}: Clearance date cannot be before cheque date."));
        }
    }
    let rows = ctx.store.find(
        BankTransactionPayments::DOCTYPE,
        &[
            ("payment_document", Value::from(doctype)),
            ("payment_entry", Value::from(name)),
        ],
    )?;
    for row in rows {
        if num(&row, "allocated_amount") == 0.0 {
            continue;
        }
        let transaction = row_of(ctx, BankTransaction::DOCTYPE, text(&row, "parent"))?;
        if !submitted(&transaction) {
            continue;
        }
        if let Some(account) = account.filter(|_| doctype == "Sales Invoice") {
            if gl_account_of(ctx, text(&transaction, "bank_account"))? != account {
                continue;
            }
        }
        return throw(format!(
            "{label}: Unreconcile the voucher from its Bank Transaction before changing the clearance date."
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------
// Bank Clearance

/// Satu entri pembayaran yang menunggu clearance.
#[derive(Debug, Clone, Default)]
pub struct ClearanceEntry {
    /// DocType voucher.
    pub payment_document: String,
    /// Nama voucher.
    pub payment_entry: String,
    /// Nomor cek/referensi.
    pub cheque_number: String,
    /// Tanggal cek.
    pub cheque_date: Option<NaiveDate>,
    /// Tanggal posting.
    pub posting_date: Option<NaiveDate>,
    /// Clearance date saat ini.
    pub clearance_date: Option<NaiveDate>,
    /// Akun lawan.
    pub against_account: String,
    /// Mata uang akun.
    pub account_currency: String,
    /// Debit.
    pub debit: f64,
    /// Kredit.
    pub credit: f64,
}

/// Saringan `get_payment_entries_for_bank_clearance`.
struct ClearanceFilter<'a> {
    from: NaiveDate,
    to: NaiveDate,
    account: &'a str,
    include_reconciled: bool,
}

impl ClearanceFilter<'_> {
    fn accepts(&self, row: &Row, clearance_field: &Row) -> bool {
        date_of(row, "posting_date").is_some_and(|d| d >= self.from && d <= self.to)
            && (self.include_reconciled || date_of(clearance_field, "clearance_date").is_none())
    }
}

fn clearance_journals(ctx: &mut Ctx<'_>, filter: &ClearanceFilter<'_>) -> Result<Vec<ClearanceEntry>> {
    let lines = ctx.store.find(
        "Journal Entry Account",
        &[("account", Value::from(filter.account))],
    )?;
    let mut out: Vec<ClearanceEntry> = Vec::new();
    for line in lines {
        let parent = text(&line, "parent").to_string();
        let entry = row_of(ctx, "Journal Entry", &parent)?;
        if !submitted(&entry) || text(&entry, "is_opening") != "No" || !filter.accepts(&entry, &entry) {
            continue;
        }
        let debit = num(&line, "debit_in_account_currency");
        let credit = num(&line, "credit_in_account_currency");
        match out.iter_mut().find(|e| e.payment_entry == parent) {
            Some(existing) => {
                existing.debit += debit;
                existing.credit += credit;
            }
            None => out.push(ClearanceEntry {
                payment_document: "Journal Entry".into(),
                payment_entry: parent,
                cheque_number: text(&entry, "cheque_no").into(),
                cheque_date: date_of(&entry, "cheque_date"),
                posting_date: date_of(&entry, "posting_date"),
                clearance_date: date_of(&entry, "clearance_date"),
                against_account: text(&line, "against_account").into(),
                account_currency: text(&line, "account_currency").into(),
                debit,
                credit,
            }),
        }
    }
    out.sort_by(|a, b| (a.posting_date, &b.payment_entry).cmp(&(b.posting_date, &a.payment_entry)));
    Ok(out)
}

/// Voucher `doctype` tersubmit yang salah satu `fields`-nya sama dengan `account`, urut posting lalu nama turun.
pub(crate) fn submitted_with(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    fields: &[&str],
    account: &str,
) -> Result<Vec<Row>> {
    if !ctx.registry.has(doctype) {
        return Ok(Vec::new());
    }
    let mut out: Vec<Row> = Vec::new();
    for field in fields {
        for row in ctx.store.find(
            doctype,
            &[(*field, Value::from(account)), ("docstatus", Value::from(1))],
        )? {
            if !out.iter().any(|r| text(r, "name") == text(&row, "name")) {
                out.push(row);
            }
        }
    }
    out.sort_by(|a, b| {
        (date_of(a, "posting_date"), text(b, "name")).cmp(&(date_of(b, "posting_date"), text(a, "name")))
    });
    Ok(out)
}

/// Nilai Payment Entry sisi akun `account`: (debit, kredit).
fn payment_entry_amounts(ctx: &mut Ctx<'_>, entry: &Row, account: &str) -> Result<(f64, f64)> {
    let currency = text(
        &row_of(ctx, "Company", text(entry, "company"))?,
        "default_currency",
    )
    .to_string();
    let base_taxes = num(entry, "base_total_taxes_and_charges");
    let taxes = num(entry, "total_taxes_and_charges");
    if text(entry, "paid_from") == account {
        let own =
            text(entry, "payment_type") == "Pay" && currency == text(entry, "paid_from_account_currency");
        Ok((
            0.0,
            num(entry, "paid_amount") + if own { base_taxes } else { taxes },
        ))
    } else {
        let own = currency == text(entry, "paid_to_account_currency");
        Ok((
            num(entry, "received_amount") + if own { base_taxes } else { taxes },
            0.0,
        ))
    }
}

/// `get_payment_entries_for_bank_clearance`: Payment Entry, Journal Entry, pembayaran POS, lalu Purchase Invoice
/// lunas.
pub fn payment_entries_for_clearance(
    ctx: &mut Ctx<'_>,
    from: NaiveDate,
    to: NaiveDate,
    account: &str,
    include_reconciled: bool,
    include_pos: bool,
) -> Result<Vec<ClearanceEntry>> {
    let filter = ClearanceFilter {
        from,
        to,
        account,
        include_reconciled,
    };
    let mut out = Vec::new();
    for entry in submitted_with(ctx, "Payment Entry", &["paid_from", "paid_to"], account)? {
        if !filter.accepts(&entry, &entry) {
            continue;
        }
        let (debit, credit) = payment_entry_amounts(ctx, &entry, account)?;
        let from_side = text(&entry, "paid_from") == account;
        let party = text(&entry, "party");
        out.push(ClearanceEntry {
            payment_document: "Payment Entry".into(),
            payment_entry: text(&entry, "name").into(),
            cheque_number: text(&entry, "reference_no").into(),
            cheque_date: date_of(&entry, "reference_date"),
            posting_date: date_of(&entry, "posting_date"),
            clearance_date: date_of(&entry, "clearance_date"),
            against_account: if party.is_empty() {
                text(&entry, if from_side { "paid_to" } else { "paid_from" }).into()
            } else {
                party.into()
            },
            account_currency: text(
                &entry,
                if from_side {
                    "paid_from_account_currency"
                } else {
                    "paid_to_account_currency"
                },
            )
            .into(),
            debit,
            credit,
        });
    }
    out.extend(clearance_journals(ctx, &filter)?);
    let account_currency = text(&row_of(ctx, "Account", account)?, "account_currency").to_string();
    if include_pos && ctx.registry.has("Sales Invoice Payment") {
        let mut entries = Vec::new();
        for row in ctx
            .store
            .find("Sales Invoice Payment", &[("account", Value::from(account))])?
        {
            let invoice = row_of(ctx, "Sales Invoice", text(&row, "parent"))?;
            if !submitted(&invoice) || !filter.accepts(&invoice, &row) {
                continue;
            }
            let company = row_of(ctx, "Company", text(&invoice, "company"))?;
            let field = if text(&company, "default_currency") == account_currency {
                "base_amount"
            } else {
                "amount"
            };
            entries.push(ClearanceEntry {
                payment_document: "Sales Invoice".into(),
                payment_entry: text(&invoice, "name").into(),
                cheque_number: text(&row, "reference_no").into(),
                posting_date: date_of(&invoice, "posting_date"),
                clearance_date: date_of(&row, "clearance_date"),
                against_account: text(&invoice, "customer").into(),
                account_currency: account_currency.clone(),
                debit: num(&row, field),
                ..ClearanceEntry::default()
            });
        }
        entries.sort_by(|a, b| (a.posting_date, &b.payment_entry).cmp(&(b.posting_date, &a.payment_entry)));
        out.extend(entries);
    }
    for invoice in submitted_with(ctx, "Purchase Invoice", &["cash_bank_account"], account)? {
        if !flag(&invoice, "is_paid") || !filter.accepts(&invoice, &invoice) {
            continue;
        }
        let company = row_of(ctx, "Company", text(&invoice, "company"))?;
        let field = if text(&company, "default_currency") == account_currency {
            "base_paid_amount"
        } else {
            "paid_amount"
        };
        out.push(ClearanceEntry {
            payment_document: "Purchase Invoice".into(),
            payment_entry: text(&invoice, "name").into(),
            cheque_number: text(&invoice, "bill_no").into(),
            posting_date: date_of(&invoice, "posting_date"),
            clearance_date: date_of(&invoice, "clearance_date"),
            against_account: text(&invoice, "supplier").into(),
            account_currency: account_currency.clone(),
            credit: num(&invoice, field),
            ..ClearanceEntry::default()
        });
    }
    Ok(out)
}

fn entries_for(ctx: &mut Ctx<'_>, doc: &BankClearance) -> Result<Vec<ClearanceEntry>> {
    let (Some(from), Some(to)) = (doc.from_date, doc.to_date) else {
        return throw("From Date and To Date are Mandatory");
    };
    if set(&doc.account).is_none() {
        return throw("Account is mandatory to get payment entries");
    }
    payment_entries_for_clearance(
        ctx,
        from,
        to,
        s(&doc.account),
        doc.include_reconciled_entries,
        doc.include_pos_transactions,
    )
}

/// `BankClearance.get_payment_entries`: isi tabel `payment_entries`.
pub fn get_payment_entries(ctx: &mut Ctx<'_>, doc: &mut BankClearance) -> Result<()> {
    let mut entries = entries_for(ctx, doc)?;
    entries.sort_by_key(|e| e.posting_date);
    doc.payment_entries.clear();
    for entry in entries {
        let amount = entry.debit - entry.credit;
        let currency = if entry.account_currency.is_empty() {
            None
        } else {
            Some(entry.account_currency.as_str())
        };
        let formatted = fmt_money(ctx, decimal(amount.abs()), Some(2), currency)?;
        let side = if amount > 0.0 { "Dr" } else { "Cr" };
        let value = |v: &str| Some(v.to_string()).filter(|v| !v.is_empty());
        doc.payment_entries.push(BankClearanceDetail {
            payment_document: value(&entry.payment_document),
            payment_entry: value(&entry.payment_entry),
            against_account: value(&entry.against_account),
            amount: Some(format!("{formatted} {side}")),
            posting_date: entry.posting_date,
            cheque_number: value(&entry.cheque_number),
            cheque_date: entry.cheque_date,
            clearance_date: entry.clearance_date,
            ..BankClearanceDetail::default()
        });
    }
    Ok(())
}

/// `BankClearance.update_clearance_date`: kembalikan jumlah voucher yang diubah.
pub fn update_clearance_date(ctx: &mut Ctx<'_>, doc: &mut BankClearance) -> Result<usize> {
    let available = entries_for(ctx, doc)?;
    let account = s(&doc.account).to_string();
    let mut updates = Vec::new();
    for (i, row) in doc.payment_entries.iter().enumerate() {
        let idx = i + 1;
        if row.clearance_date.is_none() && !doc.include_reconciled_entries {
            continue;
        }
        let (doctype, name) = (s(&row.payment_document), s(&row.payment_entry));
        let Some(entry) = available
            .iter()
            .find(|e| e.payment_document == doctype && e.payment_entry == name)
        else {
            return throw(format!(
                "Row {idx}: Voucher is not eligible for clearance with the selected filters."
            ));
        };
        let voucher = row_of(ctx, doctype, name)?;
        if !clearance_changed(ctx, doctype, &voucher, row.clearance_date, Some(&account))? {
            continue;
        }
        validate_clearance_date(
            ctx,
            doctype,
            name,
            row.clearance_date,
            Some(&account),
            Some(idx),
            entry.cheque_date,
        )?;
        updates.push((doctype.to_string(), name.to_string(), row.clearance_date));
    }
    if updates.is_empty() {
        return Ok(0);
    }
    for (doctype, name, clearance) in &updates {
        set_clearance_date(ctx, doctype, name, *clearance, Some(&account))?;
    }
    get_payment_entries(ctx, doc)?;
    Ok(updates.len())
}

// ---------------------------------------------------------------------------------------------------------
// Metode dokumen

const CLEARANCE: &str = "erpnext.accounts.doctype.bank_clearance.bank_clearance";

fn clearance_doc(args: &Row) -> Result<BankClearance> {
    let doc = doc_arg(args)?;
    Ok(frappe_core::meta::serde_json::from_value(Value::Object(
        doc.into_iter().collect(),
    ))?)
}

/// Metode dokumen Bank Clearance dan Bank Transaction. `frappe_core` belum punya `run_doc_method`, sehingga
/// tiap metode didaftarkan sebagai method biasa yang menerima dokumennya.
pub fn register(reg: &mut Registry) {
    reg.whitelist(
        &format!("{CLEARANCE}.get_payment_entries"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, BankClearance::DOCTYPE, Perm::Read, "")?;
            let mut doc = clearance_doc(&args)?;
            require(ctx, "Account", Perm::Read, s(&doc.account))?;
            get_payment_entries(ctx, &mut doc)?;
            Ok(frappe_core::meta::serde_json::to_value(&doc)?)
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{CLEARANCE}.update_clearance_date"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, BankClearance::DOCTYPE, Perm::Write, "")?;
            let mut doc = clearance_doc(&args)?;
            require(ctx, "Account", Perm::Read, s(&doc.account))?;
            let updated = update_clearance_date(ctx, &mut doc)?;
            Ok(json!({"updated": updated, "doc": frappe_core::meta::serde_json::to_value(&doc)?}))
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        "erpnext.accounts.doctype.bank_transaction.bank_transaction.remove_payment_entries",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let doc = doc_arg(&args)?;
            let name = text(&doc, "name");
            require(ctx, BankTransaction::DOCTYPE, Perm::Write, name)?;
            remove_payment_entries(ctx, name)?;
            let doc: BankTransaction = document::get(ctx, name)?;
            Ok(frappe_core::meta::serde_json::to_value(&doc)?)
        })
        .methods(&["POST"]),
    );
}
