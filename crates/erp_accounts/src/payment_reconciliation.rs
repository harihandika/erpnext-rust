//! Payment Reconciliation (ACC-03-010, ACC-09-040, sebagian): alokasikan sisa Payment Entry ke Sales atau Purchase
//! Invoice yang belum lunas. Port `payment_reconciliation.py` dan `reconcile_against_document` (`accounts/utils.py`).
//!
//! Belum: Journal Entry sebagai pembayaran atau tagihan, nota debit/kredit, uang muka terhadap order, selisih kurs
//! (satu mata uang), dimensi akuntansi, payment request, dan Process Payment Reconciliation di latar belakang.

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
    Money, decimal, doc_arg, flag, float, json as number, require, row_of, s, set, text, throw,
};
use crate::dunning::{outstanding_snapshot, refresh_changed};
use crate::sales_invoice::refresh_status;
use crate::{
    PaymentEntry, PaymentReconciliation, PaymentReconciliationAllocation, PaymentReconciliationInvoice,
    PaymentReconciliationPayment,
};

const PAYMENT: &str = "Payment Entry";

/// Filter wajib.
struct Scope {
    company: String,
    party_type: String,
    party: String,
    account: String,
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
    doc.payments = payments(ctx, doc, &scope)?;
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
fn add_references(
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

/// `reconcile`: terapkan tabel `allocation`, lalu muat ulang tabel yang belum direkonsiliasi.
pub fn reconcile(ctx: &mut Ctx<'_>, doc: &mut PaymentReconciliation) -> Result<()> {
    let scope = Scope::of(doc)?;
    validate_allocation(doc)?;
    let mut by_payment: BTreeMap<&str, Vec<&PaymentReconciliationAllocation>> = BTreeMap::new();
    for row in &doc.allocation {
        if set(&row.invoice_number).is_none() || row.allocated_amount.is_zero() {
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
        &format!("{PATH}.is_auto_process_enabled"),
        Method::new(|ctx: &mut Ctx<'_>, _: Row| {
            single::get_value(ctx, "Accounts Settings", "auto_reconcile_payments")
        }),
    );
}
