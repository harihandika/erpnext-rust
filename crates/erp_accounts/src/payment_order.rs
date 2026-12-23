//! Payment Order (ACC-05-019, tipe Payment Entry) dan mapper `make_payment_order` dari Payment Entry
//! (ACC-06-004). Port `accounts/doctype/payment_order/payment_order.py`.
//!
//! Belum: tipe Payment Request (menunggu controller Payment Request, ACC-05-020) dan pembuatan Payment Entry dari
//! order.

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Perm, Registry, Result};

use crate::common::{flag, require, row_of, s, set, text, throw};
use crate::{PaymentEntry, PaymentOrder};

impl PaymentOrder {
    fn validate_reference_types(&self) -> Result<()> {
        if set(&self.payment_order_type).is_none() {
            return Ok(());
        }
        for (i, row) in self.references.iter().enumerate() {
            if s(&row.reference_doctype) != PaymentEntry::DOCTYPE || set(&row.payment_request).is_some() {
                return throw(format!(
                    "Row #{}: Only Payment Entry references are allowed in this Payment Order.",
                    i + 1
                ));
            }
        }
        Ok(())
    }

    fn validate_company_bank_account(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(name) = set(&self.company_bank_account).map(str::to_string) else {
            return Ok(());
        };
        let bank_account = row_of(ctx, "Bank Account", &name)?;
        if bank_account.is_empty() || flag(&bank_account, "disabled") {
            return throw(format!("Bank Account {name} is missing or disabled"));
        }
        let company = s(&self.company).to_string();
        if !flag(&bank_account, "is_company_account") || text(&bank_account, "company") != company {
            return throw(format!(
                "Bank Account {name} must be a company account belonging to {company}"
            ));
        }
        self.company_bank = Some(text(&bank_account, "bank").to_string()).filter(|v| !v.is_empty());
        self.account = Some(text(&bank_account, "account").to_string()).filter(|v| !v.is_empty());
        Ok(())
    }

    fn reference_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .references
            .iter()
            .filter_map(|r| set(&r.reference_name).map(str::to_string))
            .collect();
        names.sort();
        names.dedup();
        names
    }

    fn validate_references(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if set(&self.payment_order_type).is_none() {
            return Ok(());
        }
        let submitting = self.base.docstatus == frappe_core::meta::DocStatus::Submitted;
        for (i, row) in self.references.iter().enumerate() {
            let Some(name) = set(&row.reference_name) else {
                continue;
            };
            let idx = i + 1;
            if submitting {
                // kunci baris: dua order tidak memesan pembayaran yang sama
                store::lock(ctx.store, PaymentEntry::DOCTYPE, name)?;
            }
            let reference = row_of(ctx, PaymentEntry::DOCTYPE, name)?;
            if reference
                .get("docstatus")
                .map_or(0, |v| frappe_core::num::cint(v, 0))
                != 1
            {
                return throw(format!("Row #{idx}: Payment Entry {name} must be submitted"));
            }
            let company = text(&reference, "company");
            if !company.is_empty() && company != s(&self.company) {
                return throw(format!(
                    "Row #{idx}: Payment Entry {name} belongs to Company {company}, not {}",
                    s(&self.company)
                ));
            }
            if text(&reference, "status") == "Paid" {
                return throw(format!("Row #{idx}: Payment Entry {name} is already paid"));
            }
            if submitting && text(&reference, "payment_order_status") == "Payment Ordered" {
                return throw(format!(
                    "Row #{idx}: Payment Entry {name} is already in another Payment Order"
                ));
            }
        }
        Ok(())
    }

    fn validate_not_in_other_orders(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for name in self.reference_names() {
            let filters = [("reference_name", Value::from(name.as_str()))];
            for line in ctx.store.find("Payment Order Reference", &filters)? {
                let parent = text(&line, "parent").to_string();
                if parent == self.base.name {
                    continue;
                }
                let order = row_of(ctx, PaymentOrder::DOCTYPE, &parent)?;
                if order.get("docstatus").map_or(0, |v| frappe_core::num::cint(v, 0)) == 1
                    && text(&order, "payment_order_type") == s(&self.payment_order_type)
                {
                    return throw(format!(
                        "Payment Entry {name} is already in Payment Order {parent}"
                    ));
                }
            }
        }
        Ok(())
    }

    fn set_status(&mut self, ctx: &mut Ctx<'_>, status: &str, reference_status: &str) -> Result<()> {
        for name in self.reference_names() {
            let values = [("payment_order_status", Value::from(reference_status))];
            store::set_value(ctx.store, PaymentEntry::DOCTYPE, &name, &values)?;
        }
        self.status = Some(status.into());
        let values = [("status", Value::from(status))];
        store::set_value(ctx.store, Self::DOCTYPE, &self.base.name, &values)
    }
}

impl Controller for PaymentOrder {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if s(&self.payment_order_type) == "Payment Request" {
            return throw("Payment Order for Payment Request is not supported yet");
        }
        self.validate_reference_types()?;
        self.validate_company_bank_account(ctx)?;
        self.validate_references(ctx)?;
        self.validate_not_in_other_orders(ctx)
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // order dari Payment Entry yang sudah tersubmit langsung selesai
        self.set_status(ctx, "Completed", "Payment Ordered")
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.set_status(ctx, "Cancelled", "Initiated")
    }
}

/// `make_payment_order` Payment Entry: order baru (atau tambahan baris pada `target`).
pub fn make_payment_order(ctx: &mut Ctx<'_>, source: &str, target: Option<Value>) -> Result<Value> {
    let payment: PaymentEntry = document::get(ctx, source)?;
    if payment.base.docstatus != frappe_core::meta::DocStatus::Submitted {
        return throw("Cannot map because following condition fails: docstatus=1");
    }
    let mut order = target.unwrap_or_else(|| json!({"doctype": PaymentOrder::DOCTYPE, "docstatus": 0}));
    if !order.is_object() {
        return throw("target_doc must be a document");
    }
    order["payment_order_type"] = Value::from(PaymentEntry::DOCTYPE);
    if order
        .get("company")
        .and_then(Value::as_str)
        .unwrap_or("")
        .is_empty()
    {
        order["company"] = Value::from(s(&payment.company));
    }
    let line = json!({
        "reference_doctype": PaymentEntry::DOCTYPE, "reference_name": source,
        "bank_account": payment.party_bank_account, "amount": serde_json::to_value(payment.paid_amount)?,
        "account": payment.paid_to, "supplier": payment.party, "mode_of_payment": payment.mode_of_payment,
    });
    match order.get_mut("references").and_then(Value::as_array_mut) {
        Some(lines) => lines.push(line),
        None => order["references"] = Value::Array(vec![line]),
    }
    Ok(order)
}

pub fn register(reg: &mut Registry) {
    reg.whitelist(
        "erpnext.accounts.doctype.payment_entry.payment_entry.make_payment_order",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let arg = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").to_string();
            let source = arg("source_name");
            require(ctx, PaymentEntry::DOCTYPE, Perm::Read, &source)?;
            require(ctx, PaymentOrder::DOCTYPE, Perm::Create, "")?;
            let target = match args.get("target_doc") {
                Some(Value::String(text)) if !text.is_empty() => Some(serde_json::from_str(text)?),
                Some(value @ Value::Object(_)) => Some(value.clone()),
                _ => None,
            };
            make_payment_order(ctx, &source, target)
        })
        .methods(&["POST"]),
    );
}
