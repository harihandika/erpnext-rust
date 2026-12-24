//! Payment Order (ACC-05-019): tipe Payment Entry dan Payment Request, mapper `make_payment_order`
//! (ACC-06-004, 06-005) dan pembuatan Payment Entry dari order. Port `payment_order.py`.
//!
//! Belum: pemecahan alokasi per termin pembayaran saat membuat Payment Entry, dan pembayaran beda mata uang.

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Perm, Registry, Result};

use erp_transactions::party::find_party_account;

use crate::common::{flag, float, json as number, require, row_of, s, set, text, throw};
use crate::{PaymentEntry, PaymentOrder, PaymentRequest};

const ORDER_REFERENCE: &str = "Payment Order Reference";

fn int(row: &Row, key: &str) -> i64 {
    row.get(key).map_or(0, |v| frappe_core::num::cint(v, 0))
}

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

impl PaymentOrder {
    fn validate_reference_types(&self) -> Result<()> {
        if set(&self.payment_order_type).is_none() {
            return Ok(());
        }
        for (i, row) in self.references.iter().enumerate() {
            let allowed = if self.for_requests() {
                set(&row.payment_request).is_some()
            } else {
                s(&row.reference_doctype) == PaymentEntry::DOCTYPE && set(&row.payment_request).is_none()
            };
            if !allowed {
                return throw(format!(
                    "Row #{}: Only {} references are allowed in this Payment Order.",
                    i + 1,
                    s(&self.payment_order_type)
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

    fn for_requests(&self) -> bool {
        s(&self.payment_order_type) == PaymentRequest::DOCTYPE
    }

    fn reference_field(&self) -> &'static str {
        if self.for_requests() {
            "payment_request"
        } else {
            "reference_name"
        }
    }

    fn target(&self) -> &'static str {
        if self.for_requests() {
            PaymentRequest::DOCTYPE
        } else {
            PaymentEntry::DOCTYPE
        }
    }

    fn reference_names(&self) -> Vec<String> {
        let requests = self.for_requests();
        let mut names: Vec<String> = self
            .references
            .iter()
            .filter_map(|r| {
                let value = if requests {
                    &r.payment_request
                } else {
                    &r.reference_name
                };
                set(value).map(str::to_string)
            })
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
        let (target, requests) = (self.target(), self.for_requests());
        let order_status = if requests {
            "status"
        } else {
            "payment_order_status"
        };
        for (i, row) in self.references.iter().enumerate() {
            let value = if requests {
                &row.payment_request
            } else {
                &row.reference_name
            };
            let Some(name) = set(value) else {
                continue;
            };
            let idx = i + 1;
            if submitting {
                // kunci baris: dua order tidak memesan pembayaran yang sama
                store::lock(ctx.store, target, name)?;
            }
            let reference = row_of(ctx, target, name)?;
            if int(&reference, "docstatus") != 1 {
                return throw(format!("Row #{idx}: {target} {name} must be submitted"));
            }
            let company = text(&reference, "company");
            if !company.is_empty() && company != s(&self.company) {
                return throw(format!(
                    "Row #{idx}: {target} {name} belongs to Company {company}, not {}",
                    s(&self.company)
                ));
            }
            if text(&reference, "status") == "Paid" {
                return throw(format!("Row #{idx}: {target} {name} is already paid"));
            }
            if submitting && text(&reference, order_status) == "Payment Ordered" {
                return throw(format!(
                    "Row #{idx}: {target} {name} is already in another Payment Order"
                ));
            }
        }
        Ok(())
    }

    fn validate_not_in_other_orders(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for name in self.reference_names() {
            let filters = [(self.reference_field(), Value::from(name.as_str()))];
            for line in ctx.store.find(ORDER_REFERENCE, &filters)? {
                let parent = text(&line, "parent").to_string();
                if parent == self.base.name {
                    continue;
                }
                let order = row_of(ctx, PaymentOrder::DOCTYPE, &parent)?;
                if int(&order, "docstatus") == 1
                    && text(&order, "payment_order_type") == s(&self.payment_order_type)
                {
                    return throw(format!(
                        "{} {name} is already in Payment Order {parent}",
                        self.target()
                    ));
                }
            }
        }
        Ok(())
    }

    fn set_status(&mut self, ctx: &mut Ctx<'_>, status: &str) -> Result<()> {
        self.status = Some(status.into());
        let values = [("status", Value::from(status))];
        store::set_value(ctx.store, Self::DOCTYPE, &self.base.name, &values)
    }

    fn mark_payments(&self, ctx: &mut Ctx<'_>, value: &str) -> Result<()> {
        for name in self.reference_names() {
            let values = [("payment_order_status", Value::from(value))];
            store::set_value(ctx.store, PaymentEntry::DOCTYPE, &name, &values)?;
        }
        Ok(())
    }
}

/// `get_payment_order_status` untuk order bertipe Payment Request.
fn request_order_status(ctx: &mut Ctx<'_>, order: &str) -> Result<&'static str> {
    let rows = ctx
        .store
        .find(ORDER_REFERENCE, &[("parent", Value::from(order))])?;
    let mut paid = Vec::new();
    let mut partial = false;
    for row in &rows {
        let request = row_of(ctx, PaymentRequest::DOCTYPE, text(row, "payment_request"))?;
        let status = text(&request, "status");
        partial |= status == "Partially Paid";
        let voucher = text(row, "payment_reference");
        let mut submitted = false;
        if !voucher.is_empty() {
            for doctype in ["Payment Entry", "Journal Entry"] {
                submitted |= int(&row_of(ctx, doctype, voucher)?, "docstatus") == 1;
            }
        }
        paid.push(matches!(status, "Paid" | "Cancelled") || (status == "Payment Ordered" && submitted));
    }
    Ok(if paid.iter().all(|p| *p) {
        "Completed"
    } else if paid.iter().any(|p| *p) || partial {
        "Partially Paid"
    } else {
        "Pending"
    })
}

/// `update_payment_orders_of_requests`: status order mengikuti pembayaran request-nya.
pub(crate) fn update_orders_of_requests(ctx: &mut Ctx<'_>, requests: &[String]) -> Result<()> {
    if requests.is_empty() || !ctx.registry.has(ORDER_REFERENCE) {
        return Ok(());
    }
    let mut orders: Vec<String> = Vec::new();
    for request in requests {
        let filters = [("payment_request", Value::from(request.as_str()))];
        for line in ctx.store.find(ORDER_REFERENCE, &filters)? {
            let parent = text(&line, "parent").to_string();
            if !orders.contains(&parent) {
                orders.push(parent);
            }
        }
    }
    for order in orders {
        let row = row_of(ctx, PaymentOrder::DOCTYPE, &order)?;
        if int(&row, "docstatus") == 1 && text(&row, "payment_order_type") == PaymentRequest::DOCTYPE {
            let status = request_order_status(ctx, &order)?;
            let values = [("status", Value::from(status))];
            store::set_value(ctx.store, PaymentOrder::DOCTYPE, &order, &values)?;
        }
    }
    Ok(())
}

/// `clear_payment_reference`: baris order yang dibayar voucher ini bisa dibayar lagi.
pub(crate) fn clear_payment_reference(ctx: &mut Ctx<'_>, voucher: &str) -> Result<()> {
    if !ctx.registry.has(ORDER_REFERENCE) {
        return Ok(());
    }
    let filters = [("payment_reference", Value::from(voucher))];
    for line in ctx.store.find(ORDER_REFERENCE, &filters)? {
        let values = [("payment_reference", Value::Null)];
        store::set_value(ctx.store, ORDER_REFERENCE, text(&line, "name"), &values)?;
    }
    Ok(())
}

impl Controller for PaymentOrder {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.validate_reference_types()?;
        self.validate_company_bank_account(ctx)?;
        self.validate_references(ctx)?;
        self.validate_not_in_other_orders(ctx)
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.for_requests() {
            for name in self.reference_names() {
                let values = [("status", Value::from("Payment Ordered"))];
                store::set_value(ctx.store, PaymentRequest::DOCTYPE, &name, &values)?;
            }
            let status = request_order_status(ctx, &self.base.name)?;
            return self.set_status(ctx, status);
        }
        // order dari Payment Entry yang sudah tersubmit langsung selesai
        self.mark_payments(ctx, "Payment Ordered")?;
        self.set_status(ctx, "Completed")
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.for_requests() {
            for name in self.reference_names() {
                crate::payment_request::reset_status(ctx, &name)?;
            }
        } else {
            self.mark_payments(ctx, "Initiated")?;
        }
        self.set_status(ctx, "Cancelled")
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

/// `make_payment_order` Payment Request: order baru (atau tambahan baris pada `target`).
pub fn order_from_request(ctx: &mut Ctx<'_>, source: &str, target: Option<Value>) -> Result<Value> {
    let request = row_of(ctx, PaymentRequest::DOCTYPE, source)?;
    let mut order = target.unwrap_or_else(|| json!({"doctype": PaymentOrder::DOCTYPE, "docstatus": 0}));
    if !order.is_object() {
        return throw("target_doc must be a document");
    }
    order["payment_order_type"] = Value::from(PaymentRequest::DOCTYPE);
    if order
        .get("company")
        .and_then(Value::as_str)
        .unwrap_or("")
        .is_empty()
    {
        order["company"] = Value::from(text(&request, "company"));
    }
    // supplier dibayar dalam mata uang akun pihak
    let mut line = json!({"payment_request": source, "amount": number(num(&request, "outstanding_amount"))});
    for (to, from) in [
        ("reference_doctype", "reference_doctype"),
        ("reference_name", "reference_name"),
        ("supplier", "party"),
        ("mode_of_payment", "mode_of_payment"),
        ("bank_account", "bank_account"),
        ("account", "account"),
    ] {
        line[to] = request.get(from).cloned().unwrap_or(Value::Null);
    }
    match order.get_mut("references").and_then(Value::as_array_mut) {
        Some(lines) => lines.push(line),
        None => order["references"] = Value::Array(vec![line]),
    }
    Ok(order)
}

/// `make_payment_records`: satu draft Payment Entry yang membayar request supplier di order.
pub fn make_payment_records(
    ctx: &mut Ctx<'_>,
    name: &str,
    supplier: &str,
    mode_of_payment: Option<&str>,
) -> Result<String> {
    require(ctx, PaymentOrder::DOCTYPE, Perm::Read, name)?;
    let order: PaymentOrder = document::get(ctx, name)?;
    let mut lines = Vec::new();
    let mut total = 0.0;
    let mut bank_accounts: Vec<String> = Vec::new();
    for row in &order.references {
        if s(&row.supplier) != supplier || mode_of_payment.is_some_and(|m| s(&row.mode_of_payment) != m) {
            continue;
        }
        let Some(request) = set(&row.payment_request) else {
            continue;
        };
        // dikunci: dua pengguna tidak membayar request yang sama
        store::lock(ctx.store, PaymentRequest::DOCTYPE, request)?;
        let found = row_of(ctx, PaymentRequest::DOCTYPE, request)?;
        let owing = num(&found, "outstanding_amount");
        if matches!(text(&found, "status"), "Paid" | "Cancelled") || owing <= 0.0 {
            continue;
        }
        let filters = [
            ("payment_request", Value::from(request)),
            ("docstatus", Value::from(0)),
        ];
        if !ctx.store.find("Payment Entry Reference", &filters)?.is_empty() {
            continue;
        }
        total += owing;
        bank_accounts.push(s(&row.bank_account).to_string());
        lines.push((
            row.base.name.clone(),
            json!({"reference_doctype": row.reference_doctype, "reference_name": row.reference_name,
                "allocated_amount": number(owing), "payment_request": request}),
        ));
    }
    if lines.is_empty() {
        return throw(format!("Payments are already created for Supplier {supplier}"));
    }
    bank_accounts.dedup();
    let company = s(&order.company).to_string();
    let Some(paid_to) = find_party_account(ctx, "Supplier", supplier, &company)? else {
        return throw(format!("No payable account found for Supplier {supplier}"));
    };
    let currency_of = |ctx: &mut Ctx<'_>, account: &str| -> Result<String> {
        Ok(text(&row_of(ctx, "Account", account)?, "account_currency").to_string())
    };
    if currency_of(ctx, s(&order.account))? != currency_of(ctx, &paid_to)? {
        return throw("Paying a Payment Order in another currency is not supported yet");
    }
    let today = ctx.now().date();
    let (rows, references): (Vec<String>, Vec<Value>) = lines.into_iter().unzip();
    let mut payment: PaymentEntry = serde_json::from_value(json!({
        "naming_series": "ACC-PAY-.YYYY.-", "payment_type": "Pay", "company": company,
        "posting_date": today, "mode_of_payment": mode_of_payment, "party_type": "Supplier",
        "party": supplier, "paid_from": order.account, "paid_to": paid_to,
        "bank_account": order.company_bank_account,
        "party_bank_account": if bank_accounts.len() == 1 { bank_accounts.pop() } else { None },
        "payment_order": name, "payment_order_status": "Payment Ordered",
        // pembayaran bank butuh rujukan: order adalah instruksi ke bank
        "reference_no": name, "reference_date": today,
        "paid_amount": number(total), "received_amount": number(total), "references": references,
    }))?;
    document::insert(ctx, &mut payment)?;
    for row in rows {
        let values = [("payment_reference", Value::from(payment.base.name.as_str()))];
        store::set_value(ctx.store, ORDER_REFERENCE, &row, &values)?;
    }
    Ok(payment.base.name)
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
    reg.whitelist(
        "erpnext.accounts.doctype.payment_request.payment_request.make_payment_order",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let source = text(&args, "source_name").to_string();
            require(ctx, PaymentRequest::DOCTYPE, Perm::Read, &source)?;
            require(ctx, PaymentOrder::DOCTYPE, Perm::Create, "")?;
            let target = match args.get("target_doc") {
                Some(Value::String(text)) if !text.is_empty() => Some(serde_json::from_str(text)?),
                Some(value @ Value::Object(_)) => Some(value.clone()),
                _ => None,
            };
            order_from_request(ctx, &source, target)
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        "erpnext.accounts.doctype.payment_order.payment_order.make_payment_records",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let mode = Some(text(&args, "mode_of_payment")).filter(|m| !m.is_empty());
            make_payment_records(ctx, text(&args, "name"), text(&args, "supplier"), mode)?;
            Ok(Value::Null)
        })
        .methods(&["POST"]),
    );
}
