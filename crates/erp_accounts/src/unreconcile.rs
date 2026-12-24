//! Unreconcile Payment (ACC-05-031) dan endpoint `unreconcile_payment.py`: melepas alokasi Payment Entry atau
//! Journal Entry dari invoice/order tanpa membatalkan dokumen pembayarannya.
//!
//! Belum: jurnal selisih kurs lama untuk retur (data warisan Python) dan Advance Payment Ledger.

use std::collections::BTreeMap;

use erp_accounts_core::PaymentLedgerEntry;
use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Perm, Registry, Result};

use crate::common::{
    Money, doc_arg, flag, float, json as number, require, row_of, s, set_advance_paid, text, throw,
};
use crate::dunning::{outstanding_snapshot, refresh_changed};
use crate::sales_invoice::refresh_status;
use crate::{JournalEntry, UnreconcilePayment, UnreconcilePaymentEntries};

const TYPES: [&str; 2] = ["Payment Entry", "Journal Entry"];
const SUPPORTED: &str = "Only Payment Entry and Journal Entry are supported";

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

fn is_invoice(doctype: &str) -> bool {
    matches!(doctype, "Sales Invoice" | "Purchase Invoice")
}

fn is_order(doctype: &str) -> bool {
    matches!(doctype, "Sales Order" | "Purchase Order")
}

#[derive(Default)]
struct Linked {
    account: String,
    party_type: String,
    party: String,
    currency: String,
    amount: f64,
}

/// `get_linked_payments_for_doc`: alokasi yang masih menempel pada voucher, dari Payment Ledger (order dari
/// baris referensi pembayaran karena order tidak punya entri ledger).
fn linked_allocations(ctx: &mut Ctx<'_>, company: &str, doctype: &str, name: &str) -> Result<Vec<Value>> {
    let invoice = is_invoice(doctype);
    let filters = [
        ("company", Value::from(company)),
        (
            if invoice {
                "against_voucher_no"
            } else {
                "voucher_no"
            },
            Value::from(name),
        ),
        ("delinked", Value::from(0)),
    ];
    let mut groups: BTreeMap<(String, String), Linked> = BTreeMap::new();
    for row in ctx.store.find(PaymentLedgerEntry::DOCTYPE, &filters)? {
        let amount = num(&row, "amount_in_account_currency");
        let key = if invoice {
            if num(&row, "amount") >= 0.0 || !TYPES.contains(&text(&row, "voucher_type")) {
                continue;
            }
            (text(&row, "voucher_type"), text(&row, "voucher_no"))
        } else {
            if text(&row, "against_voucher_no") == name {
                continue;
            }
            (
                text(&row, "against_voucher_type"),
                text(&row, "against_voucher_no"),
            )
        };
        let group = groups.entry((key.0.to_string(), key.1.to_string())).or_default();
        group.account = text(&row, "account").to_string();
        group.party_type = text(&row, "party_type").to_string();
        group.party = text(&row, "party").to_string();
        group.currency = text(&row, "account_currency").to_string();
        group.amount += amount;
    }
    if !invoice {
        let (child, type_field, name_field, amount_field) = if doctype == "Payment Entry" {
            (
                "Payment Entry Reference",
                "reference_doctype",
                "reference_name",
                "allocated_amount",
            )
        } else {
            (
                "Journal Entry Account",
                "reference_type",
                "reference_name",
                "debit_in_account_currency",
            )
        };
        for row in ctx.store.find(child, &[("parent", Value::from(name))])? {
            let kind = text(&row, type_field);
            if !is_order(kind) {
                continue;
            }
            let mut amount = num(&row, amount_field);
            if child == "Journal Entry Account" {
                amount += num(&row, "credit_in_account_currency");
            }
            let group = groups
                .entry((kind.to_string(), text(&row, name_field).to_string()))
                .or_default();
            group.amount += amount;
        }
    }
    let money = Money::of(ctx);
    Ok(groups
        .into_iter()
        .filter(|(_, g)| money.flt(g.amount.abs()) > 0.0)
        .map(|((kind, reference), g)| {
            json!({"company": company, "account": g.account, "party_type": g.party_type, "party": g.party,
                "reference_doctype": kind, "reference_name": reference,
                "allocated_amount": number(money.flt(g.amount.abs())), "account_currency": g.currency})
        })
        .collect())
}

impl UnreconcilePayment {
    fn linked(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Value>> {
        let (company, kind, name) = (s(&self.company), s(&self.voucher_type), s(&self.voucher_no));
        if company.is_empty() || kind.is_empty() || name.is_empty() {
            return Ok(Vec::new());
        }
        linked_allocations(ctx, company, kind, name)
    }
}

/// Lepas referensi pembayaran ke satu voucher, lalu arahkan ledger-nya kembali ke pembayaran itu sendiri.
fn unlink(ctx: &mut Ctx<'_>, (kind, payment): (&str, &str), (ref_type, ref_no): (&str, &str)) -> Result<()> {
    if kind == "Payment Entry" {
        let filters = [
            ("parent", Value::from(payment)),
            ("reference_doctype", Value::from(ref_type)),
            ("reference_name", Value::from(ref_no)),
        ];
        let rows = ctx.store.find("Payment Entry Reference", &filters)?;
        if !rows.is_empty() {
            let total: f64 = rows.iter().map(|r| num(r, "allocated_amount")).sum();
            crate::payment_request::restore_requests(ctx, &rows)?;
            ctx.store.delete("Payment Entry Reference", &filters)?;
            let entry = row_of(ctx, "Payment Entry", payment)?;
            let money = Money::of(ctx);
            let values = [
                (
                    "total_allocated_amount",
                    number(money.flt(num(&entry, "total_allocated_amount") - total)),
                ),
                (
                    "base_total_allocated_amount",
                    number(money.flt(num(&entry, "base_total_allocated_amount") - total)),
                ),
                (
                    "unallocated_amount",
                    number(money.flt(num(&entry, "unallocated_amount") + total)),
                ),
            ];
            store::set_value(ctx.store, "Payment Entry", payment, &values)?;
        }
    } else {
        let filters = [
            ("parent", Value::from(payment)),
            ("reference_type", Value::from(ref_type)),
            ("reference_name", Value::from(ref_no)),
        ];
        for row in ctx.store.find("Journal Entry Account", &filters)? {
            let values = [("reference_type", Value::Null), ("reference_name", Value::Null)];
            store::set_value(ctx.store, "Journal Entry Account", text(&row, "name"), &values)?;
        }
    }
    let filters = [
        ("voucher_type", Value::from(kind)),
        ("voucher_no", Value::from(payment)),
        ("against_voucher_type", Value::from(ref_type)),
        ("against_voucher", Value::from(ref_no)),
    ];
    for row in ctx.store.find("GL Entry", &filters)? {
        let values = [
            ("against_voucher_type", Value::Null),
            ("against_voucher", Value::Null),
        ];
        store::set_value(ctx.store, "GL Entry", text(&row, "name"), &values)?;
    }
    let filters = [
        ("voucher_type", Value::from(kind)),
        ("voucher_no", Value::from(payment)),
        ("against_voucher_type", Value::from(ref_type)),
        ("against_voucher_no", Value::from(ref_no)),
        ("delinked", Value::from(0)),
    ];
    for row in ctx.store.find(PaymentLedgerEntry::DOCTYPE, &filters)? {
        let values = [
            ("against_voucher_type", Value::from(kind)),
            ("against_voucher_no", Value::from(payment)),
        ];
        store::set_value(
            ctx.store,
            PaymentLedgerEntry::DOCTYPE,
            text(&row, "name"),
            &values,
        )?;
    }
    for child in ["Sales Invoice Advance", "Purchase Invoice Advance"] {
        if ctx.registry.has(child) {
            let filters = [
                ("parent", Value::from(ref_no)),
                ("reference_name", Value::from(payment)),
            ];
            ctx.store.delete(child, &filters)?;
        }
    }
    Ok(())
}

/// `cancel_exchange_gain_loss_journal`: jurnal selisih kurs otomatis antara kedua voucher ikut dibatalkan.
pub(crate) fn cancel_exchange_journals(
    ctx: &mut Ctx<'_>,
    payment: (&str, &str),
    reference: (&str, &str),
) -> Result<()> {
    let filters = [
        ("reference_type", Value::from(reference.0)),
        ("reference_name", Value::from(reference.1)),
        ("docstatus", Value::from(1)),
    ];
    let parents: Vec<String> = ctx
        .store
        .find("Journal Entry Account", &filters)?
        .iter()
        .map(|r| text(r, "parent").to_string())
        .collect();
    for parent in parents {
        let journal = row_of(ctx, "Journal Entry", &parent)?;
        if text(&journal, "voucher_type") != "Exchange Gain Or Loss"
            || !flag(&journal, "is_system_generated")
            || num(&journal, "docstatus") != 1.0
        {
            continue;
        }
        let rows = ctx.store.find(
            "Journal Entry Account",
            &[("parent", Value::from(parent.as_str()))],
        )?;
        let has = |(kind, name): (&str, &str)| {
            rows.iter()
                .any(|r| text(r, "reference_type") == kind && text(r, "reference_name") == name)
        };
        if rows.len() == 2 && has(payment) && has(reference) {
            let mut entry: JournalEntry = document::get(ctx, &parent)?;
            document::cancel(ctx, &mut entry)?;
        }
    }
    Ok(())
}

/// `sync_payment_schedule_outstanding`: sisa termin mengikuti outstanding invoice; termin jatuh tempo terawal
/// dilunasi lebih dulu, pembalikan dari yang terakhir.
pub(crate) fn sync_payment_schedule(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<()> {
    let document = row_of(ctx, doctype, name)?;
    if num(&document, "docstatus") != 1.0
        || flag(&document, "is_return")
        || !ctx.registry.has("Payment Schedule")
    {
        return Ok(());
    }
    let filters = [
        ("parent", Value::from(name)),
        ("parenttype", Value::from(doctype)),
    ];
    let mut terms = ctx.store.find("Payment Schedule", &filters)?;
    if terms.is_empty() {
        return Ok(());
    }
    let rate = match num(&document, "conversion_rate") {
        r if r != 0.0 => r,
        _ => 1.0,
    };
    let mut outstanding = num(&document, "outstanding_amount");
    if text(&document, "party_account_currency") != text(&document, "currency") {
        outstanding /= rate;
    }
    let money = Money::of(ctx);
    let mut amount = money.flt(terms.iter().map(|t| num(t, "outstanding")).sum::<f64>() - outstanding);
    let due = |row: &Row| NaiveDate::parse_from_str(text(row, "due_date"), "%Y-%m-%d").ok();
    terms.sort_by_key(|t| (due(t), num(t, "idx") as i64));
    if amount < 0.0 {
        terms.reverse();
    }
    let fields: &[&str] = if amount < 0.0 {
        &["paid_amount", "discounted_amount"]
    } else {
        &["paid_amount"]
    };
    for field in fields {
        for term in &mut terms {
            if amount == 0.0 {
                break;
            }
            let change = if amount > 0.0 {
                amount.min(num(term, "outstanding"))
            } else {
                amount.max(-num(term, field))
            };
            if change == 0.0 {
                continue;
            }
            let base = money.flt(change * rate);
            let mut values = vec![
                (
                    "outstanding",
                    number(money.flt(num(term, "outstanding") - change)),
                ),
                (*field, number(money.flt(num(term, field) + change))),
                (
                    "base_outstanding",
                    number(money.flt(num(term, "base_outstanding") - base)),
                ),
            ];
            if *field == "paid_amount" {
                values.push((
                    "base_paid_amount",
                    number(money.flt(num(term, "base_paid_amount") + base)),
                ));
            }
            store::set_value(ctx.store, "Payment Schedule", text(term, "name"), &values)?;
            for (key, value) in values {
                term.insert(key.into(), value);
            }
            amount = money.flt(amount - change);
        }
    }
    Ok(())
}

/// `update_voucher_outstanding` setelah alokasi dilepas.
fn refresh_voucher(ctx: &mut Ctx<'_>, row: &UnreconcilePaymentEntries) -> Result<()> {
    let (kind, name) = (s(&row.reference_doctype), s(&row.reference_name));
    if is_order(kind) {
        return set_advance_paid(ctx, kind, name);
    }
    if !is_invoice(kind) {
        return Ok(());
    }
    let sales = if kind == "Sales Invoice" {
        vec![name.to_string()]
    } else {
        Vec::new()
    };
    let before = outstanding_snapshot(ctx, &sales)?;
    let filters = [
        ("against_voucher_type", Value::from(kind)),
        ("against_voucher_no", Value::from(name)),
        ("account", Value::from(s(&row.account))),
        ("party", Value::from(s(&row.party))),
        ("delinked", Value::from(0)),
    ];
    let entries = ctx.store.find(PaymentLedgerEntry::DOCTYPE, &filters)?;
    if entries.is_empty() {
        return Ok(());
    }
    let money = Money::of(ctx);
    let outstanding = money.flt(
        entries
            .iter()
            .map(|r| num(r, "amount_in_account_currency"))
            .sum::<f64>(),
    );
    store::set_value(
        ctx.store,
        kind,
        name,
        &[("outstanding_amount", number(outstanding))],
    )?;
    sync_payment_schedule(ctx, kind, name)?;
    refresh_changed(ctx, &before)?;
    refresh_status(ctx, kind, name)
}

impl Controller for UnreconcilePayment {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !TYPES.contains(&s(&self.voucher_type)) {
            return throw(SUPPORTED);
        }
        if !ctx.flags.ignore_permissions {
            require(ctx, s(&self.voucher_type), Perm::Write, s(&self.voucher_no))?;
        }
        Ok(())
    }

    fn before_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let linked = self.linked(ctx)?;
        let (kind, voucher) = (s(&self.voucher_type).to_string(), s(&self.voucher_no).to_string());
        for (i, row) in self.allocations.iter_mut().enumerate() {
            let (ref_type, ref_no) = (s(&row.reference_doctype), s(&row.reference_name));
            let found = linked
                .iter()
                .find(|d| d["reference_doctype"] == ref_type && d["reference_name"] == ref_no);
            let Some(found) = found else {
                return throw(format!(
                    "Row #{}: {ref_type} {ref_no} is not allocated against {kind} {voucher}",
                    i + 1
                ));
            };
            let details: UnreconcilePaymentEntries = serde_json::from_value(found.clone())?;
            row.account = details.account;
            row.party_type = details.party_type;
            row.party = details.party;
            row.allocated_amount = details.allocated_amount;
            row.account_currency = details.account_currency;
        }
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let (kind, payment) = (s(&self.voucher_type).to_string(), s(&self.voucher_no).to_string());
        for row in &self.allocations {
            let reference = (s(&row.reference_doctype), s(&row.reference_name));
            unlink(ctx, (&kind, &payment), reference)?;
            cancel_exchange_journals(ctx, (&kind, &payment), reference)?;
            refresh_voucher(ctx, row)?;
            let values = [("unlinked", Value::from(1))];
            store::set_value(ctx.store, "Unreconcile Payment Entries", &row.base.name, &values)?;
        }
        Ok(())
    }
}

/// `unlink_ref_doc_from_payment_entries` saat invoice dibatalkan, bila diizinkan Accounts Settings.
pub(crate) fn unlink_on_cancel(ctx: &mut Ctx<'_>, company: &str, doctype: &str, name: &str) -> Result<()> {
    if !ctx.registry.has("Accounts Settings") {
        return Ok(());
    }
    let setting = "unlink_payment_on_cancellation_of_invoice";
    let value = frappe_core::single::get_value(ctx, "Accounts Settings", setting)?;
    if frappe_core::num::cint(&value, 0) == 0 {
        return Ok(());
    }
    for linked in linked_allocations(ctx, company, doctype, name)? {
        let field = |key: &str| linked.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        let payment = (field("reference_doctype"), field("reference_name"));
        cancel_exchange_journals(ctx, (&payment.0, &payment.1), (doctype, name))?;
        unlink(ctx, (&payment.0, &payment.1), (doctype, name))?;
    }
    remove_ledger_references(ctx, doctype, name)
}

/// `update_accounting_ledgers_after_reference_removal` tanpa nama pembayaran: semua GL Entry yang menunjuk
/// voucher ini (termasuk milik voucher itu sendiri) dilepas, jadi entri pembalik juga tanpa `against_voucher`.
fn remove_ledger_references(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<()> {
    let filters = [
        ("against_voucher_type", Value::from(doctype)),
        ("against_voucher", Value::from(name)),
    ];
    for row in ctx.store.find("GL Entry", &filters)? {
        let values = [
            ("against_voucher_type", Value::Null),
            ("against_voucher", Value::Null),
        ];
        store::set_value(ctx.store, "GL Entry", text(&row, "name"), &values)?;
    }
    let filters = [
        ("against_voucher_type", Value::from(doctype)),
        ("against_voucher_no", Value::from(name)),
        ("delinked", Value::from(0)),
    ];
    for row in ctx.store.find(PaymentLedgerEntry::DOCTYPE, &filters)? {
        let values = [
            ("against_voucher_type", Value::from(text(&row, "voucher_type"))),
            ("against_voucher_no", Value::from(text(&row, "voucher_no"))),
        ];
        store::set_value(
            ctx.store,
            PaymentLedgerEntry::DOCTYPE,
            text(&row, "name"),
            &values,
        )?;
    }
    Ok(())
}

/// `doc_has_references`: jumlah alokasi yang bisa dilepas.
fn has_references(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<usize> {
    let key = if is_invoice(doctype) {
        "against_voucher_no"
    } else {
        "voucher_no"
    };
    let filters = [("delinked", Value::from(0)), (key, Value::from(name))];
    Ok(ctx
        .store
        .find(PaymentLedgerEntry::DOCTYPE, &filters)?
        .iter()
        .filter(|r| {
            if is_invoice(doctype) {
                num(r, "amount") < 0.0 && TYPES.contains(&text(r, "voucher_type"))
            } else {
                text(r, "against_voucher_no") != name
            }
        })
        .count())
}

/// `create_unreconcile_doc_for_selection`: satu dokumen tersubmit per pilihan.
fn create_for_selection(ctx: &mut Ctx<'_>, selections: &[Value]) -> Result<()> {
    let field = |row: &Value, key: &str| row.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    for row in selections {
        let kind = field(row, "voucher_type");
        if !TYPES.contains(&kind.as_str()) {
            return throw(SUPPORTED);
        }
        require(ctx, &kind, Perm::Write, &field(row, "voucher_no"))?;
    }
    for row in selections {
        let (company, kind, name) = (
            field(row, "company"),
            field(row, "voucher_type"),
            field(row, "voucher_no"),
        );
        let allocations: Vec<Value> = linked_allocations(ctx, &company, &kind, &name)?
            .into_iter()
            .filter(|a| {
                a["reference_doctype"] == field(row, "against_voucher_type").as_str()
                    && a["reference_name"] == field(row, "against_voucher_no").as_str()
            })
            .collect();
        let mut doc: UnreconcilePayment = serde_json::from_value(json!({
            "company": company, "voucher_type": kind, "voucher_no": name, "allocations": allocations,
        }))?;
        document::insert(ctx, &mut doc)?;
        document::submit(ctx, &mut doc)?;
    }
    Ok(())
}

const PATH: &str = "erpnext.accounts.doctype.unreconcile_payment.unreconcile_payment";

pub fn register(reg: &mut Registry) {
    let arg = |args: &Row, key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    reg.whitelist(
        &format!("{PATH}.doc_has_references"),
        Method::new(move |ctx: &mut Ctx<'_>, args: Row| {
            let (doctype, name) = (arg(&args, "doctype"), arg(&args, "docname"));
            if doctype.is_empty() || name.is_empty() {
                return throw("doctype and docname are required");
            }
            require(ctx, &doctype, Perm::Read, &name)?;
            has_references(ctx, &doctype, &name)
        }),
    );
    reg.whitelist(
        &format!("{PATH}.get_linked_payments_for_doc"),
        Method::new(move |ctx: &mut Ctx<'_>, args: Row| {
            let (company, doctype, name) = (
                arg(&args, "company"),
                arg(&args, "doctype"),
                arg(&args, "docname"),
            );
            if company.is_empty() || doctype.is_empty() || name.is_empty() {
                return Ok(Vec::new());
            }
            require(ctx, &doctype, Perm::Read, &name)?;
            linked_allocations(ctx, &company, &doctype, &name)
        }),
    );
    reg.whitelist(
        &format!("{PATH}.get_allocations_from_payment"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let doc: UnreconcilePayment =
                serde_json::from_value(Value::Object(doc_arg(&args)?.into_iter().collect()))?;
            require(ctx, UnreconcilePayment::DOCTYPE, Perm::Read, "")?;
            require(ctx, s(&doc.voucher_type), Perm::Read, s(&doc.voucher_no))?;
            doc.linked(ctx)
        }),
    );
    reg.whitelist(
        &format!("{PATH}.create_unreconcile_doc_for_selection"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let selections = match args.get("selections") {
                Some(Value::String(text)) => serde_json::from_str(text)?,
                Some(Value::Array(rows)) => rows.clone(),
                _ => Vec::new(),
            };
            create_for_selection(ctx, &selections)?;
            Ok(Value::Null)
        })
        .methods(&["POST"]),
    );
}
