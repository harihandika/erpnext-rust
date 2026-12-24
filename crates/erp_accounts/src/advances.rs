//! Uang muka pada invoice (`accounts/services/advances.py`): cari Payment Entry dan Journal Entry terbuka,
//! isi tabel `advances`, dan alokasikan saat submit memakai mesin Payment Reconciliation.
//!
//! Belum: akun uang muka terpisah dan akun pihak bermata uang asing (selisih kurs); yang terakhir ditolak.

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use crate::PaymentReconciliationAllocation;
use crate::common::{Money, decimal, flag, float, json as number, row_of, text, throw};
use crate::payment_reconciliation::{Scope, add_journal_reference, add_references, move_order_reference};

/// Invoice yang mencari atau memakai uang muka.
pub(crate) struct Target {
    pub company: String,
    pub party_type: &'static str,
    pub party: String,
    pub account: String,
    /// Sales Order atau Purchase Order pada baris item.
    pub orders: Vec<String>,
}

impl Target {
    fn customer(&self) -> bool {
        self.party_type == "Customer"
    }

    fn order_doctype(&self) -> &'static str {
        if self.customer() {
            "Sales Order"
        } else {
            "Purchase Order"
        }
    }
}

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

/// Satu baris tabel `advances` (tanpa alokasi).
fn advance(kind: &str, name: &str, row: &str, remarks: &str, amount: f64, rate: f64) -> Value {
    json!({
        "reference_type": kind, "reference_name": name, "reference_row": row, "remarks": remarks,
        "advance_amount": number(amount), "ref_exchange_rate": number(rate),
    })
}

/// `get_advance_journal_entries`.
fn journal_advances(ctx: &mut Ctx<'_>, target: &Target, include_unallocated: bool) -> Result<Vec<Value>> {
    let column = if target.customer() {
        "credit_in_account_currency"
    } else {
        "debit_in_account_currency"
    };
    let filters = [
        ("account", Value::from(target.account.as_str())),
        ("party_type", Value::from(target.party_type)),
        ("party", Value::from(target.party.as_str())),
        ("is_advance", Value::from("Yes")),
        ("docstatus", Value::from(1)),
    ];
    let mut found: Vec<(String, Value)> = Vec::new();
    for line in ctx.store.find("Journal Entry Account", &filters)? {
        let amount = num(&line, column);
        let order = text(&line, "reference_name");
        let unallocated = include_unallocated && order.is_empty();
        let ordered = text(&line, "reference_type") == target.order_doctype()
            && target.orders.iter().any(|o| o == order);
        if amount <= 0.0 || !(unallocated || ordered) {
            continue;
        }
        let journal = row_of(ctx, "Journal Entry", text(&line, "parent"))?;
        let row = advance(
            "Journal Entry",
            text(&line, "parent"),
            text(&line, "name"),
            text(&journal, "remark"),
            amount,
            num(&line, "exchange_rate"),
        );
        found.push((text(&journal, "posting_date").to_string(), row));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found.into_iter().map(|(_, row)| row).collect())
}

/// `get_advance_payment_entries`: alokasi ke order invoice, lalu sisa yang belum dialokasikan.
fn payment_advances(ctx: &mut Ctx<'_>, target: &Target, include_unallocated: bool) -> Result<Vec<Value>> {
    let (kind, account, rate) = if target.customer() {
        ("Receive", "paid_from", "source_exchange_rate")
    } else {
        ("Pay", "paid_to", "target_exchange_rate")
    };
    let filters = [
        ("payment_type", Value::from(kind)),
        ("party_type", Value::from(target.party_type)),
        ("party", Value::from(target.party.as_str())),
        (account, Value::from(target.account.as_str())),
        ("docstatus", Value::from(1)),
    ];
    let mut entries = ctx.store.find("Payment Entry", &filters)?;
    entries.sort_by(|a, b| text(a, "posting_date").cmp(text(b, "posting_date")));
    let mut ordered = Vec::new();
    let mut open = Vec::new();
    for entry in &entries {
        let (name, remarks) = (text(entry, "name"), text(entry, "remarks"));
        if !target.orders.is_empty() {
            let filters = [
                ("parent", Value::from(name)),
                ("reference_doctype", Value::from(target.order_doctype())),
            ];
            for line in ctx.store.find("Payment Entry Reference", &filters)? {
                if target.orders.iter().any(|o| o == text(&line, "reference_name")) {
                    let amount = num(&line, "allocated_amount");
                    let row = text(&line, "name");
                    ordered.push(advance(
                        "Payment Entry",
                        name,
                        row,
                        remarks,
                        amount,
                        num(entry, rate),
                    ));
                }
            }
        }
        let unallocated = num(entry, "unallocated_amount");
        if include_unallocated && unallocated > 0.0 {
            open.push(advance(
                "Payment Entry",
                name,
                "",
                remarks,
                unallocated,
                num(entry, rate),
            ));
        }
    }
    ordered.append(&mut open);
    Ok(ordered)
}

/// `set_advances`: alokasikan uang muka terbuka berurutan sampai `limit`; baris tanpa alokasi dibuang.
pub(crate) fn allocate(
    ctx: &mut Ctx<'_>,
    target: &Target,
    include_unallocated: bool,
    limit: f64,
) -> Result<Vec<Value>> {
    let mut entries = journal_advances(ctx, target, include_unallocated)?;
    entries.extend(payment_advances(ctx, target, include_unallocated)?);
    let money = Money::of(ctx);
    let mut left = money.flt(limit);
    let mut out = Vec::new();
    for mut entry in entries {
        let amount = entry
            .get("advance_amount")
            .map_or(0.0, |v| float(frappe_core::num::flt(v)));
        let allocated = money.flt(left.min(amount));
        if allocated <= 0.0 {
            break;
        }
        left = money.flt(left - allocated);
        if let Some(row) = entry.as_object_mut() {
            row.insert("allocated_amount".into(), number(allocated));
        }
        out.push(entry);
    }
    Ok(out)
}

/// `update_against_document_in_jv`: arahkan alokasi uang muka ke invoice yang baru disubmit.
pub(crate) fn apply(
    ctx: &mut Ctx<'_>,
    target: &Target,
    invoice_type: &str,
    invoice: &str,
    rows: &[Row],
) -> Result<()> {
    let scope = Scope {
        company: target.company.clone(),
        party_type: target.party_type.to_string(),
        party: target.party.clone(),
        account: target.account.clone(),
    };
    for row in rows {
        let value = |key: &str| row.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        let amount = |key: &str| row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)));
        let allocated = amount("allocated_amount");
        if allocated == 0.0 {
            continue;
        }
        let (kind, name, line) = (
            value("reference_type"),
            value("reference_name"),
            value("reference_row"),
        );
        let advance = amount("advance_amount");
        let allocation = PaymentReconciliationAllocation {
            reference_type: Some(kind.clone()),
            reference_name: Some(name.clone()),
            reference_row: Some(line.clone()),
            invoice_type: Some(invoice_type.to_string()),
            invoice_number: Some(invoice.to_string()),
            amount: decimal(advance),
            unreconciled_amount: decimal(advance),
            allocated_amount: decimal(allocated),
            ..PaymentReconciliationAllocation::default()
        };
        match kind.as_str() {
            "Journal Entry" => add_journal_reference(ctx, &scope, &name, &allocation)?,
            "Payment Entry" if !line.is_empty() => {
                move_order_reference(ctx, &scope, &name, &line, (invoice, advance, allocated))?;
            }
            "Payment Entry" => add_references(ctx, &scope, &name, &[&allocation])?,
            _ => return throw(format!("Advances from {kind} are not supported")),
        }
    }
    Ok(())
}

/// Akun pihak bermata uang asing butuh jurnal selisih kurs yang belum ada.
pub(crate) fn check_currency(ctx: &mut Ctx<'_>, target: &Target) -> Result<()> {
    let account = row_of(ctx, "Account", &target.account)?;
    let company = row_of(ctx, "Company", &target.company)?;
    let currency = text(&account, "account_currency");
    if !currency.is_empty() && currency != text(&company, "default_currency") {
        return throw("Advances against a foreign currency party account are not supported yet");
    }
    if flag(&account, "disabled") {
        return throw(format!("Account {} is disabled", target.account));
    }
    Ok(())
}
