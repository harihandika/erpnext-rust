//! Catat pembayaran cepat (`record_payment.py`): satu Payment Entry untuk satu atau beberapa faktur, dengan
//! biaya bank, pajak dipotong, dan write off. Juga alokasi nilai bayar ke rujukan (`payment_entry.py`).
//!
//! Belum: beda mata uang, diskon pembayaran awal, surel tanda terima, dan alokasi mengikuti Payment Request.

use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Registry, Result, document};

use crate::PaymentEntry;
use crate::common::{
    Money, decimal, doc_arg, float, json as number, permitted, require, row_of, s, set, text, throw,
};
use crate::default_accounts::get_default_account;
use crate::payment_mapper::get_payment_entry;

const PAYABLE: [&str; 4] = [
    "Sales Invoice",
    "Purchase Invoice",
    "Sales Order",
    "Purchase Order",
];

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

/// `allocate_amount_to_references` tanpa Payment Request. `paid` dalam mata uang akun pihak.
pub fn allocate(ctx: &Ctx<'_>, entry: &mut PaymentEntry, paid: f64, wanted: bool) {
    if !wanted {
        for row in &mut entry.references {
            row.allocated_amount = 0.into();
        }
        return;
    }
    let money = Money::of(ctx);
    let receive = s(&entry.payment_type) == "Receive";
    let party = s(&entry.party_type).to_string();
    let deductions: f64 = entry
        .deductions
        .iter()
        .filter(|d| !d.is_exchange_gain_loss)
        .map(|d| float(d.amount))
        .sum();
    let rate = match float(entry.source_exchange_rate) {
        0.0 => 1.0,
        rate => rate,
    };
    let sign = if receive { 1.0 } else { -1.0 };
    let paid = money.flt(paid + deductions / rate * sign);
    let (mut positive, mut negative) = (0.0, 0.0);
    for row in &entry.references {
        let outstanding = float(row.outstanding_amount);
        if outstanding > 0.0 {
            positive += outstanding;
        } else {
            negative -= outstanding;
        }
    }
    let (mut allocate_positive, mut allocate_negative) = (0.0, 0.0);
    if (receive && party == "Customer") || (!receive && matches!(party.as_str(), "Supplier" | "Employee")) {
        if positive > paid {
            allocate_negative = f64::min(money.flt(positive - paid), negative);
        }
        allocate_positive = paid + allocate_negative;
    } else if matches!(party.as_str(), "Supplier" | "Customer") {
        if paid > negative {
            return;
        }
        allocate_positive = money.flt(negative - paid);
        allocate_negative = paid + f64::min(positive, allocate_positive);
    }
    for row in &mut entry.references {
        let outstanding = float(row.outstanding_amount);
        if outstanding > 0.0 && allocate_positive >= 0.0 {
            let part = f64::min(allocate_positive, outstanding);
            row.allocated_amount = decimal(part);
            allocate_positive = money.flt(allocate_positive - part);
        } else if outstanding < 0.0 && allocate_negative != 0.0 {
            let part = f64::min(allocate_negative, -outstanding);
            row.allocated_amount = decimal(-part);
            allocate_negative = money.flt(allocate_negative - part);
        }
    }
}

/// `set_matched_payment_requests`: baris `[doctype, nama, alokasi, payment request]`.
pub fn set_matched_requests(entry: &mut PaymentEntry, matched: &Value) {
    let mut wanted: Vec<&Vec<Value>> = matched
        .as_array()
        .map(|rows| rows.iter().filter_map(Value::as_array).collect())
        .unwrap_or_default();
    for row in &mut entry.references {
        if set(&row.payment_request).is_some() {
            continue;
        }
        let found = wanted.iter().position(|m| {
            let text = |i: usize| m.get(i).and_then(Value::as_str).unwrap_or("");
            let amount = m.get(2).map_or(0.0, |v| float(frappe_core::num::flt(v)));
            text(0) == s(&row.reference_doctype)
                && text(1) == s(&row.reference_name)
                && (amount - float(row.allocated_amount)).abs() < 1e-9
        });
        if let Some(index) = found {
            let matched = wanted.remove(index);
            row.payment_request = matched.get(3).and_then(Value::as_str).map(str::to_string);
        }
    }
}

/// `get_permitted_names`.
fn names_of(ctx: &mut Ctx<'_>, dt: &str, names: &Value) -> Result<Vec<String>> {
    let parsed = match names {
        Value::String(text) => serde_json::from_str::<Value>(text)?,
        other => other.clone(),
    };
    let names: Vec<String> = parsed
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if !PAYABLE.contains(&dt) || names.is_empty() {
        return throw("Invalid request");
    }
    for name in &names {
        require(ctx, dt, Perm::Read, name)?;
    }
    Ok(names)
}

/// `get_payment_entry_for`: satu Payment Entry atas beberapa dokumen satu pihak, urut jatuh tempo.
pub fn entry_for(ctx: &mut Ctx<'_>, dt: &str, names: &[String]) -> Result<PaymentEntry> {
    let mut dated = Vec::new();
    for name in names {
        let due = text(&row_of(ctx, dt, name)?, "due_date").to_string();
        dated.push((due, name.clone()));
    }
    dated.sort();
    let mut dated = dated.into_iter();
    let Some((_, first)) = dated.next() else {
        return throw("Invalid request");
    };
    let mut entry = get_payment_entry(ctx, dt, &first, None, None)?;
    for (_, name) in dated {
        let other = get_payment_entry(ctx, dt, &name, None, None)?;
        let account = |e: &PaymentEntry| {
            if s(&e.payment_type) == "Receive" {
                e.paid_from.clone()
            } else {
                e.paid_to.clone()
            }
        };
        let same = entry.company == other.company
            && entry.payment_type == other.payment_type
            && entry.party_type == other.party_type
            && entry.party == other.party
            && account(&entry) == account(&other);
        if !same || other.references.is_empty() {
            return throw(format!(
                "{name} cannot be paid together with the other invoices. Select unpaid invoices of one {}.",
                s(&entry.party_type)
            ));
        }
        entry.references.extend(other.references);
        entry.deductions.extend(other.deductions);
        entry.paid_amount += other.paid_amount;
        entry.received_amount += other.received_amount;
    }
    for row in &mut entry.references {
        if set(&row.payment_term).is_some() && !row.payment_term_outstanding.is_zero() {
            row.outstanding_amount = row.payment_term_outstanding;
        }
    }
    Ok(entry)
}

/// `RecordPayment`: isi draft dari nilai dialog, lalu submit (atau simpan draft bila tak boleh submit).
pub fn record(
    ctx: &mut Ctx<'_>,
    dt: &str,
    names: &[String],
    values: &Row,
    save: bool,
) -> Result<PaymentEntry> {
    let mut entry = entry_for(ctx, dt, names)?;
    let receive = s(&entry.payment_type) == "Receive";
    let optional = |key: &str| Some(text(values, key).to_string()).filter(|v| !v.is_empty());
    if let Some(date) = optional("posting_date") {
        entry.posting_date = frappe_core::meta::chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d").ok();
    }
    entry.mode_of_payment = optional("mode_of_payment");
    entry.reference_no = optional("reference_no");
    entry.reference_date = optional("reference_date")
        .and_then(|d| frappe_core::meta::chrono::NaiveDate::parse_from_str(&d, "%Y-%m-%d").ok());
    if entry.paid_from_account_currency != entry.paid_to_account_currency {
        return throw("Use Edit Full Form to record a payment in two currencies.");
    }
    let currency = if receive {
        entry.paid_from_account_currency.clone()
    } else {
        entry.paid_to_account_currency.clone()
    };
    if let Some(account) = optional("account") {
        let details = row_of(ctx, "Account", &account)?;
        let company = s(&entry.company);
        if text(&details, "company") != company || !matches!(text(&details, "account_type"), "Bank" | "Cash")
        {
            return throw(format!("Select a bank or cash account of {company}."));
        }
        if text(&details, "account_currency") != s(&currency) {
            return throw(format!(
                "{account} is a {} account. Use Edit Full Form to pay through an account in another currency.",
                text(&details, "account_currency")
            ));
        }
        if receive {
            entry.paid_to = Some(account);
        } else {
            entry.paid_from = Some(account);
        }
        entry.bank_account = None;
    }
    if !entry.deductions.is_empty() {
        if save {
            return throw(
                "An early payment discount applies on this reference date. Use Edit Full Form to record it.",
            );
        }
        return Ok(entry);
    }
    let outstanding: f64 = entry
        .references
        .iter()
        .map(|r| float(r.outstanding_amount).abs())
        .sum();
    let refund = entry.references.iter().any(|r| float(r.outstanding_amount) < 0.0);
    let amount = num(values, "party_amount");
    if amount <= 0.0 {
        return throw("Enter an amount greater than zero.");
    }
    if refund && amount > outstanding {
        return throw(format!("A refund cannot be more than {outstanding}."));
    }
    entry.paid_amount = decimal(amount);
    entry.received_amount = decimal(amount);
    if !refund {
        add_deductions(ctx, &mut entry, dt, values, outstanding)?;
    }
    allocate(ctx, &mut entry, amount, true);
    if !save {
        return Ok(entry);
    }
    document::insert(ctx, &mut entry)?;
    if permitted(ctx, "Payment Entry", Perm::Submit, &entry.base.name)? {
        document::submit(ctx, &mut entry)?;
    }
    Ok(entry)
}

fn add_deductions(
    ctx: &mut Ctx<'_>,
    entry: &mut PaymentEntry,
    dt: &str,
    values: &Row,
    outstanding: f64,
) -> Result<()> {
    let company = s(&entry.company).to_string();
    let receive = s(&entry.payment_type) == "Receive";
    let (charges, withheld) = (num(values, "bank_charges"), num(values, "tax_withheld"));
    let mut rows = Vec::new();
    if receive && charges != 0.0 {
        let account = get_default_account(ctx, &company, "BANK_CHARGES", true)?;
        rows.push((charges, account.unwrap_or_default(), "Bank Charges"));
    }
    if receive && withheld != 0.0 {
        let account = text(values, "tax_withheld_account");
        if account.is_empty() {
            return throw("Select the account for Tax Withheld.");
        }
        rows.push((withheld, account.to_string(), "Tax Withheld"));
    }
    if crate::common::flag(values, "write_off") && matches!(dt, "Sales Invoice" | "Purchase Invoice") {
        let remaining = outstanding - (num(values, "party_amount") + charges + withheld);
        if remaining > 0.0 {
            let account = get_default_account(ctx, &company, "WRITE_OFF", true)?;
            let sign = if receive { 1.0 } else { -1.0 };
            rows.push((sign * remaining, account.unwrap_or_default(), "Write Off"));
        }
    }
    if rows.is_empty() {
        return Ok(());
    }
    let center = match set(&entry.cost_center) {
        Some(center) => center.to_string(),
        None => text(&row_of(ctx, "Company", &company)?, "cost_center").to_string(),
    };
    let rate = match float(entry.source_exchange_rate) {
        0.0 => 1.0,
        rate => rate,
    };
    let money = Money::of(ctx);
    for (amount, account, description) in rows {
        entry.deductions.push(serde_json::from_value(json!({
            "account": account, "cost_center": center, "amount": number(money.flt(amount * rate)),
            "description": description,
        }))?);
    }
    Ok(())
}

/// `get_unapplied_credit`: uang muka dan nota pihak yang belum dipakai, pada akun faktur.
pub fn unapplied_credit(ctx: &mut Ctx<'_>, dt: &str, dn: &str) -> Result<f64> {
    let (party_type, party_field, account_field) = match dt {
        "Sales Invoice" => ("Customer", "customer", "debit_to"),
        "Purchase Invoice" => ("Supplier", "supplier", "credit_to"),
        _ => return throw("Invalid request"),
    };
    require(ctx, "Payment Entry", Perm::Create, "")?;
    require(ctx, dt, Perm::Read, dn)?;
    let doc = row_of(ctx, dt, dn)?;
    let filters = [
        ("company", Value::from(text(&doc, "company"))),
        ("party_type", Value::from(party_type)),
        ("party", Value::from(text(&doc, party_field))),
        ("account", Value::from(text(&doc, account_field))),
        ("delinked", Value::from(0)),
    ];
    let mut totals: std::collections::BTreeMap<(String, String), f64> = std::collections::BTreeMap::new();
    for r in ctx.store.find("Payment Ledger Entry", &filters)? {
        let key = (
            text(&r, "against_voucher_type").to_string(),
            text(&r, "against_voucher_no").to_string(),
        );
        *totals.entry(key).or_default() += num(&r, "amount_in_account_currency");
    }
    let credit: f64 = totals.values().filter(|v| **v < 0.0).sum();
    Ok(Money::of(ctx).flt(credit.abs()))
}

pub fn register(reg: &mut Registry) {
    let path = |name: &str| format!("erpnext.accounts.doctype.payment_entry.record_payment.{name}");
    let on_entry = |name: &str| format!("erpnext.accounts.doctype.payment_entry.payment_entry.{name}");
    reg.whitelist(
        &path("record_payment"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, "Payment Entry", Perm::Create, "")?;
            let dt = text(&args, "dt").to_string();
            let names = names_of(ctx, &dt, args.get("names").unwrap_or(&Value::Null))?;
            let values = crate::common::object_arg(&args, "values")?;
            let save = !matches!(args.get("save"), Some(Value::Bool(false)))
                && args.get("save").is_none_or(|v| v.as_str() != Some("0"));
            Ok(serde_json::to_value(record(ctx, &dt, &names, &values, save)?)?)
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &path("get_payment_entry_for"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, "Payment Entry", Perm::Create, "")?;
            let dt = text(&args, "dt").to_string();
            let names = names_of(ctx, &dt, args.get("names").unwrap_or(&Value::Null))?;
            Ok(serde_json::to_value(entry_for(ctx, &dt, &names)?)?)
        }),
    );
    reg.whitelist(
        &path("get_unapplied_credit"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let amount = unapplied_credit(ctx, text(&args, "dt"), text(&args, "dn"))?;
            Ok(number(amount))
        }),
    );
    reg.whitelist(
        &on_entry("allocate_amount_to_references"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, "Payment Entry", Perm::Write, "")?;
            let mut entry: PaymentEntry =
                serde_json::from_value(Value::Object(doc_arg(&args)?.into_iter().collect()))?;
            let wanted = crate::common::flag(&args, "allocate_payment_amount");
            allocate(ctx, &mut entry, num(&args, "paid_amount"), wanted);
            Ok(serde_json::to_value(entry)?)
        }),
    );
    reg.whitelist(
        &on_entry("set_matched_payment_requests"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, "Payment Entry", Perm::Write, "")?;
            let mut entry: PaymentEntry =
                serde_json::from_value(Value::Object(doc_arg(&args)?.into_iter().collect()))?;
            let matched = match args.get("matched_payment_requests") {
                Some(Value::String(text)) => serde_json::from_str(text)?,
                Some(other) => other.clone(),
                None => Value::Null,
            };
            set_matched_requests(&mut entry, &matched);
            Ok(serde_json::to_value(entry)?)
        }),
    );
}
