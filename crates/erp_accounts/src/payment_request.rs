//! Payment Request (ACC-05-020). Port inti `accounts/doctype/payment_request/payment_request.py`: validasi,
//! status dan `outstanding_amount` yang mengikuti Payment Entry, `make_payment_request`, dan pembuatan Payment
//! Entry dari request.
//!
//! Belum: payment gateway (app `payments`), email, portal, jadwal pembayaran terpilih (`schedules`), loyalty
//! points, Payment Order, dan `advance_payment_status` order.

use erp_transactions::party::find_party_account;
use frappe_core::document::{self, Controller};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::method::Method;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Perm, Registry, Result, single};

use crate::common::{Money, decimal, flag, float, json as number, require, row_of, s, set, text, throw};
use crate::payment_mapper::{
    child_rows, default_company_bank_account, get_payment_entry, party_bank_account,
};
use crate::{PaymentEntry, PaymentRequest};

const ALLOWED: [&str; 6] = [
    "Sales Order",
    "Purchase Order",
    "Sales Invoice",
    "Purchase Invoice",
    "POS Invoice",
    "Fees",
];

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

fn request_type(reference_doctype: &str) -> &'static str {
    if matches!(reference_doctype, "Purchase Order" | "Purchase Invoice") {
        "Outward"
    } else {
        "Inward"
    }
}

fn is_order(doctype: &str) -> bool {
    matches!(doctype, "Sales Order" | "Purchase Order")
}

fn submitted(row: &Row) -> bool {
    row.get("docstatus")
        .is_some_and(|v| frappe_core::num::cint(v, 0) == 1)
}

/// Mata uang akun pihak dokumen rujukan; kosong dianggap sama dengan mata uang dokumen.
fn party_currency(doc: &Row) -> &str {
    let currency = text(doc, "party_account_currency");
    if currency.is_empty() {
        text(doc, "currency")
    } else {
        currency
    }
}

/// `get_amount`: yang masih bisa diminta, dalam mata uang dokumen.
fn amount_due(ctx: &Ctx<'_>, doctype: &str, doc: &Row) -> f64 {
    let rate = num(doc, "conversion_rate");
    let same = party_currency(doc) == text(doc, "currency") || rate == 0.0;
    let total = match doctype {
        "Sales Order" | "Purchase Order" => {
            let advance = num(doc, "advance_paid");
            let rounded = num(doc, "rounded_total");
            let grand = if rounded == 0.0 {
                num(doc, "grand_total")
            } else {
                rounded
            };
            grand - if same { advance } else { advance / rate }
        }
        "Sales Invoice" | "Purchase Invoice" => {
            let outstanding = num(doc, "outstanding_amount");
            if same { outstanding } else { outstanding / rate }
        }
        _ => 0.0,
    };
    if total > 0.0 {
        Money::of(ctx).flt(total)
    } else {
        0.0
    }
}

/// Request tersubmit atas sebuah dokumen.
fn submitted_requests(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Vec<Row>> {
    let filters = [
        ("reference_doctype", Value::from(doctype)),
        ("reference_name", Value::from(name)),
        ("docstatus", Value::from(1)),
    ];
    ctx.store.find(PaymentRequest::DOCTYPE, &filters)
}

/// `get_existing_payment_request_amount`.
fn requested_amount(ctx: &mut Ctx<'_>, doctype: &str, name: &str, doc: &Row) -> Result<f64> {
    let requests = submitted_requests(ctx, doctype, name)?;
    let mut total: f64 = requests.iter().map(|r| num(r, "outstanding_amount")).sum();
    if is_order(doctype) {
        // `get_requested_amount_paid_on_invoices`: advance_paid order tidak memuatnya
        for request in &requests {
            let filters = [("payment_request", Value::from(text(request, "name")))];
            for line in ctx.store.find("Payment Entry Reference", &filters)? {
                if text(&line, "reference_doctype") == doctype || text(&line, "advance_voucher_no") == name {
                    continue;
                }
                if submitted(&row_of(ctx, PaymentEntry::DOCTYPE, text(&line, "parent"))?) {
                    total += num(&line, "allocated_amount");
                }
            }
        }
    }
    let rate = num(doc, "conversion_rate");
    if text(doc, "currency") != party_currency(doc) && rate != 0.0 {
        total /= rate;
    }
    Ok(total)
}

/// `get_requested_amount_in_party_account_currency`.
fn total_requested(
    ctx: &mut Ctx<'_>,
    (currency, party_currency, company): (&str, &str, &str),
    (doctype, name): (&str, &str),
    grand_total: f64,
) -> Result<f64> {
    if currency != party_currency
        && party_currency == text(&row_of(ctx, "Company", company)?, "default_currency")
        && !doctype.is_empty()
        && !name.is_empty()
    {
        let doc = row_of(ctx, doctype, name)?;
        let pick = |rounded: &str, grand: &str| {
            let value = num(&doc, rounded);
            if value == 0.0 { num(&doc, grand) } else { value }
        };
        let total = pick("rounded_total", "grand_total");
        if total != 0.0 {
            let base = pick("base_rounded_total", "base_grand_total");
            return Ok(Money::of(ctx).flt(grand_total / total * base));
        }
    }
    Ok(grand_total)
}

/// `get_payment_request_status`.
fn status_of(kind: &str, outstanding: f64, total: f64) -> &'static str {
    if total > 0.0 && outstanding >= total {
        if kind == "Outward" {
            "Initiated"
        } else {
            "Requested"
        }
    } else if outstanding <= 0.0 {
        "Paid"
    } else {
        "Partially Paid"
    }
}

impl PaymentRequest {
    fn validate_party(&self, ctx: &mut Ctx<'_>, doc: &Row) -> Result<()> {
        let Some(party_type) = set(&self.party_type) else {
            return Ok(());
        };
        let (doctype, name) = (s(&self.reference_doctype), s(&self.reference_name));
        let field = party_type.to_lowercase().replace(' ', "_");
        if !ctx.doctype(doctype)?.fields.iter().any(|f| f.fieldname == field) {
            return throw(format!(
                "Party Type {party_type} is not valid for {doctype} {name}"
            ));
        }
        if let Some(party) = set(&self.party) {
            if party != text(doc, &field) {
                return throw(format!(
                    "{party_type} {party} is not the {party_type} of {doctype} {name}"
                ));
            }
        }
        Ok(())
    }

    fn validate_bank_account(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(name) = set(&self.bank_account) else {
            return Ok(());
        };
        let account = row_of(ctx, "Bank Account", name)?;
        if account.is_empty() || flag(&account, "disabled") {
            return throw(format!("Bank Account {name} is missing or disabled"));
        }
        if s(&self.payment_request_type) == "Inward" {
            if !flag(&account, "is_company_account") || text(&account, "company") != s(&self.company) {
                return throw(format!(
                    "Bank Account {name} is not a bank account of Company {}",
                    s(&self.company)
                ));
            }
        } else if flag(&account, "is_company_account")
            || set(&self.party).is_none()
            || text(&account, "party_type") != s(&self.party_type)
            || text(&account, "party") != s(&self.party)
        {
            return throw(format!(
                "Bank Account {name} is not a bank account of {} {}",
                s(&self.party_type),
                s(&self.party)
            ));
        }
        Ok(())
    }

    fn validate_amount(&self, ctx: &mut Ctx<'_>, doc: &Row) -> Result<()> {
        if self.grand_total.is_zero() {
            return throw("Amount cannot be zero");
        }
        if text(doc, "order_type") == "Shopping Cart" {
            return Ok(());
        }
        let (doctype, name) = (s(&self.reference_doctype), s(&self.reference_name));
        let due = amount_due(ctx, doctype, doc);
        if due == 0.0 {
            return throw("Payment Entry is already created");
        }
        let existing = requested_amount(ctx, doctype, name, doc)?;
        let money = Money::of(ctx);
        if money.flt(existing + money.flt(float(self.grand_total))) > due {
            return throw(format!(
                "Total Payment Request amount cannot be greater than {doctype} amount"
            ));
        }
        Ok(())
    }

    /// `create_payment_entry(submit=False)`: draft Payment Entry untuk sisa request ini.
    pub fn payment_entry(&self, ctx: &mut Ctx<'_>) -> Result<PaymentEntry> {
        let (doctype, name) = (s(&self.reference_doctype), s(&self.reference_name));
        let inward = s(&self.payment_request_type) == "Inward";
        // request masuk dibayarkan ke rekening yang disebutnya
        let into = match set(&self.bank_account).filter(|_| inward) {
            Some(bank) => Some(text(&row_of(ctx, "Bank Account", bank)?, "account").to_string()),
            None => None,
        }
        .filter(|a| !a.is_empty());
        let mut entry = get_payment_entry(
            ctx,
            doctype,
            name,
            Some(float(self.outstanding_amount)),
            into.as_deref(),
        )?;
        if into.is_some() {
            entry.bank_account.clone_from(&self.bank_account);
        } else if !inward && set(&self.bank_account).is_some() {
            entry.party_bank_account.clone_from(&self.bank_account);
        }
        // `_allocate_payment_request_to_pe_references`
        let mut left = self.outstanding_amount;
        let mut index = 0;
        while index < entry.references.len() && !left.is_zero() {
            let row = &mut entry.references[index];
            row.payment_request = Some(self.base.name.clone());
            if row.allocated_amount <= left {
                left -= row.allocated_amount;
                index += 1;
            } else {
                let mut rest = row.clone();
                rest.payment_request = None;
                rest.allocated_amount = row.allocated_amount - left;
                row.allocated_amount = left;
                entry.references.insert(index + 1, rest);
                break;
            }
        }
        if let Some(mode) = set(&self.mode_of_payment) {
            entry.mode_of_payment = Some(mode.to_string());
        }
        entry.reference_no = Some(self.base.name.clone());
        entry.reference_date = Some(ctx.now().date());
        entry.remarks = Some(format!(
            "Payment Entry against {doctype} {name} via Payment Request {}",
            self.base.name
        ));
        entry.cost_center.clone_from(&self.cost_center);
        entry.project.clone_from(&self.project);
        Ok(entry)
    }
}

impl Controller for PaymentRequest {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if let Some(mode) = set(&self.mode_of_payment) {
            let row = row_of(ctx, "Mode of Payment", mode)?;
            if !row.is_empty() && !flag(&row, "enabled") {
                return throw(format!("Mode of Payment {mode} is disabled."));
            }
        }
        if document::previous(ctx, &*self)?.is_none() {
            self.status = Some("Draft".into());
        }
        let (Some(doctype), Some(name)) = (
            set(&self.reference_doctype).map(str::to_string),
            set(&self.reference_name).map(str::to_string),
        ) else {
            return throw("To create a Payment Request reference document is required");
        };
        if !ALLOWED.contains(&doctype.as_str()) || !ctx.registry.has(&doctype) {
            return throw(format!("Payment Requests cannot be created against: {doctype}"));
        }
        self.payment_request_type = Some(request_type(&doctype).into());
        let doc = row_of(ctx, &doctype, &name)?;
        if doc.is_empty() {
            return throw(format!("{doctype} {name} not found"));
        }
        require(ctx, &doctype, Perm::Read, &name)?;
        if s(&self.company) != text(&doc, "company") {
            return throw(format!(
                "Company {} does not match the company {} of {doctype} {name}",
                s(&self.company),
                text(&doc, "company")
            ));
        }
        self.validate_party(ctx, &doc)?;
        // request tersubmit meminta pelanggan membayar, jadi harus menyebut tujuannya
        if self.base.docstatus == DocStatus::Submitted
            && s(&self.payment_request_type) == "Inward"
            && set(&self.bank_account).is_none()
        {
            return throw("Select the company Bank Account the customer pays into.");
        }
        self.validate_bank_account(ctx)?;
        if !self.payment_reference.is_empty() {
            let money = Money::of(ctx);
            let expected: f64 = self.payment_reference.iter().map(|r| float(r.amount)).sum();
            if money.flt(expected) != float(self.grand_total) {
                return throw("Grand Total must match sum of Payment References");
            }
            let mut seen = Vec::new();
            for schedule in self
                .payment_reference
                .iter()
                .filter_map(|r| set(&r.payment_schedule))
            {
                if seen.contains(&schedule) {
                    return throw("Duplicate Payment Schedule selected");
                }
                seen.push(schedule);
            }
        }
        self.validate_amount(ctx, &doc)?;
        // hanya payment gateway yang menagih paket langganan
        self.is_a_subscription = false;
        self.subscription_plans.clear();
        Ok(())
    }

    fn before_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let total = total_requested(
            ctx,
            (
                s(&self.currency),
                s(&self.party_account_currency),
                s(&self.company),
            ),
            (s(&self.reference_doctype), s(&self.reference_name)),
            float(self.grand_total),
        )?;
        self.outstanding_amount = decimal(total);
        self.status = Some(
            if s(&self.payment_request_type) == "Outward" {
                "Initiated"
            } else {
                "Requested"
            }
            .into(),
        );
        Ok(())
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if s(&self.status) == "Paid" {
            let filters = [("reference_name", Value::from(s(&self.reference_name)))];
            for line in ctx.store.find("Payment Entry Reference", &filters)? {
                if submitted(&row_of(ctx, PaymentEntry::DOCTYPE, text(&line, "parent"))?) {
                    return throw("Payment Entry already exists");
                }
            }
        }
        self.status = Some("Cancelled".into());
        let values = [("status", Value::from("Cancelled"))];
        store::set_value(ctx.store, Self::DOCTYPE, &self.base.name, &values)
    }
}

/// Order asal sebuah invoice (`get_orders_of_invoices`).
fn billed_orders(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Vec<(String, String)>> {
    let (child, field, order) = match doctype {
        "Sales Invoice" => ("Sales Invoice Item", "sales_order", "Sales Order"),
        "Purchase Invoice" => ("Purchase Invoice Item", "purchase_order", "Purchase Order"),
        _ => return Ok(Vec::new()),
    };
    Ok(child_rows(ctx, child, name, "items")?
        .iter()
        .filter(|r| !text(r, field).is_empty())
        .map(|r| (order.to_string(), text(r, field).to_string()))
        .collect())
}

/// Status request dari sisa tagihannya (Payment Order dibatalkan).
pub(crate) fn reset_status(ctx: &mut Ctx<'_>, request: &str) -> Result<()> {
    let found = row_of(ctx, PaymentRequest::DOCTYPE, request)?;
    let money = Money::of(ctx);
    let total = total_requested(
        ctx,
        (
            text(&found, "currency"),
            text(&found, "party_account_currency"),
            text(&found, "company"),
        ),
        (text(&found, "reference_doctype"), text(&found, "reference_name")),
        num(&found, "grand_total"),
    )?;
    let status = status_of(
        text(&found, "payment_request_type"),
        money.flt(num(&found, "outstanding_amount")),
        money.flt(total),
    );
    store::set_value(
        ctx.store,
        PaymentRequest::DOCTYPE,
        request,
        &[("status", Value::from(status))],
    )
}

/// `validate_payment_request_references` dan `validate_allocated_amount_as_per_payment_request` Payment Entry.
pub(crate) fn validate_entry_requests(ctx: &mut Ctx<'_>, entry: &PaymentEntry) -> Result<()> {
    for (i, row) in entry.references.iter().enumerate() {
        let Some(request) = set(&row.payment_request) else {
            continue;
        };
        let idx = i + 1;
        let found = row_of(ctx, PaymentRequest::DOCTYPE, request)?;
        let on = (
            text(&found, "reference_doctype").to_string(),
            text(&found, "reference_name").to_string(),
        );
        let (doctype, name) = (s(&row.reference_doctype), s(&row.reference_name));
        let direct = (on.0 == doctype && on.1 == name)
            || (on.0 == s(&row.advance_voucher_type) && on.1 == s(&row.advance_voucher_no));
        if !direct && !billed_orders(ctx, doctype, name)?.contains(&on) {
            return throw(format!(
                "Row #{idx}: Payment Request {request} is not made against {doctype} {name} or an order it was billed from."
            ));
        }
        if float(row.allocated_amount) > num(&found, "outstanding_amount") {
            return throw(format!(
                "Row #{idx}: Allocated Amount cannot be greater than Outstanding Amount of Payment Request {request}"
            ));
        }
    }
    Ok(())
}

/// `update_payment_requests_as_per_pe_references`: sisa dan status request mengikuti Payment Entry.
pub(crate) fn update_entry_requests(ctx: &mut Ctx<'_>, entry: &PaymentEntry, cancel: bool) -> Result<()> {
    for row in &entry.references {
        let Some(request) = set(&row.payment_request) else {
            continue;
        };
        let found = row_of(ctx, PaymentRequest::DOCTYPE, request)?;
        let money = Money::of(ctx);
        let allocated = float(row.allocated_amount);
        let change = if cancel { allocated } else { -allocated };
        let outstanding = money.flt(num(&found, "outstanding_amount") + change);
        if !cancel && outstanding < 0.0 {
            return throw(format!(
                "The allocated amount is greater than the outstanding amount of Payment Request {request}"
            ));
        }
        let total = total_requested(
            ctx,
            (
                text(&found, "currency"),
                text(&found, "party_account_currency"),
                text(&found, "company"),
            ),
            (text(&found, "reference_doctype"), text(&found, "reference_name")),
            num(&found, "grand_total"),
        )?;
        let status = status_of(
            text(&found, "payment_request_type"),
            outstanding,
            money.flt(total),
        );
        let values = [
            ("outstanding_amount", number(outstanding)),
            ("status", Value::from(status)),
        ];
        store::set_value(ctx.store, PaymentRequest::DOCTYPE, request, &values)?;
    }
    let requests: Vec<String> = entry
        .references
        .iter()
        .filter_map(|r| set(&r.payment_request).map(str::to_string))
        .collect();
    crate::payment_order::update_orders_of_requests(ctx, &requests)
}

/// Alokasi yang dilepas (Unreconcile Payment) dikembalikan ke sisa Payment Request-nya.
pub(crate) fn restore_requests(ctx: &mut Ctx<'_>, references: &[Row]) -> Result<()> {
    for row in references {
        let request = text(row, "payment_request");
        if request.is_empty() {
            continue;
        }
        let found = row_of(ctx, PaymentRequest::DOCTYPE, request)?;
        let money = Money::of(ctx);
        let outstanding = money.flt(num(&found, "outstanding_amount") + num(row, "allocated_amount"));
        let total = total_requested(
            ctx,
            (
                text(&found, "currency"),
                text(&found, "party_account_currency"),
                text(&found, "company"),
            ),
            (text(&found, "reference_doctype"), text(&found, "reference_name")),
            num(&found, "grand_total"),
        )?;
        let status = status_of(
            text(&found, "payment_request_type"),
            outstanding,
            money.flt(total),
        );
        let values = [
            ("outstanding_amount", number(outstanding)),
            ("status", Value::from(status)),
        ];
        store::set_value(ctx.store, PaymentRequest::DOCTYPE, request, &values)?;
    }
    Ok(())
}

/// `make_payment_request` (tanpa gateway): draft yang sudah ada dipakai lagi, selain itu dibuat baru. Disimpan bila
/// Accounts Settings `create_pr_in_draft_status`, dan disubmit bila `submit_doc`.
pub fn make_payment_request(ctx: &mut Ctx<'_>, args: &Row) -> Result<PaymentRequest> {
    let arg = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let optional = |value: String| Some(value).filter(|v| !v.is_empty());
    let on = |key: &str| args.get(key).is_some_and(|v| frappe_core::num::cint(v, 0) != 0);
    let (doctype, name) = (arg("dt"), arg("dn"));
    if !ALLOWED.contains(&doctype.as_str()) || !ctx.registry.has(&doctype) {
        return throw(format!("Payment Requests cannot be created against: {doctype}"));
    }
    if !arg("schedules").is_empty() {
        return throw("Payment Schedule based Payment Requests are not supported yet");
    }
    require(ctx, PaymentRequest::DOCTYPE, Perm::Create, "")?;
    require(ctx, &doctype, Perm::Read, &name)?;
    let doc = row_of(ctx, &doctype, &name)?;
    if doc.is_empty() {
        return throw(format!("{doctype} {name} not found"));
    }
    let due = amount_due(ctx, &doctype, &doc);
    if due == 0.0 {
        return throw("Payment Entry is already created");
    }
    let existing = requested_amount(ctx, &doctype, &name, &doc)?;
    let grand_total = if existing == 0.0 {
        due
    } else {
        let left = Money::of(ctx).flt(due - existing);
        if left <= 0.0 {
            return throw("Payment Request is already created");
        }
        left
    };

    let submit = on("submit_doc");
    let draft = [
        ("reference_doctype", Value::from(doctype.as_str())),
        ("reference_name", Value::from(name.as_str())),
        ("docstatus", Value::from(0)),
    ];
    let found = ctx
        .store
        .find(PaymentRequest::DOCTYPE, &draft)?
        .first()
        .map(|r| text(r, "name").to_string());
    let mut request: PaymentRequest = match found {
        Some(found) => document::get(ctx, &found)?,
        None => {
            let company = text(&doc, "company").to_string();
            let party_type = optional(arg("party_type")).unwrap_or_else(|| {
                if request_type(&doctype) == "Outward" {
                    "Supplier".to_string()
                } else {
                    "Customer".to_string()
                }
            });
            let party_field = party_type.to_lowercase();
            let party = text(&doc, &party_field).to_string();
            let mut account_currency = text(&doc, "party_account_currency").to_string();
            if account_currency.is_empty() {
                let account = find_party_account(ctx, &party_type, &party, &company)?.unwrap_or_default();
                account_currency = text(&row_of(ctx, "Account", &account)?, "account_currency").to_string();
            }
            let bank_account = match optional(arg("bank_account")) {
                Some(named) => Some(named),
                None if request_type(&doctype) == "Outward" => party_bank_account(ctx, &party_type, &party)?,
                None => default_company_bank_account(ctx, &company, &party_type, &party)?,
            };
            let mode = optional(arg("mode_of_payment"))
                .or_else(|| optional(text(&doc, "mode_of_payment").to_string()));
            let email =
                optional(arg("recipient_id")).or_else(|| optional(text(&doc, "contact_email").to_string()));
            serde_json::from_value(json!({
                "naming_series": "ACC-PRQ-.YYYY.-", "transaction_date": ctx.now().date().to_string(),
                "payment_request_type": request_type(&doctype), "company": company,
                "currency": doc.get("currency"), "party_account_currency": account_currency,
                "grand_total": number(grand_total), "mode_of_payment": mode, "email_to": email,
                "subject": format!("Payment Request for {name}"), "reference_doctype": doctype,
                "reference_name": name, "party_type": party_type, "party": party,
                "party_name": doc.get(&format!("{party_field}_name")), "bank_account": bank_account,
                "make_sales_invoice": i32::from(doctype == "Sales Order" && on("make_sales_invoice")),
                "mute_email": i32::from(on("mute_email")), "cost_center": doc.get("cost_center"),
                "project": doc.get("project"),
            }))?
        }
    };
    let keep_draft = ctx.registry.has("Accounts Settings")
        && frappe_core::num::cint(
            &single::get_value(ctx, "Accounts Settings", "create_pr_in_draft_status")?,
            0,
        ) != 0;
    if (keep_draft || submit) && request.base.name.is_empty() {
        document::insert(ctx, &mut request)?;
    }
    if submit {
        document::submit(ctx, &mut request)?;
    }
    Ok(request)
}

pub fn register(reg: &mut Registry) {
    const PATH: &str = "erpnext.accounts.doctype.payment_request.payment_request";
    reg.whitelist(
        &format!("{PATH}.make_payment_request"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            Ok(serde_json::to_value(make_payment_request(ctx, &args)?)?)
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{PATH}.make_payment_entry"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let name = args.get("docname").and_then(Value::as_str).unwrap_or("");
            require(ctx, PaymentRequest::DOCTYPE, Perm::Read, name)?;
            require(ctx, PaymentEntry::DOCTYPE, Perm::Create, "")?;
            let request: PaymentRequest = document::get(ctx, name)?;
            Ok(serde_json::to_value(request.payment_entry(ctx)?)?)
        })
        .methods(&["POST"]),
    );
}
