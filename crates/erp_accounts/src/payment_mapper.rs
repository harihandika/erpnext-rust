//! `get_payment_entry` (`payment_entry.py`): draft Payment Entry dari Sales/Purchase Invoice atau Order.
//!
//! Belum: beda mata uang akun pihak dan kas/bank, diskon termin, Dunning, retur, dan pajak.

use erp_transactions::party::find_party_account;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Registry, Result, single};

use crate::PaymentEntry;
use crate::common::{Money, flag, json as number, require, row_of, text, throw};

/// Nilai numerik baris (`flt`).
fn num(row: &Row, key: &str) -> f64 {
    row.get(key)
        .map_or(0.0, |v| crate::common::float(frappe_core::num::flt(v)))
}

/// Baris `Bank Account` pertama yang cocok dan tidak dinonaktifkan.
fn bank_account_where(ctx: &mut Ctx<'_>, filters: &[(&str, Value)]) -> Result<Option<String>> {
    if !ctx.registry.has("Bank Account") {
        return Ok(None);
    }
    Ok(ctx
        .store
        .find("Bank Account", filters)?
        .iter()
        .find(|r| !flag(r, "disabled"))
        .map(|r| text(r, "name").to_string()))
}

/// `get_default_company_bank_account`: rekening company pilihan pihak, lalu default Company.
pub(crate) fn default_company_bank_account(
    ctx: &mut Ctx<'_>,
    company: &str,
    party_type: &str,
    party: &str,
) -> Result<Option<String>> {
    if !ctx.registry.has("Bank Account") {
        return Ok(None);
    }
    if ctx.registry.has(party_type) && !party.is_empty() {
        let preferred = text(&row_of(ctx, party_type, party)?, "default_bank_account").to_string();
        let row = row_of(ctx, "Bank Account", &preferred)?;
        if !preferred.is_empty() && flag(&row, "is_company_account") && text(&row, "company") == company {
            return Ok(Some(preferred));
        }
    }
    let filters = [
        ("is_company_account", Value::from(1)),
        ("is_default", Value::from(1)),
        ("company", Value::from(company)),
    ];
    bank_account_where(ctx, &filters)
}

/// `get_party_bank_account`.
pub(crate) fn party_bank_account(ctx: &mut Ctx<'_>, party_type: &str, party: &str) -> Result<Option<String>> {
    let filters = [
        ("party_type", Value::from(party_type)),
        ("party", Value::from(party)),
        ("is_default", Value::from(1)),
    ];
    bank_account_where(ctx, &filters)
}

/// `get_default_bank_cash_account` untuk Bank lalu Cash: akun kas/bank pembayaran dan mata uangnya.
fn bank_cash_account(
    ctx: &mut Ctx<'_>,
    company: &str,
    mode_of_payment: &str,
    named: &str,
) -> Result<Option<(String, String)>> {
    let mut account = named.to_string();
    if !mode_of_payment.is_empty() && ctx.registry.has("Mode of Payment Account") {
        let filters = [
            ("parent", Value::from(mode_of_payment)),
            ("company", Value::from(company)),
        ];
        if let Some(row) = ctx.store.find("Mode of Payment Account", &filters)?.first() {
            account = text(row, "default_account").to_string();
        }
    }
    if account.is_empty() {
        let defaults = row_of(ctx, "Company", company)?;
        for (kind, field) in [("Bank", "default_bank_account"), ("Cash", "default_cash_account")] {
            account = text(&defaults, field).to_string();
            if account.is_empty() {
                let filters = [
                    ("company", Value::from(company)),
                    ("account_type", Value::from(kind)),
                    ("is_group", Value::from(0)),
                ];
                let found = ctx.store.find("Account", &filters)?;
                if let [only] = found.as_slice() {
                    account = text(only, "name").to_string();
                }
            }
            if !account.is_empty() {
                break;
            }
        }
    }
    if account.is_empty() {
        return Ok(None);
    }
    require(ctx, "Account", Perm::Read, &account)?;
    let currency = text(&row_of(ctx, "Account", &account)?, "account_currency").to_string();
    Ok(Some((account, currency)))
}

/// Baris anak sebuah dokumen, urut `idx`.
pub(crate) fn child_rows(ctx: &mut Ctx<'_>, doctype: &str, parent: &str, field: &str) -> Result<Vec<Row>> {
    if !ctx.registry.has(doctype) {
        return Ok(Vec::new());
    }
    let filters = [
        ("parent", Value::from(parent)),
        ("parentfield", Value::from(field)),
    ];
    let mut rows = ctx.store.find(doctype, &filters)?;
    rows.sort_by_key(|r| r.get("idx").map_or(0, |v| frappe_core::num::cint(v, 0)));
    Ok(rows)
}

/// Baris pajak sebuah template Sales/Purchase Taxes and Charges, siap disalin ke dokumen.
pub(crate) fn template_taxes(ctx: &mut Ctx<'_>, child: &str, template: &str) -> Result<Vec<Value>> {
    child_rows(ctx, child, template, "taxes")?
        .into_iter()
        .map(|mut row| -> Result<Value> {
            for key in ["name", "parent", "parenttype", "parentfield", "idx", "docstatus"] {
                row.remove(key);
            }
            Ok(serde_json::to_value(row)?)
        })
        .collect()
}

/// `get_payment_entry(dt, dn, party_amount, bank_account)`: draft yang belum disimpan.
pub fn get_payment_entry(
    ctx: &mut Ctx<'_>,
    dt: &str,
    dn: &str,
    party_amount: Option<f64>,
    bank_account: Option<&str>,
) -> Result<PaymentEntry> {
    let (party_type, party_field) = match dt {
        "Sales Invoice" | "Sales Order" => ("Customer", "customer"),
        "Purchase Invoice" | "Purchase Order" => ("Supplier", "supplier"),
        _ => return throw(format!("Payment Entry cannot be made from {dt} yet")),
    };
    let order = matches!(dt, "Sales Order" | "Purchase Order");
    let doc = row_of(ctx, dt, dn)?;
    if doc.is_empty() {
        return throw(format!("{dt} {dn} not found"));
    }
    require(ctx, dt, Perm::Read, dn)?;
    if order {
        let allowance = if ctx.registry.has("Accounts Settings") {
            let value = single::get_value(ctx, "Accounts Settings", "over_billing_allowance")?;
            crate::common::float(frappe_core::num::flt(&value))
        } else {
            0.0
        };
        if Money::of(ctx).flt(num(&doc, "per_billed")) >= 100.0 + allowance {
            return throw(format!("Can only make payment against unbilled {dt}"));
        }
    }
    let company = text(&doc, "company").to_string();
    let party = text(&doc, party_field).to_string();
    let account_field = match dt {
        "Sales Invoice" => "debit_to",
        "Purchase Invoice" => "credit_to",
        _ => "",
    };
    let stored = text(&doc, account_field).to_string();
    let mut party_account = crate::invoice_discounting::invoice_party_account(ctx, dt, dn, &stored)?;
    if party_account.is_empty() {
        party_account = find_party_account(ctx, party_type, &party, &company)?.unwrap_or_default();
    }
    let party_currency = text(&row_of(ctx, "Account", &party_account)?, "account_currency").to_string();
    let company_currency = text(&row_of(ctx, "Company", &company)?, "default_currency").to_string();

    let money = Money::of(ctx);
    let receive = dt == "Sales Order"
        || (dt == "Sales Invoice" && num(&doc, "outstanding_amount") > 0.0)
        || (dt == "Purchase Invoice" && num(&doc, "outstanding_amount") < 0.0);
    let in_company = party_currency == company_currency;
    let total = |rounded: &str, grand: &str| {
        let value = num(&doc, rounded);
        if value == 0.0 { num(&doc, grand) } else { value }
    };
    let (grand_total, outstanding) = if let Some(amount) = party_amount.filter(|a| *a != 0.0) {
        (amount, amount)
    } else {
        let grand_total = if in_company {
            total("base_rounded_total", "base_grand_total")
        } else {
            total("rounded_total", "grand_total")
        };
        let outstanding = if order {
            money.flt(grand_total - num(&doc, "advance_paid"))
        } else {
            num(&doc, "outstanding_amount")
        };
        (grand_total, outstanding)
    };

    let mode_of_payment = text(&doc, "mode_of_payment").to_string();
    let Some((bank, bank_currency)) =
        bank_cash_account(ctx, &company, &mode_of_payment, bank_account.unwrap_or_default())?
    else {
        return throw("Please set a default Cash or Bank account in Company or Mode of Payment");
    };
    // `set_paid_amount_and_received_amount` dan `set_exchange_rate(ref_doc)`
    let conversion = match num(&doc, "conversion_rate") {
        r if r != 0.0 => r,
        _ => 1.0,
    };
    let rate_of = |currency: &str| {
        if currency == company_currency {
            1.0
        } else if currency == text(&doc, "currency") {
            conversion
        } else {
            0.0
        }
    };
    let (party_rate, bank_rate) = (rate_of(&party_currency), rate_of(&bank_currency));
    let other = if bank_currency == party_currency {
        outstanding.abs()
    } else if bank_currency == company_currency {
        money.flt(outstanding.abs() * conversion)
    } else {
        money.flt(outstanding.abs() / conversion)
    };
    let ((from_currency, from_rate, paid), (to_currency, to_rate, received)) = if receive {
        (
            (party_currency.clone(), party_rate, outstanding.abs()),
            (bank_currency.clone(), bank_rate, other),
        )
    } else {
        (
            (bank_currency.clone(), bank_rate, other),
            (party_currency.clone(), party_rate, outstanding.abs()),
        )
    };

    let today = ctx.now().date().to_string();
    let blocked = dt == "Purchase Invoice"
        && flag(&doc, "on_hold")
        && (text(&doc, "release_date").is_empty() || text(&doc, "release_date") > today.as_str());
    let mut references = Vec::new();
    if !blocked {
        let template = text(&doc, "payment_terms_template").to_string();
        let by_term = !template.is_empty()
            && flag(
                &row_of(ctx, "Payment Terms Template", &template)?,
                "allocate_payment_based_on_payment_terms",
            );
        let line = |allocated: f64| {
            json!({
                "reference_doctype": dt, "reference_name": dn, "bill_no": doc.get("bill_no"),
                "due_date": doc.get("due_date"), "total_amount": number(grand_total),
                "outstanding_amount": number(outstanding), "allocated_amount": number(allocated),
            })
        };
        if by_term {
            let rate = num(&doc, "conversion_rate");
            let mut remaining = outstanding;
            for term in child_rows(ctx, "Payment Schedule", dn, "payment_schedule")? {
                let mut due = num(&term, "outstanding");
                if in_company && rate != 0.0 {
                    due = money.flt(due * rate);
                }
                if due == 0.0 {
                    continue;
                }
                let allocated = if due > 0.0 {
                    due.min(remaining)
                } else {
                    due.max(remaining)
                };
                remaining = money.flt(remaining - allocated);
                let mut reference = line(allocated);
                reference["payment_term"] = term.get("payment_term").cloned().unwrap_or(Value::Null);
                reference["payment_term_outstanding"] = number(due);
                references.push(reference);
            }
        } else {
            references.push(line(outstanding));
        }
    }

    let (paid_from, paid_to) = if receive {
        (party_account.clone(), bank.clone())
    } else {
        (bank.clone(), party_account.clone())
    };
    let company_bank = bank_account_where(
        ctx,
        &[
            ("is_company_account", Value::from(1)),
            ("is_default", Value::from(1)),
            ("company", Value::from(company.as_str())),
        ],
    )?;
    let entry = json!({
        "naming_series": "ACC-PAY-.YYYY.-", "payment_type": if receive { "Receive" } else { "Pay" },
        "company": company, "cost_center": doc.get("cost_center"), "posting_date": today,
        "reference_date": today, "mode_of_payment": Some(mode_of_payment).filter(|m| !m.is_empty()),
        "party_type": party_type, "party": party, "contact_person": doc.get("contact_person"),
        "paid_from": paid_from, "paid_to": paid_to, "paid_from_account_currency": from_currency,
        "paid_to_account_currency": to_currency, "paid_amount": number(paid),
        "received_amount": number(received), "source_exchange_rate": number(from_rate),
        "target_exchange_rate": number(to_rate), "letter_head": doc.get("letter_head"),
        "project": doc.get("project"), "bank_account": company_bank,
        "party_bank_account": party_bank_account(ctx, party_type, &party)?, "references": references,
    });
    Ok(serde_json::from_value(entry)?)
}

pub fn register(reg: &mut Registry) {
    reg.whitelist(
        "erpnext.accounts.doctype.payment_entry.payment_entry.get_payment_entry",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, PaymentEntry::DOCTYPE, Perm::Create, "")?;
            let arg = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").to_string();
            let amount = args
                .get("party_amount")
                .map(|v| crate::common::float(frappe_core::num::flt(v)));
            let bank = arg("bank_account");
            let bank = Some(bank.as_str()).filter(|b| !b.is_empty());
            let entry = get_payment_entry(ctx, &arg("dt"), &arg("dn"), amount, bank)?;
            Ok(serde_json::to_value(entry)?)
        }),
    );
}
