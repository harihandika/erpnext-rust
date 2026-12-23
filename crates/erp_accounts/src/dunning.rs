//! Dunning (ACC-05-008). Port `accounts/doctype/dunning/dunning.py`, `create_dunning`
//! (`sales_invoice/mapper.py`), dan `get_dunning_letter_text`.
//!
//! Belum: `set_party_details` (alamat dan kontak customer/company), render Jinja teks surat (teks berisi template
//! dibiarkan kosong), pembaruan `superseded` terjadwal (hanya fungsi [`update_superseded_dunnings`]), dan
//! perubahan outstanding Sales Invoice di luar Payment Entry/Journal Entry.

use erp_accounts_core::general_ledger::validate_accounting_period_on_doc_save;
use std::collections::{HashMap, HashSet};

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::method::Method;
use frappe_core::num::flt;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Perm, Registry, Result};

use crate::common::{Money, decimal, doc_arg, exchange_rate, float, require, row_of, s, set, text, throw};
use crate::{Dunning, OverduePayment};

/// `flt` nilai baris.
fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(flt(v)))
}

fn date_of(row: &Row, key: &str) -> Option<NaiveDate> {
    let value = text(row, key);
    NaiveDate::parse_from_str(value.get(..10).unwrap_or(value), "%Y-%m-%d").ok()
}

fn submitted(row: &Row) -> bool {
    row.get("docstatus")
        .is_some_and(|v| frappe_core::num::cint(v, 0) == 1)
}

/// `get_invoice_outstanding`: saldo faktur dalam mata uang transaksinya.
pub fn invoice_outstanding(invoice: &Row) -> f64 {
    let outstanding = num(invoice, "outstanding_amount");
    let rate = num(invoice, "conversion_rate");
    if text(invoice, "party_account_currency") != text(invoice, "currency") && rate != 0.0 {
        outstanding / rate
    } else {
        outstanding
    }
}

/// `get_payment_schedule_outstanding`: pembayaran tanpa alokasi termin mengurangi termin tertua lebih dulu.
pub fn payment_schedule_outstanding(
    invoice: &Row,
    schedule: &[Row],
    in_account_currency: bool,
) -> HashMap<String, f64> {
    let mut outstanding: HashMap<String, f64> = schedule
        .iter()
        .map(|r| (text(r, "name").to_string(), num(r, "outstanding")))
        .collect();
    let mut invoice_total = num(invoice, "outstanding_amount");
    if text(invoice, "party_account_currency") != text(invoice, "currency") {
        if in_account_currency {
            let rate = num(invoice, "conversion_rate");
            for amount in outstanding.values_mut() {
                *amount *= rate;
            }
        } else {
            invoice_total = invoice_outstanding(invoice);
        }
    }
    let mut unallocated = (outstanding.values().sum::<f64>() - invoice_total).max(0.0);
    let mut ordered: Vec<&Row> = schedule.iter().collect();
    ordered.sort_by_key(|r| {
        (
            date_of(r, "due_date"),
            r.get("idx").map_or(0, |v| frappe_core::num::cint(v, 0)),
        )
    });
    for row in ordered {
        if let Some(amount) = outstanding.get_mut(text(row, "name")) {
            let paid = amount.min(unallocated);
            unallocated -= paid;
            *amount -= paid;
        }
    }
    outstanding
}

/// Termin pembayaran satu Sales Invoice.
fn schedules_of(ctx: &mut Ctx<'_>, invoice: &str) -> Result<Vec<Row>> {
    if !ctx.registry.has("Payment Schedule") {
        return Ok(Vec::new());
    }
    ctx.store.find(
        "Payment Schedule",
        &[
            ("parent", Value::from(invoice)),
            ("parenttype", Value::from("Sales Invoice")),
        ],
    )
}

/// `get_current_outstanding`: saldo berjalan satu baris tunggakan.
fn current_outstanding(ctx: &mut Ctx<'_>, row: &OverduePayment, in_account_currency: bool) -> Result<f64> {
    let money = Money::of(ctx);
    let name = s(&row.sales_invoice);
    let invoice = row_of(ctx, "Sales Invoice", name)?;
    let other_currency = text(&invoice, "currency") != text(&invoice, "party_account_currency");
    let mut outstanding = float(row.outstanding);
    if in_account_currency && other_currency {
        outstanding = money.flt(outstanding * num(&invoice, "conversion_rate"));
    }
    if let Some(schedule) = set(&row.payment_schedule) {
        let rows = schedules_of(ctx, name)?;
        let live = payment_schedule_outstanding(&invoice, &rows, in_account_currency);
        outstanding = outstanding.min(live.get(schedule).copied().unwrap_or(0.0));
    } else if !in_account_currency {
        outstanding = outstanding.min(invoice_outstanding(&invoice));
    }
    if num(&invoice, "outstanding_amount") <= 0.0 || outstanding <= 0.0 {
        return Ok(0.0);
    }
    if in_account_currency || !other_currency {
        outstanding = outstanding.min(num(&invoice, "outstanding_amount"));
    }
    Ok(outstanding)
}

/// `get_paid_dunning_amount`: bunga dan biaya yang sudah ditagih (mata uang company).
pub fn paid_dunning_amount(ctx: &mut Ctx<'_>, dunning: &str) -> Result<f64> {
    if !ctx.registry.has("Payment Entry Deduction") {
        return Ok(0.0);
    }
    let doc = row_of(ctx, Dunning::DOCTYPE, dunning)?;
    let deductions = ctx
        .store
        .find("Payment Entry Deduction", &[("dunning", Value::from(dunning))])?;
    let mut total = 0.0;
    for row in deductions {
        let entry = row_of(ctx, "Payment Entry", text(&row, "parent"))?;
        if submitted(&entry)
            && text(&entry, "payment_type") == "Receive"
            && text(&entry, "party_type") == "Customer"
            && text(&entry, "party") == text(&doc, "customer")
            && text(&entry, "company") == text(&doc, "company")
            && text(&row, "account") == text(&doc, "income_account")
            && num(&row, "amount") < 0.0
        {
            total -= num(&row, "amount");
        }
    }
    Ok(total)
}

/// Baris tunggakan milik Dunning tersubmit, per faktur.
fn submitted_rows(ctx: &mut Ctx<'_>, invoice: &str, exclude: &str) -> Result<Vec<(Row, Row)>> {
    let rows = ctx.store.find(
        OverduePayment::DOCTYPE,
        &[("sales_invoice", Value::from(invoice))],
    )?;
    let mut out = Vec::new();
    for row in rows {
        let parent = text(&row, "parent").to_string();
        if parent == exclude {
            continue;
        }
        let dunning = row_of(ctx, Dunning::DOCTYPE, &parent)?;
        if submitted(&dunning) {
            out.push((row, dunning));
        }
    }
    Ok(out)
}

fn key_of(invoice: &str, schedule: &str) -> (String, String) {
    (invoice.to_string(), schedule.to_string())
}

impl Dunning {
    fn validate_currency(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company_currency =
            text(&row_of(ctx, "Company", s(&self.company))?, "default_currency").to_string();
        if set(&self.currency).is_none() {
            self.currency = Some(company_currency.clone());
        }
        let currency = s(&self.currency).to_string();
        let previous = document::previous(ctx, self)?;
        if currency == company_currency {
            self.conversion_rate = Decimal::ONE;
        } else if self.conversion_rate.is_zero()
            || previous.is_some_and(|p| {
                p.conversion_rate == self.conversion_rate
                    && (p.currency != self.currency
                        || p.company != self.company
                        || p.posting_date != self.posting_date)
            })
        {
            self.conversion_rate =
                exchange_rate(ctx, &currency, &company_currency, self.posting_date)?.unwrap_or(Decimal::ZERO);
        }
        if self.conversion_rate <= Decimal::ZERO {
            return throw(format!(
                "Conversion Rate from {currency} to {company_currency} must be greater than zero."
            ));
        }
        Ok(())
    }

    fn set_dunning_fee(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(kind) = set(&self.dunning_type).map(str::to_string) else {
            return Ok(());
        };
        let money = Money::of(ctx);
        let default_fee = num(&row_of(ctx, "Dunning Type", &kind)?, "dunning_fee");
        let recalculate = match document::previous(ctx, self)? {
            // Dokumen baru tanpa biaya: ambil dari Dunning Type (`dunning_fee is None` di Python).
            None => self.dunning_fee.is_zero(),
            Some(p) => {
                p.dunning_type == self.dunning_type
                    && p.dunning_fee == self.dunning_fee
                    && p.conversion_rate > Decimal::ZERO
                    && p.conversion_rate != self.conversion_rate
                    && float(p.dunning_fee) == money.flt(default_fee / float(p.conversion_rate))
            }
        };
        if recalculate {
            self.dunning_fee = decimal(money.flt(default_fee / float(self.conversion_rate)));
        }
        Ok(())
    }

    fn validate_overdue_payment_references(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let money = Money::of(ctx);
        let (customer, company, currency) = (
            s(&self.customer).to_string(),
            s(&self.company).to_string(),
            s(&self.currency).to_string(),
        );
        let posting_date = self.posting_date;
        let mut seen: HashSet<(String, String)> = HashSet::new();
        let mut per_invoice: HashMap<String, f64> = HashMap::new();
        for (i, row) in self.overdue_payments.iter_mut().enumerate() {
            let idx = i + 1;
            let name = s(&row.sales_invoice).to_string();
            let invoice = row_of(ctx, "Sales Invoice", &name)?;
            if !submitted(&invoice) || crate::common::flag(&invoice, "is_return") {
                return throw(format!(
                    "Row #{idx}: Select an accessible, submitted Sales Invoice."
                ));
            }
            for (field, label, expected) in [
                ("customer", "Customer", &customer),
                ("company", "Company", &company),
                ("currency", "Currency", &currency),
            ] {
                if text(&invoice, field) != expected {
                    return throw(format!(
                        "Row #{idx}: Sales Invoice {name} must have the same {label} as this Dunning."
                    ));
                }
            }
            let schedules = schedules_of(ctx, &name)?;
            let reference = s(&row.payment_schedule).to_string();
            let schedule = schedules.iter().find(|r| text(r, "name") == reference);
            if (!reference.is_empty() || text(&invoice, "is_opening") != "Yes" || !schedules.is_empty())
                && schedule.is_none()
            {
                return throw(format!(
                    "Row #{idx}: Payment Schedule must belong to the selected Sales Invoice."
                ));
            }
            let kind = if schedule.is_some() {
                "Payment Schedule"
            } else {
                "Sales Invoice"
            };
            if !seen.insert(key_of(&name, &reference)) {
                return throw(format!("Row #{idx}: {kind} is already included in this Dunning."));
            }
            if let Some(schedule) = schedule {
                for (field, label, value) in [
                    ("payment_term", "Payment Term", s(&row.payment_term)),
                    ("mode_of_payment", "Mode of Payment", s(&row.mode_of_payment)),
                ] {
                    if value != text(schedule, field) {
                        return throw(format!("Row #{idx}: {label} must match the Payment Schedule."));
                    }
                }
                for (field, label, value) in [
                    ("payment_amount", "Payment Amount", row.payment_amount),
                    ("invoice_portion", "Invoice Portion", row.invoice_portion),
                ] {
                    if money.flt(float(value)) != money.flt(num(schedule, field)) {
                        return throw(format!("Row #{idx}: {label} must match the Payment Schedule."));
                    }
                }
            } else {
                row.payment_term = None;
                row.mode_of_payment = None;
                let rounded = num(&invoice, "rounded_total");
                row.payment_amount = decimal(if rounded != 0.0 {
                    rounded
                } else {
                    num(&invoice, "grand_total")
                });
                row.invoice_portion = Decimal::from(100);
            }
            let due = date_of(schedule.unwrap_or(&invoice), "due_date");
            if row.due_date.is_none() || due.is_none() || row.due_date != due {
                return throw(format!("Row #{idx}: Due Date must match the {kind}."));
            }
            if due >= posting_date {
                return throw(format!(
                    "Row #{idx}: Payment must be overdue on the Dunning Posting Date."
                ));
            }
            let limit = match schedule {
                Some(schedule) => payment_schedule_outstanding(&invoice, &schedules, false)
                    .get(text(schedule, "name"))
                    .copied()
                    .unwrap_or(0.0),
                None => invoice_outstanding(&invoice),
            };
            let total = per_invoice.entry(name).or_insert(0.0);
            *total += float(row.outstanding);
            let outstanding = money.flt(float(row.outstanding));
            let same_currency = text(&invoice, "party_account_currency") == text(&invoice, "currency");
            if outstanding <= 0.0
                || num(&invoice, "outstanding_amount") <= 0.0
                || outstanding > money.flt(limit)
                || (same_currency && money.flt(*total) > money.flt(num(&invoice, "outstanding_amount")))
            {
                return throw(format!(
                    "Row #{idx}: Outstanding must be positive and cannot exceed the unpaid invoice or installment amount."
                ));
            }
        }
        Ok(())
    }

    /// `get_paid_dunning_dates`: bunga sampai tanggal dunning yang sudah dibayar telah ditagih.
    fn paid_dunning_dates(&self, ctx: &mut Ctx<'_>) -> Result<HashMap<(String, String), NaiveDate>> {
        let money = Money::of(ctx);
        let invoices: HashSet<String> = self
            .overdue_payments
            .iter()
            .filter_map(|r| set(&r.sales_invoice).map(str::to_string))
            .collect();
        let mut earlier = Vec::new();
        for invoice in &invoices {
            for (row, dunning) in submitted_rows(ctx, invoice, &self.base.name)? {
                if num(&row, "interest") > 0.0 {
                    earlier.push((row, dunning));
                }
            }
        }
        // Dunning terbaru lebih dulu: yang pertama terbayar per termin menang.
        earlier.sort_by(|a, b| {
            (date_of(&b.1, "posting_date"), text(&b.1, "creation"))
                .cmp(&(date_of(&a.1, "posting_date"), text(&a.1, "creation")))
        });
        let mut out = HashMap::new();
        for (row, dunning) in earlier {
            let key = key_of(text(&row, "sales_invoice"), text(&row, "payment_schedule"));
            if out.contains_key(&key) {
                continue;
            }
            let paid = paid_dunning_amount(ctx, text(&dunning, "name"))?;
            if money.flt(paid) >= money.flt(num(&dunning, "base_dunning_amount")) {
                if let Some(date) = date_of(&dunning, "posting_date") {
                    out.insert(key, date);
                }
            }
        }
        Ok(out)
    }

    fn validate_overdue_payments(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let money = Money::of(ctx);
        let daily_interest = float(self.rate_of_interest) / 100.0 / 365.0;
        let paid = self.paid_dunning_dates(ctx)?;
        let posting_date = self.posting_date.unwrap_or_else(|| ctx.now().date());
        for row in &mut self.overdue_payments {
            let due = row.due_date.unwrap_or(posting_date);
            row.overdue_days = Some((posting_date - due).num_days().to_string());
            let from = paid
                .get(&key_of(s(&row.sales_invoice), s(&row.payment_schedule)))
                .copied()
                .unwrap_or(due);
            row.interest_from = Some(from);
            let days = (posting_date - from).num_days().max(0);
            row.interest = decimal(money.flt(float(row.outstanding) * daily_interest * days as f64));
        }
        Ok(())
    }

    fn validate_totals(&mut self, ctx: &Ctx<'_>) {
        let money = Money::of(ctx);
        let outstanding: f64 = self.overdue_payments.iter().map(|r| float(r.outstanding)).sum();
        let interest: f64 = self.overdue_payments.iter().map(|r| float(r.interest)).sum();
        let amount = interest + float(self.dunning_fee);
        self.total_outstanding = decimal(money.flt(outstanding));
        self.total_interest = decimal(money.flt(interest));
        self.dunning_amount = decimal(money.flt(amount));
        self.base_dunning_amount =
            decimal(money.flt(float(self.dunning_amount) * float(self.conversion_rate)));
        self.grand_total = decimal(money.flt(outstanding + amount));
    }

    fn set_dunning_level(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let invoices: HashSet<String> = self
            .overdue_payments
            .iter()
            .filter_map(|r| set(&r.sales_invoice).map(str::to_string))
            .collect();
        let mut past: HashMap<(String, String), i64> = HashMap::new();
        for invoice in &invoices {
            for (row, _) in submitted_rows(ctx, invoice, &self.base.name)? {
                *past
                    .entry(key_of(invoice, text(&row, "payment_schedule")))
                    .or_insert(0) += 1;
            }
        }
        for row in &mut self.overdue_payments {
            let key = key_of(s(&row.sales_invoice), s(&row.payment_schedule));
            row.dunning_level = past.get(&key).copied().unwrap_or(0) + 1;
        }
        Ok(())
    }

    /// `get_unpaid_overdue_payments`: ada baris yang masih tertunggak saat ini.
    pub fn has_unpaid_overdue_payments(&self, ctx: &mut Ctx<'_>) -> Result<bool> {
        for row in &self.overdue_payments {
            if current_outstanding(ctx, row, false)? > 0.0 {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `get_unpaid_base_dunning_amount`: bunga dan biaya yang belum tertagih (mata uang company).
    pub fn unpaid_base_dunning_amount(&self, ctx: &mut Ctx<'_>, ignore_successors: bool) -> Result<f64> {
        if self.base_dunning_amount.is_zero() {
            return Ok(0.0);
        }
        let money = Money::of(ctx);
        let paid = paid_dunning_amount(ctx, &self.base.name)?;
        let unpaid = money.flt(float(self.base_dunning_amount) - paid);
        if unpaid > 0.0 && !ignore_successors && self.settled_successor(ctx)?.is_some() {
            return Ok(0.0);
        }
        Ok(unpaid)
    }

    /// `get_settled_successor`: surat berikutnya yang lunas dan mencakup semua termin serta tagihan sebelumnya.
    fn settled_successor(&self, ctx: &mut Ctx<'_>) -> Result<Option<String>> {
        let schedules: HashSet<String> = self
            .overdue_payments
            .iter()
            .map(|r| s(&r.payment_schedule).to_string())
            .collect();
        if self.base.docstatus != frappe_core::meta::DocStatus::Submitted
            || schedules.is_empty()
            || schedules.contains("")
        {
            return Ok(None);
        }
        let money = Money::of(ctx);
        let creation = row_of(ctx, Dunning::DOCTYPE, &self.base.name)?;
        let creation = text(&creation, "creation").to_string();
        let mut candidates: Vec<Row> = ctx
            .store
            .find(
                Dunning::DOCTYPE,
                &[
                    ("docstatus", Value::from(1)),
                    ("customer", Value::from(s(&self.customer))),
                    ("company", Value::from(s(&self.company))),
                    ("currency", Value::from(s(&self.currency))),
                ],
            )?
            .into_iter()
            .filter(|r| {
                let date = date_of(r, "posting_date");
                text(r, "name") != self.base.name
                    && date >= self.posting_date
                    && (date > self.posting_date || text(r, "creation") > creation.as_str())
            })
            .collect();
        candidates.sort_by(|a, b| text(a, "creation").cmp(text(b, "creation")));
        for row in candidates {
            let successor: Dunning = document::get(ctx, text(&row, "name"))?;
            if money.flt(float(successor.dunning_amount)) < money.flt(float(self.dunning_amount)) {
                continue;
            }
            let covered: HashSet<&str> = successor
                .overdue_payments
                .iter()
                .map(|r| s(&r.payment_schedule))
                .collect();
            if !schedules.iter().all(|p| covered.contains(p.as_str())) {
                continue;
            }
            if successor.has_unpaid_overdue_payments(ctx)? {
                continue;
            }
            if successor.unpaid_base_dunning_amount(ctx, true)? <= 0.0 {
                return Ok(Some(successor.base.name.clone()));
            }
        }
        Ok(None)
    }
}

/// `set_dunning_status`: baru `Resolved` bila tagihan dan bunga/biayanya lunas.
fn set_dunning_status(
    ctx: &mut Ctx<'_>,
    dunning: &Dunning,
    has_outstanding: bool,
    respect_manual_resolution: bool,
) -> Result<()> {
    // Diselesaikan manual berarti bunga dihapuskan; hanya tagihan yang terutang lagi yang membukanya.
    if respect_manual_resolution
        && s(&dunning.status) == "Resolved"
        && set(&dunning.superseded_by).is_none()
        && !has_outstanding
    {
        return Ok(());
    }
    let unpaid = dunning.unpaid_base_dunning_amount(ctx, true)? > 0.0;
    let superseded_by = if unpaid && !has_outstanding {
        dunning.settled_successor(ctx)?
    } else {
        None
    };
    let status = if has_outstanding || (unpaid && superseded_by.is_none()) {
        "Unresolved"
    } else {
        "Resolved"
    };
    if s(&dunning.status) != status || dunning.superseded_by != superseded_by {
        store::set_value(
            ctx.store,
            Dunning::DOCTYPE,
            &dunning.base.name,
            &[
                ("status", Value::from(status)),
                ("superseded_by", superseded_by.map_or(Value::Null, Value::from)),
            ],
        )?;
    }
    Ok(())
}

/// `get_related_dunnings`: dunning yang berbagi termin pembayaran.
fn related_dunnings(ctx: &mut Ctx<'_>, names: &[String]) -> Result<Vec<String>> {
    let mut schedules: HashSet<String> = HashSet::new();
    for name in names {
        for row in ctx
            .store
            .find(OverduePayment::DOCTYPE, &[("parent", Value::from(name.as_str()))])?
        {
            schedules.insert(text(&row, "payment_schedule").to_string());
        }
    }
    schedules.remove("");
    let mut out: Vec<String> = names.to_vec();
    for schedule in schedules {
        for row in ctx.store.find(
            OverduePayment::DOCTYPE,
            &[("payment_schedule", Value::from(schedule.as_str()))],
        )? {
            out.push(text(&row, "parent").to_string());
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// Perbarui status Dunning tersubmit di `names`; `manual` = nama yang penyelesaian manualnya tidak dihormati.
fn refresh_dunnings(ctx: &mut Ctx<'_>, names: &[String], referenced: &[String]) -> Result<()> {
    for name in names {
        let row = row_of(ctx, Dunning::DOCTYPE, name)?;
        if !submitted(&row) {
            continue;
        }
        let dunning: Dunning = document::get(ctx, name)?;
        let outstanding = dunning.has_unpaid_overdue_payments(ctx)?;
        set_dunning_status(ctx, &dunning, outstanding, !referenced.contains(name))?;
    }
    Ok(())
}

/// `update_dunnings_linked_to_payment`: bunga dan biaya yang dilunasi Payment Entry.
pub fn update_dunnings_linked_to_payment(ctx: &mut Ctx<'_>, referenced: &[String]) -> Result<()> {
    if referenced.is_empty() || !ctx.registry.has(Dunning::DOCTYPE) {
        return Ok(());
    }
    let names = related_dunnings(ctx, referenced)?;
    refresh_dunnings(ctx, &names, referenced)
}

/// `update_linked_dunnings`: outstanding Sales Invoice berubah.
pub fn update_linked_dunnings(ctx: &mut Ctx<'_>, invoice: &str, previous_outstanding: f64) -> Result<()> {
    if !ctx.registry.has(Dunning::DOCTYPE) {
        return Ok(());
    }
    let row = row_of(ctx, "Sales Invoice", invoice)?;
    let outstanding = num(&row, "outstanding_amount");
    if crate::common::flag(&row, "is_return") || outstanding == previous_outstanding {
        return Ok(());
    }
    let dunnings: Vec<String> = submitted_rows(ctx, invoice, "")?
        .iter()
        .map(|(_, d)| text(d, "name").to_string())
        .collect();
    if dunnings.is_empty() {
        return Ok(());
    }
    let wanted = if outstanding < previous_outstanding {
        "Unresolved"
    } else {
        "Resolved"
    };
    let mut names = Vec::new();
    for name in related_dunnings(ctx, &dunnings)? {
        if text(&row_of(ctx, Dunning::DOCTYPE, &name)?, "status") == wanted {
            names.push(name);
        }
    }
    refresh_dunnings(ctx, &names, &[])
}

/// `update_superseded_dunnings`.
pub fn update_superseded_dunnings(ctx: &mut Ctx<'_>) -> Result<()> {
    let names: Vec<String> = ctx
        .store
        .find(
            Dunning::DOCTYPE,
            &[
                ("docstatus", Value::from(1)),
                ("status", Value::from("Unresolved")),
            ],
        )?
        .iter()
        .map(|r| text(r, "name").to_string())
        .collect();
    for name in names {
        let dunning: Dunning = document::get(ctx, &name)?;
        if !dunning.has_unpaid_overdue_payments(ctx)? {
            set_dunning_status(ctx, &dunning, false, false)?;
        }
    }
    Ok(())
}

/// Isi `body_text`, `closing_text`, dan `language` dari Dunning Letter Text (`get_dunning_letter_text`); tanpa
/// teks yang cocok keduanya dikosongkan. Teks berisi template Jinja belum dirender, sehingga dilewati.
pub fn set_letter_text(ctx: &mut Ctx<'_>, dunning: &mut Dunning) -> Result<()> {
    let Some(kind) = set(&dunning.dunning_type).map(str::to_string) else {
        return Ok(());
    };
    let language = s(&dunning.language).to_string();
    let found = ctx
        .store
        .find("Dunning Letter Text", &[("parent", Value::from(kind.as_str()))])?
        .into_iter()
        .find(|r| {
            if language.is_empty() {
                crate::common::flag(r, "is_default_language")
            } else {
                text(r, "language") == language
            }
        });
    let plain = |row: &Row, field: &str| {
        let value = text(row, field);
        (!value.is_empty() && !value.contains("{{") && !value.contains("{%")).then(|| value.to_string())
    };
    dunning.body_text = found.as_ref().and_then(|row| plain(row, "body_text"));
    dunning.closing_text = found.as_ref().and_then(|row| plain(row, "closing_text"));
    if let Some(language) = found.map(|row| text(&row, "language").to_string()) {
        dunning.language = Some(language).filter(|l| !l.is_empty());
    }
    Ok(())
}

/// `create_dunning`: Dunning (belum disimpan) untuk tunggakan satu Sales Invoice.
pub fn create_dunning(ctx: &mut Ctx<'_>, sales_invoice: &str) -> Result<Dunning> {
    let invoice = row_of(ctx, "Sales Invoice", sales_invoice)?;
    if !submitted(&invoice) {
        return throw(format!("Sales Invoice {sales_invoice} is not submitted"));
    }
    let today = ctx.now().date();
    let copy = |key: &str| Some(text(&invoice, key).to_string()).filter(|v| !v.is_empty());
    let mut doc = Dunning {
        naming_series: Some("DUNN-.MM.-.YY.-".into()),
        company: copy("company"),
        customer: copy("customer"),
        customer_name: copy("customer_name"),
        currency: copy("currency"),
        customer_address: copy("customer_address"),
        posting_date: Some(today),
        conversion_rate: decimal(num(&invoice, "conversion_rate")),
        ..Dunning::default()
    };
    let schedules = schedules_of(ctx, sales_invoice)?;
    let live = payment_schedule_outstanding(&invoice, &schedules, false);
    let mut ordered = schedules.clone();
    ordered.sort_by_key(|r| r.get("idx").map_or(0, |v| frappe_core::num::cint(v, 0)));
    for row in &ordered {
        let due = date_of(row, "due_date");
        let outstanding = live.get(text(row, "name")).copied().unwrap_or(0.0);
        if num(row, "outstanding") <= 0.0 || due >= Some(today) || Money::of(ctx).flt(outstanding) <= 0.0 {
            continue;
        }
        let value = |key: &str| Some(text(row, key).to_string()).filter(|v| !v.is_empty());
        doc.overdue_payments.push(OverduePayment {
            sales_invoice: Some(sales_invoice.to_string()),
            payment_schedule: value("name"),
            payment_term: value("payment_term"),
            mode_of_payment: value("mode_of_payment"),
            description: value("description"),
            due_date: due,
            payment_amount: decimal(num(row, "payment_amount")),
            invoice_portion: decimal(num(row, "invoice_portion")),
            outstanding: decimal(outstanding),
            ..OverduePayment::default()
        });
    }
    let due = date_of(&invoice, "due_date");
    if schedules.is_empty()
        && text(&invoice, "is_opening") == "Yes"
        && due.is_some_and(|d| d < today)
        && num(&invoice, "outstanding_amount") > 0.0
    {
        doc.overdue_payments.push(OverduePayment {
            sales_invoice: Some(sales_invoice.to_string()),
            due_date: due,
            outstanding: decimal(invoice_outstanding(&invoice)),
            ..OverduePayment::default()
        });
    }
    if doc.overdue_payments.is_empty() {
        return throw("There are no overdue payments to include in this Dunning.");
    }
    let company = s(&doc.company).to_string();
    let kind = ctx
        .store
        .find(
            "Dunning Type",
            &[
                ("company", Value::from(company.as_str())),
                ("is_default", Value::from(1)),
            ],
        )?
        .into_iter()
        .next();
    if let Some(kind) = &kind {
        let value = |key: &str| Some(text(kind, key).to_string()).filter(|v| !v.is_empty());
        doc.dunning_type = value("name");
        doc.rate_of_interest = decimal(num(kind, "rate_of_interest"));
        let rate = float(doc.conversion_rate);
        doc.dunning_fee = decimal(num(kind, "dunning_fee") / if rate == 0.0 { 1.0 } else { rate });
        doc.income_account = value("income_account");
        doc.cost_center = value("cost_center");
        doc.language = copy("language");
    }
    doc.validate(ctx)?;
    set_letter_text(ctx, &mut doc)?;
    Ok(doc)
}

/// `outstanding_amount` Sales Invoice sebelum posting, untuk [`refresh_changed`].
pub(crate) fn outstanding_snapshot(ctx: &mut Ctx<'_>, invoices: &[String]) -> Result<Vec<(String, f64)>> {
    let mut out = Vec::new();
    for invoice in invoices {
        let outstanding = num(&row_of(ctx, "Sales Invoice", invoice)?, "outstanding_amount");
        out.push((invoice.clone(), outstanding));
    }
    Ok(out)
}

/// `update_linked_dunnings` untuk tiap faktur pada snapshot.
pub(crate) fn refresh_changed(ctx: &mut Ctx<'_>, before: &[(String, f64)]) -> Result<()> {
    for (invoice, previous) in before {
        update_linked_dunnings(ctx, invoice, *previous)?;
    }
    Ok(())
}

/// Endpoint Dunning (ACC-06-001, ACC-09-025).
pub fn register(reg: &mut Registry) {
    let arg = |args: &Row, key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    reg.whitelist(
        "erpnext.accounts.doctype.sales_invoice.mapper.create_dunning",
        Method::new(move |ctx: &mut Ctx<'_>, args: Row| {
            let invoice = arg(&args, "source_name");
            require(ctx, "Sales Invoice", Perm::Read, &invoice)?;
            require(ctx, Dunning::DOCTYPE, Perm::Create, "")?;
            create_dunning(ctx, &invoice)
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        "erpnext.accounts.doctype.dunning.dunning.get_dunning_letter_text",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, Dunning::DOCTYPE, Perm::Read, "")?;
            let doc = doc_arg(&args)?;
            let mut dunning: Dunning =
                frappe_core::meta::serde_json::from_value(Value::Object(doc.into_iter().collect()))?;
            set_letter_text(ctx, &mut dunning)?;
            Ok(frappe_core::meta::serde_json::to_value(&dunning)?)
        })
        .methods(&["POST"]),
    );
}

impl Controller for Dunning {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &[
            "GL Entry",
            "Stock Ledger Entry",
            "Repost Item Valuation",
            "Repost Payment Ledger",
            "Repost Payment Ledger Items",
            "Repost Accounting Ledger",
            "Repost Accounting Ledger Items",
            "Unreconcile Payment",
            "Unreconcile Payment Entries",
            "Payment Ledger Entry",
            "Serial and Batch Bundle",
        ]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        validate_accounting_period_on_doc_save(ctx, Self::DOCTYPE, s(&self.company), self.posting_date)?;
        self.validate_currency(ctx)?;
        self.set_dunning_fee(ctx)?;
        self.validate_overdue_payment_references(ctx)?;
        self.validate_overdue_payments(ctx)?;
        self.validate_totals(ctx);
        if self.base.docstatus == frappe_core::meta::DocStatus::Draft {
            self.status = Some("Draft".into());
            self.superseded_by = None;
        }
        self.set_dunning_level(ctx)
    }

    fn before_submit(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if !self.dunning_amount.is_zero() && set(&self.income_account).is_none() {
            return throw("Income Account is required to collect dunning fees or interest.");
        }
        self.status = Some("Unresolved".into());
        self.superseded_by = None;
        Ok(())
    }

    fn before_cancel(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        self.status = Some("Cancelled".into());
        Ok(())
    }
}
