//! Payment Reconciliation (ACC-03-010, ACC-09-040, sebagian): alokasikan sisa Payment Entry atau baris Journal
//! Entry ke Sales atau Purchase Invoice yang belum lunas. Port `payment_reconciliation.py` dan
//! `reconcile_against_document` (`accounts/utils.py`).
//!
//! Belum: Journal Entry sebagai tagihan, nota debit/kredit (retur belum ada), selisih kurs (satu mata uang),
//! dimensi akuntansi, payment request, dan Process Payment Reconciliation di latar belakang.

use std::collections::BTreeMap;

use erp_accounts_core::general_ledger::repost_payment_ledger;
use frappe_core::document;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::method::Method;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Perm, Registry, Result, single};

use crate::bank::{date_of, num};
use crate::common::{
    Money, decimal, doc_arg, flag, float, json as number, require, row_of, s, set, set_advance_paid, text,
    throw,
};
use crate::dunning::{outstanding_snapshot, refresh_changed};
use crate::sales_invoice::refresh_status;
use crate::{
    JournalEntry, PaymentEntry, PaymentReconciliation, PaymentReconciliationAllocation,
    PaymentReconciliationInvoice, PaymentReconciliationPayment,
};

const PAYMENT: &str = "Payment Entry";
const JOURNAL: &str = "Journal Entry";
const LINES: &str = "Journal Entry Account";

/// Filter wajib.
pub(crate) struct Scope {
    pub company: String,
    pub party_type: String,
    pub party: String,
    pub account: String,
}

impl Scope {
    fn of(doc: &PaymentReconciliation) -> Result<Scope> {
        let mandatory = |value: &Option<String>, label: &str| match set(value) {
            Some(v) => Ok(v.to_string()),
            None => throw(format!("Please select {label} first")),
        };
        Ok(Scope {
            company: mandatory(&doc.company, "Company")?,
            party_type: mandatory(&doc.party_type, "Party Type")?,
            party: mandatory(&doc.party, "Party")?,
            account: mandatory(&doc.receivable_payable_account, "Receivable / Payable Account")?,
        })
    }

    /// (tipe pembayaran, kolom akun pihak, DocType invoice).
    fn side(&self) -> Result<(&'static str, &'static str, &'static str)> {
        match self.party_type.as_str() {
            "Customer" => Ok(("Receive", "paid_from", "Sales Invoice")),
            "Supplier" => Ok(("Pay", "paid_to", "Purchase Invoice")),
            other => throw(format!(
                "Reconciliation for Party Type {other} is not supported yet"
            )),
        }
    }
}

fn within(date: Option<NaiveDate>, from: Option<NaiveDate>, to: Option<NaiveDate>) -> bool {
    from.is_none_or(|f| date.is_some_and(|d| d >= f)) && to.is_none_or(|t| date.is_some_and(|d| d <= t))
}

/// Batas minimum dan maksimum; nol berarti tanpa batas.
fn bounded(value: f64, minimum: f64, maximum: f64) -> bool {
    (minimum == 0.0 || value >= minimum) && (maximum == 0.0 || value <= maximum)
}

fn optional(value: &str) -> Option<String> {
    Some(value.to_string()).filter(|v| !v.is_empty())
}

fn limit<T>(rows: &mut Vec<T>, count: i64) {
    if let Ok(count) = usize::try_from(count) {
        if count > 0 {
            rows.truncate(count);
        }
    }
}

fn payments(
    ctx: &mut Ctx<'_>,
    doc: &PaymentReconciliation,
    scope: &Scope,
) -> Result<Vec<PaymentReconciliationPayment>> {
    let (payment_type, party_field, _) = scope.side()?;
    let mut rows: Vec<Row> = ctx
        .store
        .find(
            PAYMENT,
            &[
                ("company", Value::from(scope.company.as_str())),
                ("party_type", Value::from(scope.party_type.as_str())),
                ("party", Value::from(scope.party.as_str())),
                ("docstatus", Value::from(1)),
            ],
        )?
        .into_iter()
        .filter(|r| {
            let unallocated = num(r, "unallocated_amount");
            text(r, "payment_type") == payment_type
                && text(r, party_field) == scope.account
                && unallocated > 0.0
                && within(
                    date_of(r, "posting_date"),
                    doc.from_payment_date,
                    doc.to_payment_date,
                )
                && bounded(
                    unallocated,
                    float(doc.minimum_payment_amount),
                    float(doc.maximum_payment_amount),
                )
                && set(&doc.cost_center).is_none_or(|c| text(r, "cost_center") == c)
                && set(&doc.payment_name).is_none_or(|n| text(r, "name").contains(n))
        })
        .collect();
    rows.sort_by_key(|r| (date_of(r, "posting_date"), text(r, "name").to_string()));
    limit(&mut rows, doc.payment_limit);
    let currency_field = format!("{party_field}_account_currency");
    Ok(rows
        .iter()
        .map(|r| PaymentReconciliationPayment {
            reference_type: Some(PAYMENT.into()),
            reference_name: optional(text(r, "name")),
            posting_date: date_of(r, "posting_date"),
            amount: decimal(num(r, "unallocated_amount")),
            currency: optional(text(r, &currency_field)),
            exchange_rate: decimal(1.0),
            cost_center: optional(text(r, "cost_center")),
            remarks: optional(text(r, "remarks")),
            ..PaymentReconciliationPayment::default()
        })
        .collect())
}

/// Saldo belum direferensikan satu baris jurnal pada akun pihak (kredit untuk piutang, debit untuk hutang).
fn line_amount(scope: &Scope, line: &Row) -> Result<f64> {
    let sign = if scope.side()?.0 == "Receive" { 1.0 } else { -1.0 };
    Ok(sign * (num(line, "credit_in_account_currency") - num(line, "debit_in_account_currency")))
}

fn unlinked(line: &Row) -> bool {
    matches!(
        text(line, "reference_type"),
        "" | "Sales Order" | "Purchase Order"
    )
}

/// `get_jv_entries`.
fn journal_payments(
    ctx: &mut Ctx<'_>,
    doc: &PaymentReconciliation,
    scope: &Scope,
) -> Result<Vec<PaymentReconciliationPayment>> {
    let lines = ctx.store.find(
        LINES,
        &[
            ("party_type", Value::from(scope.party_type.as_str())),
            ("party", Value::from(scope.party.as_str())),
            ("account", Value::from(scope.account.as_str())),
            ("docstatus", Value::from(1)),
        ],
    )?;
    let mut out = Vec::new();
    for line in lines {
        let amount = line_amount(scope, &line)?;
        if amount <= 0.0
            || !unlinked(&line)
            || !bounded(
                amount,
                float(doc.minimum_payment_amount),
                float(doc.maximum_payment_amount),
            )
            || set(&doc.cost_center).is_some_and(|c| text(&line, "cost_center") != c)
            || set(&doc.bank_cash_account).is_some_and(|a| !text(&line, "against_account").contains(a))
        {
            continue;
        }
        let journal = row_of(ctx, JOURNAL, text(&line, "parent"))?;
        let posting = date_of(&journal, "posting_date");
        if text(&journal, "company") != scope.company
            || !within(posting, doc.from_payment_date, doc.to_payment_date)
            || set(&doc.payment_name).is_some_and(|n| !text(&journal, "name").contains(n))
        {
            continue;
        }
        out.push(PaymentReconciliationPayment {
            reference_type: Some(JOURNAL.into()),
            reference_name: optional(text(&journal, "name")),
            reference_row: optional(text(&line, "name")),
            posting_date: posting,
            amount: decimal(amount),
            currency: optional(text(&line, "account_currency")),
            exchange_rate: decimal(1.0),
            cost_center: optional(text(&line, "cost_center")),
            remarks: optional(text(&journal, "remark")),
            is_advance: optional(text(&line, "is_advance")),
            ..PaymentReconciliationPayment::default()
        });
    }
    out.sort_by_key(|r| (r.posting_date, r.reference_name.clone()));
    limit(&mut out, doc.payment_limit);
    Ok(out)
}

/// `get_outstanding_invoices` dari Payment Ledger, dibatasi ke invoice.
fn invoices(
    ctx: &mut Ctx<'_>,
    doc: &PaymentReconciliation,
    scope: &Scope,
) -> Result<Vec<PaymentReconciliationInvoice>> {
    let (_, _, invoice_type) = scope.side()?;
    let mut totals: BTreeMap<String, (f64, f64, Option<NaiveDate>, String)> = BTreeMap::new();
    for r in ctx.store.find(
        "Payment Ledger Entry",
        &[
            ("account", Value::from(scope.account.as_str())),
            ("party_type", Value::from(scope.party_type.as_str())),
            ("party", Value::from(scope.party.as_str())),
            ("delinked", Value::from(0)),
        ],
    )? {
        if text(&r, "company") != scope.company || text(&r, "against_voucher_type") != invoice_type {
            continue;
        }
        let name = text(&r, "against_voucher_no").to_string();
        let amount = num(&r, "amount_in_account_currency");
        let own = text(&r, "voucher_type") == invoice_type && text(&r, "voucher_no") == name;
        let total = totals.entry(name).or_default();
        total.1 += amount;
        if own {
            total.0 += amount;
            total.2 = date_of(&r, "posting_date");
            total.3 = text(&r, "account_currency").to_string();
        }
    }
    let money = Money::of(ctx);
    let mut rows = Vec::new();
    for (name, (amount, outstanding, posting_date, currency)) in totals {
        let outstanding = money.flt(outstanding);
        if outstanding <= 0.005
            || !within(posting_date, doc.from_invoice_date, doc.to_invoice_date)
            || !bounded(
                outstanding,
                float(doc.minimum_invoice_amount),
                float(doc.maximum_invoice_amount),
            )
            || set(&doc.invoice_name).is_some_and(|n| !name.contains(n))
            || flag(&row_of(ctx, invoice_type, &name)?, "is_return")
        {
            continue;
        }
        rows.push(PaymentReconciliationInvoice {
            invoice_type: Some(invoice_type.into()),
            invoice_number: Some(name),
            invoice_date: posting_date,
            amount: decimal(money.flt(amount)),
            outstanding_amount: decimal(outstanding),
            currency: optional(&currency),
            ..PaymentReconciliationInvoice::default()
        });
    }
    rows.sort_by_key(|r| r.invoice_date);
    limit(&mut rows, doc.invoice_limit);
    Ok(rows)
}

/// `get_unreconciled_entries`: isi tabel `payments` dan `invoices`.
pub fn get_unreconciled_entries(ctx: &mut Ctx<'_>, doc: &mut PaymentReconciliation) -> Result<()> {
    if doc.payment_limit < 0 || doc.invoice_limit < 0 {
        return throw("Payment Limit and Invoice Limit must be a non-negative integer");
    }
    let scope = Scope::of(doc)?;
    let mut found = payments(ctx, doc, &scope)?;
    found.extend(journal_payments(ctx, doc, &scope)?);
    limit(&mut found, doc.payment_limit);
    found.sort_by_key(|p| p.posting_date);
    doc.payments = found;
    doc.invoices = invoices(ctx, doc, &scope)?;
    Ok(())
}

/// `allocate_entries`: bagi tiap pembayaran ke invoice berurutan.
pub fn allocate_entries(ctx: &mut Ctx<'_>, doc: &mut PaymentReconciliation) -> Result<()> {
    if doc.invoices.is_empty() {
        return throw("No records found in the Invoices table");
    }
    if doc.payments.is_empty() {
        return throw("No records found in the Payments table");
    }
    let money = Money::of(ctx);
    let mut open: Vec<f64> = doc.invoices.iter().map(|i| float(i.outstanding_amount)).collect();
    let mut rows = Vec::new();
    for pay in &doc.payments {
        let original = float(pay.amount);
        let mut remaining = original;
        for (invoice, outstanding) in doc.invoices.iter().zip(open.iter_mut()) {
            let available = remaining;
            let allocated;
            if remaining >= *outstanding {
                allocated = *outstanding;
                remaining = money.flt(remaining - *outstanding);
                *outstanding = 0.0;
            } else {
                allocated = remaining;
                *outstanding = money.flt(*outstanding - remaining);
                remaining = 0.0;
            }
            if allocated != 0.0 {
                rows.push(PaymentReconciliationAllocation {
                    reference_type: pay.reference_type.clone(),
                    reference_name: pay.reference_name.clone(),
                    reference_row: pay.reference_row.clone(),
                    invoice_type: invoice.invoice_type.clone(),
                    invoice_number: invoice.invoice_number.clone(),
                    unreconciled_amount: decimal(original),
                    amount: decimal(available),
                    allocated_amount: decimal(allocated),
                    currency: invoice.currency.clone(),
                    cost_center: pay.cost_center.clone(),
                    exchange_rate: decimal(1.0),
                    ..PaymentReconciliationAllocation::default()
                });
            }
            if remaining == 0.0 {
                break;
            }
        }
    }
    doc.allocation = rows;
    Ok(())
}

/// `validate_allocation`.
fn validate_allocation(doc: &PaymentReconciliation) -> Result<()> {
    let mut outstanding: BTreeMap<(&str, &str), f64> = doc
        .invoices
        .iter()
        .map(|i| {
            (
                (s(&i.invoice_type), s(&i.invoice_number)),
                float(i.outstanding_amount),
            )
        })
        .collect();
    let mut found = false;
    for (i, row) in doc.allocation.iter().enumerate() {
        let allocated = float(row.allocated_amount);
        let key = (s(&row.invoice_type), s(&row.invoice_number));
        if key.0.is_empty() || key.1.is_empty() || allocated == 0.0 {
            continue;
        }
        found = true;
        let idx = i + 1;
        if allocated < 0.0 {
            return throw("Allocated amount cannot be negative");
        }
        if float(row.amount) - allocated < -0.000_001 {
            return throw(format!(
                "Row {idx}: Allocated amount {} must be less than or equal to remaining payment amount {}",
                row.allocated_amount.normalize(),
                row.amount.normalize()
            ));
        }
        let open = outstanding.entry(key).or_insert(0.0);
        if allocated - *open > 0.009 {
            return throw(format!(
                "Row {idx}: Allocated amount {} must be less than or equal to invoice outstanding amount {open}",
                row.allocated_amount.normalize()
            ));
        }
        *open -= allocated;
    }
    if !found {
        return throw("No records found in Allocation table");
    }
    Ok(())
}

/// Tambahkan referensi ke Payment Entry tersubmit, lalu posting ulang Payment Ledger-nya.
pub(crate) fn add_references(
    ctx: &mut Ctx<'_>,
    scope: &Scope,
    payment: &str,
    rows: &[&PaymentReconciliationAllocation],
) -> Result<()> {
    let (_, _, invoice_type) = scope.side()?;
    let entry: PaymentEntry = document::get(ctx, payment)?;
    let money = Money::of(ctx);
    let unallocated = money.flt(float(entry.unallocated_amount));
    let unchanged = rows
        .iter()
        .all(|r| money.flt(float(r.unreconciled_amount)) == unallocated);
    if num(&row_of(ctx, PAYMENT, payment)?, "docstatus") != 1.0
        || s(&entry.party_type) != scope.party_type
        || s(&entry.party) != scope.party
        || !unchanged
    {
        return throw("Payment Entry has been modified after you pulled it. Please pull it again.");
    }
    let total: f64 = rows.iter().map(|r| float(r.allocated_amount)).sum();
    if money.flt(total) > unallocated {
        return throw("Allocated amount cannot be greater than unadjusted amount");
    }
    let invoices: Vec<String> = rows.iter().map(|r| s(&r.invoice_number).to_string()).collect();
    let sales = if invoice_type == "Sales Invoice" {
        invoices.clone()
    } else {
        Vec::new()
    };
    let before = outstanding_snapshot(ctx, &sales)?;
    for (i, row) in rows.iter().enumerate() {
        let idx = entry.references.len() + i + 1;
        if s(&row.invoice_type) != invoice_type {
            return throw(format!("Only {invoice_type} can be reconciled here"));
        }
        let invoice = row_of(ctx, invoice_type, s(&row.invoice_number))?;
        let allocated = money.flt(float(row.allocated_amount));
        let outstanding = money.flt(num(&invoice, "outstanding_amount"));
        if num(&invoice, "docstatus") != 1.0 || allocated > outstanding {
            return throw(format!(
                "Allocated Amount cannot be greater than outstanding amount of {}",
                s(&row.invoice_number)
            ));
        }
        let mut reference = Row::new();
        for (key, value) in [
            ("name", Value::from(format!("{payment}-rec-{idx}"))),
            ("parent", Value::from(payment)),
            ("parenttype", Value::from(PAYMENT)),
            ("parentfield", Value::from("references")),
            ("idx", Value::from(idx)),
            ("docstatus", Value::from(1)),
            ("reference_doctype", Value::from(invoice_type)),
            ("reference_name", Value::from(s(&row.invoice_number))),
            ("total_amount", number(num(&invoice, "grand_total"))),
            ("outstanding_amount", number(money.flt(outstanding - allocated))),
            ("allocated_amount", number(allocated)),
            ("exchange_rate", number(1.0)),
            ("account", Value::from(scope.account.as_str())),
        ] {
            reference.insert(key.into(), value);
        }
        ctx.store.insert("Payment Entry Reference", reference)?;
    }
    let allocated = money.flt(float(entry.total_allocated_amount) + total);
    store::set_value(
        ctx.store,
        PAYMENT,
        payment,
        &[
            ("total_allocated_amount", number(allocated)),
            ("base_total_allocated_amount", number(allocated)),
            ("unallocated_amount", number(money.flt(unallocated - total))),
        ],
    )?;
    let entry: PaymentEntry = document::get(ctx, payment)?;
    let gl_map = entry.gl_map(ctx)?;
    repost_payment_ledger(ctx, PAYMENT, payment, gl_map)?;
    refresh_changed(ctx, &before)?;
    for invoice in &invoices {
        crate::unreconcile::sync_payment_schedule(ctx, invoice_type, invoice)?;
        refresh_status(ctx, invoice_type, invoice)?;
    }
    Ok(())
}

/// `update_reference_in_journal_entry`: baris jurnal dipecah, bagian yang dialokasikan menunjuk invoice.
pub(crate) fn add_journal_reference(
    ctx: &mut Ctx<'_>,
    scope: &Scope,
    journal: &str,
    allocation: &PaymentReconciliationAllocation,
) -> Result<()> {
    let (receive, _, invoice_type) = scope.side()?;
    if s(&allocation.invoice_type) != invoice_type {
        return throw(format!("Only {invoice_type} can be reconciled here"));
    }
    let modified = "Payment Entry has been modified after you pulled it. Please pull it again.";
    let line = row_of(ctx, LINES, s(&allocation.reference_row))?;
    let money = Money::of(ctx);
    let available = money.flt(line_amount(scope, &line)?);
    if num(&line, "docstatus") != 1.0
        || text(&line, "parent") != journal
        || text(&line, "party") != scope.party
        || text(&line, "account") != scope.account
        || !unlinked(&line)
        || available != money.flt(float(allocation.amount))
    {
        return throw(modified);
    }
    let invoice = row_of(ctx, invoice_type, s(&allocation.invoice_number))?;
    let allocated = money.flt(float(allocation.allocated_amount));
    if num(&invoice, "docstatus") != 1.0 || allocated > money.flt(num(&invoice, "outstanding_amount")) {
        return throw(format!(
            "Allocated Amount cannot be greater than outstanding amount of {}",
            s(&allocation.invoice_number)
        ));
    }
    let (column, base_column) = if receive == "Receive" {
        ("credit_in_account_currency", "credit")
    } else {
        ("debit_in_account_currency", "debit")
    };
    let order = (
        text(&line, "reference_type").to_string(),
        text(&line, "reference_name").to_string(),
    );
    let mut reference = vec![
        ("reference_type", Value::from(invoice_type)),
        ("reference_name", Value::from(s(&allocation.invoice_number))),
    ];
    if !order.0.is_empty() {
        reference.push(("advance_voucher_type", Value::from(order.0.as_str())));
        reference.push(("advance_voucher_no", Value::from(order.1.as_str())));
    }
    let remaining = money.flt(available - allocated);
    if remaining == 0.0 {
        store::set_value(ctx.store, LINES, text(&line, "name"), &reference)?;
    } else {
        let rate = match num(&line, "exchange_rate") {
            r if r != 0.0 => r,
            _ => 1.0,
        };
        let base = money.flt(allocated * rate);
        let values = [
            (column, number(remaining)),
            (base_column, number(money.flt(num(&line, base_column) - base))),
        ];
        store::set_value(ctx.store, LINES, text(&line, "name"), &values)?;
        let siblings = ctx.store.find(LINES, &[("parent", Value::from(journal))])?;
        let idx = siblings.iter().map(|r| num(r, "idx") as i64).max().unwrap_or(0) + 1;
        let mut split = line.clone();
        for (key, value) in reference {
            split.insert(key.into(), value);
        }
        for (key, value) in [
            ("name", Value::from(format!("{journal}-rec-{idx}"))),
            ("idx", Value::from(idx)),
            (column, number(allocated)),
            (base_column, number(base)),
        ] {
            split.insert(key.into(), value);
        }
        ctx.store.insert(LINES, split)?;
    }
    if !order.0.is_empty() {
        set_advance_paid(ctx, &order.0, &order.1)?;
    }
    let sales = if invoice_type == "Sales Invoice" {
        vec![s(&allocation.invoice_number).to_string()]
    } else {
        Vec::new()
    };
    let before = outstanding_snapshot(ctx, &sales)?;
    let entry: JournalEntry = document::get(ctx, journal)?;
    let gl_map = entry.gl_map(ctx)?;
    repost_payment_ledger(ctx, JOURNAL, journal, gl_map)?;
    refresh_changed(ctx, &before)?;
    crate::unreconcile::sync_payment_schedule(ctx, invoice_type, s(&allocation.invoice_number))?;
    refresh_status(ctx, invoice_type, s(&allocation.invoice_number))
}

/// `update_reference_in_payment_entry` untuk baris Order: alokasinya dipindah (seluruhnya atau sebagian) ke
/// invoice. `amounts` = (invoice, nilai baris saat ditarik, nilai yang dipakai).
pub(crate) fn move_order_reference(
    ctx: &mut Ctx<'_>,
    scope: &Scope,
    payment: &str,
    line: &str,
    (invoice, pulled, allocated): (&str, f64, f64),
) -> Result<()> {
    let (_, _, invoice_type) = scope.side()?;
    let money = Money::of(ctx);
    let line = row_of(ctx, "Payment Entry Reference", line)?;
    let header = row_of(ctx, PAYMENT, payment)?;
    let available = money.flt(num(&line, "allocated_amount"));
    let order = (
        text(&line, "reference_doctype").to_string(),
        text(&line, "reference_name").to_string(),
    );
    if num(&header, "docstatus") != 1.0
        || text(&header, "party") != scope.party
        || text(&line, "parent") != payment
        || !matches!(order.0.as_str(), "Sales Order" | "Purchase Order")
        || available != money.flt(pulled)
        || money.flt(allocated) > available
    {
        return throw("Payment Entry has been modified after you pulled it. Please pull it again.");
    }
    let document = row_of(ctx, invoice_type, invoice)?;
    let outstanding = money.flt(num(&document, "outstanding_amount"));
    if money.flt(allocated) > outstanding {
        return throw(format!(
            "Allocated Amount cannot be greater than outstanding amount of {invoice}"
        ));
    }
    let values = [
        ("reference_doctype", Value::from(invoice_type)),
        ("reference_name", Value::from(invoice)),
        ("total_amount", number(num(&document, "grand_total"))),
        ("outstanding_amount", number(money.flt(outstanding - allocated))),
        ("account", Value::from(scope.account.as_str())),
    ];
    let name = text(&line, "name").to_string();
    let remaining = money.flt(available - allocated);
    if remaining == 0.0 {
        store::set_value(ctx.store, "Payment Entry Reference", &name, &values)?;
    } else {
        let rest = [("allocated_amount", number(remaining))];
        store::set_value(ctx.store, "Payment Entry Reference", &name, &rest)?;
        let filters = [("parent", Value::from(payment))];
        let siblings = ctx.store.find("Payment Entry Reference", &filters)?;
        let idx = siblings.iter().map(|r| num(r, "idx") as i64).max().unwrap_or(0) + 1;
        let mut split = line.clone();
        for (key, value) in values {
            split.insert(key.into(), value);
        }
        split.insert("name".into(), Value::from(format!("{payment}-rec-{idx}")));
        split.insert("idx".into(), Value::from(idx));
        split.insert("allocated_amount".into(), number(allocated));
        ctx.store.insert("Payment Entry Reference", split)?;
    }
    set_advance_paid(ctx, &order.0, &order.1)?;
    let sales = if invoice_type == "Sales Invoice" {
        vec![invoice.to_string()]
    } else {
        Vec::new()
    };
    let before = outstanding_snapshot(ctx, &sales)?;
    let entry: PaymentEntry = document::get(ctx, payment)?;
    let gl_map = entry.gl_map(ctx)?;
    repost_payment_ledger(ctx, PAYMENT, payment, gl_map)?;
    refresh_changed(ctx, &before)?;
    crate::unreconcile::sync_payment_schedule(ctx, invoice_type, invoice)?;
    refresh_status(ctx, invoice_type, invoice)
}

/// `reconcile`: terapkan tabel `allocation`, lalu muat ulang tabel yang belum direkonsiliasi.
pub fn reconcile(ctx: &mut Ctx<'_>, doc: &mut PaymentReconciliation) -> Result<()> {
    let scope = Scope::of(doc)?;
    validate_allocation(doc)?;
    let account = row_of(ctx, "Account", &scope.account)?;
    let company = row_of(ctx, "Company", &scope.company)?;
    let currency = text(&account, "account_currency");
    if !currency.is_empty() && currency != text(&company, "default_currency") {
        return throw("Reconciling a foreign currency party account is not supported yet");
    }
    let mut by_payment: BTreeMap<&str, Vec<&PaymentReconciliationAllocation>> = BTreeMap::new();
    let mut journals: Vec<&PaymentReconciliationAllocation> = Vec::new();
    for row in &doc.allocation {
        if set(&row.invoice_number).is_none() || row.allocated_amount.is_zero() {
            continue;
        }
        if s(&row.reference_type) == JOURNAL {
            journals.push(row);
            continue;
        }
        if s(&row.reference_type) != PAYMENT {
            return throw(format!(
                "Reconciling {} is not supported yet",
                s(&row.reference_type)
            ));
        }
        by_payment.entry(s(&row.reference_name)).or_default().push(row);
    }
    ctx.transaction(|ctx| {
        for (payment, rows) in &by_payment {
            add_references(ctx, &scope, payment, rows)?;
        }
        for row in &journals {
            add_journal_reference(ctx, &scope, s(&row.reference_name), row)?;
        }
        Ok(())
    })?;
    doc.allocation.clear();
    get_unreconciled_entries(ctx, doc)
}

const PATH: &str = "erpnext.accounts.doctype.payment_reconciliation.payment_reconciliation";

type Action = fn(&mut Ctx<'_>, &mut PaymentReconciliation) -> Result<()>;

/// `validate_access` lalu jalankan `action` pada dokumen yang dikirim.
fn with_doc(ctx: &mut Ctx<'_>, args: &Row, action: Action) -> Result<Value> {
    require(ctx, "Payment Reconciliation", Perm::Write, "")?;
    let mut doc: PaymentReconciliation =
        serde_json::from_value(Value::Object(doc_arg(args)?.into_iter().collect()))?;
    if let Some(company) = set(&doc.company) {
        require(ctx, "Company", Perm::Select, company)?;
    }
    if let Some(account) = set(&doc.receivable_payable_account) {
        require(ctx, "Account", Perm::Read, account)?;
    }
    if let (Some(party_type), Some(party)) = (set(&doc.party_type), set(&doc.party)) {
        require(ctx, party_type, Perm::Read, party)?;
    }
    action(ctx, &mut doc)?;
    Ok(serde_json::to_value(&doc)?)
}

/// Baris pertama argumen daftar (objek JSON atau teks JSON).
fn first_of(args: &Row, key: &str) -> Result<Row> {
    let value = match args.get(key) {
        Some(Value::String(text)) => serde_json::from_str::<Value>(text)?,
        Some(other) => other.clone(),
        None => Value::Null,
    };
    Ok(value
        .as_array()
        .and_then(|rows| rows.first())
        .and_then(Value::as_object)
        .map(|row| row.clone().into_iter().collect())
        .unwrap_or_default())
}

/// `calculate_difference_on_allocation_change`: selisih kurs antara pembayaran dan faktur atas jumlah yang
/// dialokasikan. Nol bila akun pihak bermata uang company.
fn difference_on_allocation(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    require(ctx, "Payment Reconciliation", Perm::Write, "")?;
    let doc: Row = doc_arg(args)?;
    let (payment, invoice) = (first_of(args, "payment_entry")?, first_of(args, "invoice")?);
    let account = row_of(ctx, "Account", text(&doc, "receivable_payable_account"))?;
    let company = row_of(ctx, "Company", text(&doc, "company"))?;
    if text(&account, "account_currency") == text(&company, "default_currency") {
        return Ok(number(0.0));
    }
    let value = |row: &Row, key: &str| row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)));
    let kind = text(&invoice, "invoice_type").to_string();
    let invoice_rate = value(
        &row_of(ctx, &kind, text(&invoice, "invoice_number"))?,
        "conversion_rate",
    );
    let reference = text(&payment, "reference_type").to_string();
    let payment_rate = if matches!(reference.as_str(), "Sales Invoice" | "Purchase Invoice") {
        value(
            &row_of(ctx, &reference, text(&payment, "reference_name"))?,
            "conversion_rate",
        )
    } else {
        match value(&payment, "exchange_rate") {
            0.0 => 1.0,
            rate => rate,
        }
    };
    let allocated = value(args, "allocated_amount");
    let money = crate::common::Money::of(ctx);
    Ok(number(money.flt((payment_rate - invoice_rate) * allocated)))
}

/// `get_queries_for_dimension_filters`: filter pencarian tiap Accounting Dimension.
fn dimension_queries(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    require(ctx, "Payment Reconciliation", Perm::Read, "")?;
    if !ctx.registry.has("Accounting Dimension") {
        return Ok(Value::from(Vec::<Value>::new()));
    }
    let company = text(args, "company");
    let mut out = Vec::new();
    for dimension in ctx
        .store
        .find("Accounting Dimension", &[("disabled", Value::from(0))])?
    {
        let doctype = text(&dimension, "document_type");
        if !ctx.registry.has(doctype) {
            continue;
        }
        let meta = ctx.doctype(doctype)?;
        let mut filters = serde_json::Map::new();
        if !company.is_empty() && meta.fields.iter().any(|f| f.fieldname == "company") {
            filters.insert("company".into(), Value::from(company));
        }
        if meta.is_tree {
            filters.insert("is_group".into(), Value::from(0));
        }
        out.push(serde_json::json!({"fieldname": dimension.get("fieldname"), "filters": filters}));
    }
    Ok(Value::from(out))
}

/// Endpoint Payment Reconciliation.
pub fn register(reg: &mut Registry) {
    reg.whitelist(
        &format!("{PATH}.get_unreconciled_entries"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| with_doc(ctx, &args, get_unreconciled_entries))
            .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{PATH}.allocate_entries"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| with_doc(ctx, &args, allocate_entries)).methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{PATH}.reconcile"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| with_doc(ctx, &args, reconcile)).methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{PATH}.calculate_difference_on_allocation_change"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| difference_on_allocation(ctx, &args)).methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{PATH}.get_queries_for_dimension_filters"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| dimension_queries(ctx, &args)),
    );
    reg.whitelist(
        &format!("{PATH}.is_auto_process_enabled"),
        Method::new(|ctx: &mut Ctx<'_>, _: Row| {
            single::get_value(ctx, "Accounts Settings", "auto_reconcile_payments")
        }),
    );
}
