//! Endpoint pendukung form Payment Entry (`payment_entry.py`): daftar tagihan terutang, detail rujukan,
//! detail pihak dan akun, serta bawaan company.
//!
//! Belum: filter accounting dimension, pemisahan akun uang muka, dan `limit`.

use std::collections::BTreeMap;

use erp_transactions::exchange::{Side, get_exchange_rate};
use erp_transactions::party::find_party_account;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::method::Method;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Registry, Result};

use crate::common::{flag, float, json as number, object_arg, permitted, require, row_of, text, throw};
use crate::default_accounts::get_default_account;
use crate::payment_mapper::{child_rows, default_company_bank_account, party_bank_account};

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

fn day(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.get(..10)?, "%Y-%m-%d").ok()
}

fn company_currency(ctx: &mut Ctx<'_>, company: &str) -> Result<String> {
    Ok(text(&row_of(ctx, "Company", company)?, "default_currency").to_string())
}

fn account_currency(ctx: &mut Ctx<'_>, account: &str) -> Result<String> {
    Ok(text(&row_of(ctx, "Account", account)?, "account_currency").to_string())
}

fn party_field(party_type: &str) -> &'static str {
    if party_type == "Customer" {
        "customer"
    } else {
        "supplier"
    }
}

/// `get_outstanding_on_journal_entry`: (sisa, nilai asal) dalam mata uang akun.
fn journal_outstanding(
    ctx: &mut Ctx<'_>,
    name: &str,
    (party_type, party, account): (&str, &str, &str),
) -> Result<(f64, f64)> {
    let mut totals = [0.0, 0.0];
    for (total, field) in totals.iter_mut().zip(["against_voucher_no", "voucher_no"]) {
        let filters = [
            (field, Value::from(name)),
            ("party_type", Value::from(party_type)),
            ("party", Value::from(party)),
            ("delinked", Value::from(0)),
        ];
        *total = ctx
            .store
            .find("Payment Ledger Entry", &filters)?
            .iter()
            .filter(|r| account.is_empty() || text(r, "account") == account)
            .map(|r| num(r, "amount_in_account_currency"))
            .sum();
    }
    Ok((totals[0], totals[1]))
}

/// `get_journal_entry_exchange_rate`: rata-rata kurs baris pihak.
fn journal_rate(
    ctx: &mut Ctx<'_>,
    name: &str,
    (party_type, party, account): (&str, &str, &str),
    currency: &str,
) -> Result<f64> {
    let rows = child_rows(ctx, "Journal Entry Account", name, "accounts")?;
    let own: Vec<&Row> = rows
        .iter()
        .filter(|r| text(r, "party_type") == party_type && text(r, "party") == party)
        .filter(|r| text(r, "account_currency") == currency)
        .filter(|r| account.is_empty() || text(r, "account") == account)
        .filter(|r| matches!(text(r, "reference_type"), "" | "Sales Order" | "Purchase Order"))
        .collect();
    let amount: f64 = own
        .iter()
        .map(|r| num(r, "debit_in_account_currency") - num(r, "credit_in_account_currency"))
        .sum();
    if amount == 0.0 {
        return Ok(1.0);
    }
    let base: f64 = own.iter().map(|r| num(r, "debit") - num(r, "credit")).sum();
    Ok(base / amount)
}

/// Permintaan daftar tagihan.
struct Request {
    args: Row,
    company: String,
    party_type: String,
    party: String,
    account: String,
    currency: String,
    company_currency: String,
}

impl Request {
    fn arg(&self, key: &str) -> &str {
        text(&self.args, key)
    }

    fn within(&self, date: &str, from: &str, to: &str) -> bool {
        let date = day(date);
        let (from, to) = (day(self.arg(from)), day(self.arg(to)));
        from.is_none_or(|f| date.is_some_and(|d| d >= f)) && to.is_none_or(|t| date.is_some_and(|d| d <= t))
    }

    fn in_range(&self, outstanding: f64) -> bool {
        let low = num(&self.args, "outstanding_amt_greater_than");
        let high = num(&self.args, "outstanding_amt_less_than");
        low == 0.0 || high == 0.0 || (low..=high).contains(&outstanding)
    }

    fn wanted(&self, doctype: &str, name: &str) -> bool {
        let (kind, number) = (self.arg("voucher_type"), self.arg("voucher_no"));
        kind.is_empty() || number.is_empty() || (kind == doctype && number == name)
    }
}

/// `get_held_invoices` dan `is_blocked_for` memakai aturan tahan yang sama.
fn on_hold(row: &Row, today: NaiveDate) -> bool {
    flag(row, "on_hold") && day(text(row, "release_date")).is_none_or(|d| d > today)
}

/// `get_outstanding_invoices` dari Payment Ledger: semua voucher bersisa positif, urut jatuh tempo.
fn outstanding_vouchers(ctx: &mut Ctx<'_>, req: &Request) -> Result<Vec<Row>> {
    let filters = [
        ("account", Value::from(req.account.as_str())),
        ("party_type", Value::from(req.party_type.as_str())),
        ("party", Value::from(req.party.as_str())),
        ("delinked", Value::from(0)),
    ];
    // (jenis, nomor) -> (nilai asal, sisa, baris milik voucher itu sendiri)
    let mut totals: BTreeMap<(String, String), (f64, f64, Option<Row>)> = BTreeMap::new();
    for r in ctx.store.find("Payment Ledger Entry", &filters)? {
        if !req.company.is_empty() && text(&r, "company") != req.company {
            continue;
        }
        let kind = text(&r, "against_voucher_type").to_string();
        let name = text(&r, "against_voucher_no").to_string();
        let amount = num(&r, "amount_in_account_currency");
        let own = text(&r, "voucher_type") == kind && text(&r, "voucher_no") == name;
        let total = totals.entry((kind, name)).or_default();
        total.1 += amount;
        if own {
            total.0 += amount;
            total.2 = Some(r);
        }
    }
    let today = ctx.now().date();
    let cost_center = req.arg("cost_center");
    let mut out = Vec::new();
    for ((kind, name), (amount, outstanding, own)) in totals {
        let Some(own) = own else { continue };
        if outstanding <= 0.005
            || !req.wanted(&kind, &name)
            || !req.in_range(outstanding)
            || (!cost_center.is_empty() && text(&own, "cost_center") != cost_center)
            || !req.within(text(&own, "posting_date"), "from_posting_date", "to_posting_date")
            || !req.within(text(&own, "due_date"), "from_due_date", "to_due_date")
        {
            continue;
        }
        if kind == "Purchase Invoice" && on_hold(&row_of(ctx, &kind, &name)?, today) {
            continue;
        }
        let mut row = Row::new();
        row.insert("voucher_type".into(), Value::from(kind));
        row.insert("voucher_no".into(), Value::from(name));
        for (key, from) in [
            ("posting_date", "posting_date"),
            ("due_date", "due_date"),
            ("currency", "account_currency"),
            ("account", "account"),
        ] {
            row.insert(key.into(), own.get(from).cloned().unwrap_or(Value::Null));
        }
        row.insert("invoice_amount".into(), number(amount));
        row.insert("payment_amount".into(), number(amount - outstanding));
        row.insert("outstanding_amount".into(), number(outstanding));
        out.push(row);
    }
    out.sort_by_key(|r| day(text(r, "due_date")).unwrap_or(today));
    Ok(out)
}

/// `split_refdocs_based_on_payment_terms`: satu baris per termin bila template meminta alokasi per termin.
fn split_by_terms(ctx: &mut Ctx<'_>, req: &Request, rows: Vec<Row>) -> Result<Vec<Row>> {
    let mut out = Vec::new();
    for row in rows {
        let (kind, name) = (
            text(&row, "voucher_type").to_string(),
            text(&row, "voucher_no").to_string(),
        );
        if !matches!(
            kind.as_str(),
            "Sales Invoice" | "Purchase Invoice" | "Sales Order" | "Purchase Order"
        ) {
            out.push(row);
            continue;
        }
        let voucher = row_of(ctx, &kind, &name)?;
        let template = text(&voucher, "payment_terms_template").to_string();
        if template.is_empty()
            || !flag(
                &row_of(ctx, "Payment Terms Template", &template)?,
                "allocate_payment_based_on_payment_terms",
            )
        {
            out.push(row);
            continue;
        }
        let foreign = text(&voucher, "currency") != req.company_currency
            && text(&voucher, "party_account_currency") != req.company_currency;
        let filters = [
            ("parenttype", Value::from(kind.as_str())),
            ("parent", Value::from(name.as_str())),
        ];
        let mut terms = ctx.store.find("Payment Schedule", &filters)?;
        terms.sort_by_key(|t| day(text(t, "due_date")));
        for term in terms {
            let left = num(&term, "outstanding");
            if left <= 0.005 {
                continue;
            }
            let left = if foreign {
                left
            } else {
                left * num(&voucher, "conversion_rate")
            };
            let mut split = row.clone();
            split.insert(
                "invoice_outstanding_amount".into(),
                row.get("outstanding_amount").cloned().unwrap_or(Value::Null),
            );
            split.insert("outstanding_amount".into(), number(left));
            split.insert("payment_term_outstanding".into(), number(left));
            split.insert("payment_amount".into(), number(num(&term, "payment_amount")));
            split.insert(
                "payment_term".into(),
                term.get("payment_term").cloned().unwrap_or(Value::Null),
            );
            out.push(split);
        }
    }
    Ok(out)
}

/// Nilai tagihan dalam mata uang akun pihak.
fn billed(row: &Row, base: bool) -> f64 {
    let (rounded, grand) = if base {
        ("base_rounded_total", "base_grand_total")
    } else {
        ("rounded_total", "grand_total")
    };
    let value = num(row, rounded);
    if value == 0.0 { num(row, grand) } else { value }
}

/// `get_negative_outstanding_invoices`: nota yang bersisa negatif.
fn negative_invoices(ctx: &mut Ctx<'_>, req: &Request) -> Result<Vec<Row>> {
    let (kind, account_field) = match req.party_type.as_str() {
        "Customer" => ("Sales Invoice", "debit_to"),
        "Supplier" => ("Purchase Invoice", "credit_to"),
        _ => return Ok(Vec::new()),
    };
    let filters = [
        (party_field(&req.party_type), Value::from(req.party.as_str())),
        (account_field, Value::from(req.account.as_str())),
        ("docstatus", Value::from(1)),
    ];
    let today = ctx.now().date();
    let mut found = ctx.store.find(kind, &filters)?;
    found.sort_by_key(|r| (day(text(r, "posting_date")), text(r, "name").to_string()));
    let base = req.currency == req.company_currency;
    let cost_center = req.arg("cost_center");
    let mut out = Vec::new();
    for doc in found {
        let name = text(&doc, "name").to_string();
        if num(&doc, "outstanding_amount") >= 0.0
            || !req.wanted(kind, &name)
            || (kind == "Purchase Invoice" && day(text(&doc, "release_date")).is_some_and(|d| d > today))
            || (!cost_center.is_empty() && text(&doc, "cost_center") != cost_center)
            || !req.within(text(&doc, "posting_date"), "from_posting_date", "to_posting_date")
            || !req.within(text(&doc, "due_date"), "from_due_date", "to_due_date")
        {
            continue;
        }
        let mut row = Row::new();
        row.insert("voucher_type".into(), Value::from(kind));
        row.insert("voucher_no".into(), Value::from(name));
        row.insert("account".into(), Value::from(req.account.as_str()));
        row.insert("invoice_amount".into(), number(billed(&doc, base)));
        row.insert(
            "outstanding_amount".into(),
            number(num(&doc, "outstanding_amount")),
        );
        row.insert("exchange_rate".into(), number(num(&doc, "conversion_rate")));
        row.insert("currency".into(), Value::from(req.currency.as_str()));
        for key in ["posting_date", "due_date"] {
            row.insert(key.into(), doc.get(key).cloned().unwrap_or(Value::Null));
        }
        out.push(row);
    }
    Ok(out)
}

/// `get_orders_to_be_billed`: order yang belum penuh ditagih atau dibayar di muka.
fn open_orders(ctx: &mut Ctx<'_>, req: &Request) -> Result<Vec<Row>> {
    let kind = match req.party_type.as_str() {
        "Customer" => "Sales Order",
        "Supplier" => "Purchase Order",
        _ => return Ok(Vec::new()),
    };
    let filters = [
        (party_field(&req.party_type), Value::from(req.party.as_str())),
        ("company", Value::from(req.company.as_str())),
        ("docstatus", Value::from(1)),
    ];
    let posting = day(req.arg("posting_date")).unwrap_or_else(|| ctx.now().date());
    let mut found = ctx.store.find(kind, &filters)?;
    found.sort_by_key(|r| (day(text(r, "transaction_date")), text(r, "name").to_string()));
    let base = req.currency == req.company_currency;
    let mut out = Vec::new();
    for doc in found {
        let amount = billed(&doc, base);
        let outstanding = amount - num(&doc, "advance_paid");
        if text(&doc, "status") == "Closed"
            || outstanding <= 0.005
            || (100.0 - num(&doc, "per_billed")).abs() <= 0.01
            || !req.in_range(outstanding)
        {
            continue;
        }
        let rate = get_exchange_rate(ctx, &req.currency, &req.company_currency, posting, Side::Any)?;
        let mut row = Row::new();
        row.insert("voucher_type".into(), Value::from(kind));
        row.insert(
            "voucher_no".into(),
            doc.get("name").cloned().unwrap_or(Value::Null),
        );
        row.insert("invoice_amount".into(), number(amount));
        row.insert("outstanding_amount".into(), number(outstanding));
        row.insert(
            "posting_date".into(),
            doc.get("transaction_date").cloned().unwrap_or(Value::Null),
        );
        row.insert("exchange_rate".into(), number(rate));
        out.push(row);
    }
    Ok(out)
}

/// `get_outstanding_reference_documents`.
pub fn get_outstanding_reference_documents(ctx: &mut Ctx<'_>, args: Row) -> Result<Vec<Row>> {
    require(ctx, "Payment Entry", Perm::Create, "")?;
    let company = text(&args, "company").to_string();
    if !company.is_empty() {
        require(ctx, "Company", Perm::Read, &company)?;
    }
    let party_type = text(&args, "party_type").to_string();
    let party = text(&args, "party").to_string();
    if party_type == "Member" || party_type.is_empty() || party.is_empty() {
        return Ok(Vec::new());
    }
    require(ctx, &party_type, Perm::Read, &party)?;
    if party_type == "Supplier" {
        let supplier = row_of(ctx, "Supplier", &party)?;
        let held = matches!(text(&supplier, "hold_type"), "All" | "Payments");
        if held && on_hold(&supplier, ctx.now().date()) {
            return Ok(Vec::new());
        }
    }
    let account = text(&args, "party_account").to_string();
    let currency = account_currency(ctx, &account)?;
    let company_currency = company_currency(ctx, &company)?;
    let req = Request {
        args,
        company,
        party_type,
        party,
        account,
        currency,
        company_currency,
    };
    let orders = flag(&req.args, "get_orders_to_be_billed");
    let invoices = flag(&req.args, "get_outstanding_invoices") || !orders;
    let mut data = Vec::new();
    if invoices {
        let found = outstanding_vouchers(ctx, &req)?;
        let mut found = split_by_terms(ctx, &req, found)?;
        for row in &mut found {
            let (kind, name) = (
                text(row, "voucher_type").to_string(),
                text(row, "voucher_no").to_string(),
            );
            let mut rate = 1.0;
            if req.currency != req.company_currency {
                if matches!(kind.as_str(), "Sales Invoice" | "Purchase Invoice") {
                    rate = num(&row_of(ctx, &kind, &name)?, "conversion_rate");
                } else if kind == "Journal Entry" {
                    let party = (req.party_type.as_str(), req.party.as_str(), req.account.as_str());
                    rate = journal_rate(ctx, &name, party, &req.currency)?;
                }
            }
            row.insert("exchange_rate".into(), number(rate));
            if kind == "Purchase Invoice" {
                let bill = row_of(ctx, &kind, &name)?.get("bill_no").cloned();
                row.insert("bill_no".into(), bill.unwrap_or(Value::Null));
            }
        }
        if req.party_type != "Employee" {
            data = negative_invoices(ctx, &req)?;
        }
        data.append(&mut found);
    }
    if orders {
        let found = open_orders(ctx, &req)?;
        data.append(&mut split_by_terms(ctx, &req, found)?);
    }
    // filter_readable_vouchers
    let mut readable = Vec::new();
    for row in data {
        let (kind, name) = (
            text(&row, "voucher_type").to_string(),
            text(&row, "voucher_no").to_string(),
        );
        if permitted(ctx, &kind, Perm::Read, &name)? {
            readable.push(row);
        }
    }
    Ok(readable)
}

/// `get_reference_details`.
pub fn get_reference_details(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let (doctype, name) = (text(args, "reference_doctype"), text(args, "reference_name"));
    require(ctx, doctype, Perm::Read, name)?;
    let doc = row_of(ctx, doctype, name)?;
    if doc.is_empty() {
        return throw(format!("{doctype} {name} not found"));
    }
    let currency = text(args, "party_account_currency");
    let base_currency = company_currency(ctx, text(&doc, "company"))?;
    let party = (
        text(args, "party_type"),
        text(args, "party"),
        text(args, "party_account"),
    );
    let posted = if text(&doc, "posting_date").is_empty() {
        text(&doc, "transaction_date")
    } else {
        text(&doc, "posting_date")
    };
    let date = day(posted).unwrap_or_else(|| ctx.now().date());
    let (mut total, mut outstanding) = (0.0, 0.0);
    let mut rate;
    let (mut account, mut account_type, mut payment_type) = (String::new(), Value::Null, Value::Null);
    match doctype {
        "Dunning" => {
            total = num(&doc, "dunning_amount");
            outstanding = total;
            rate = 1.0;
        }
        "Journal Entry" if num(&doc, "docstatus") == 1.0 => {
            rate = if flag(&doc, "multi_currency") {
                journal_rate(ctx, name, party, currency)?
            } else {
                1.0
            };
            (outstanding, total) = journal_outstanding(ctx, name, party)?;
        }
        "Journal Entry" => rate = get_exchange_rate(ctx, currency, &base_currency, date, Side::Any)?,
        "Payment Entry" => {
            let kind = text(&doc, "payment_type");
            payment_type = Value::from(kind);
            account_type = row_of(ctx, "Party Type", text(&doc, "party_type"))?
                .get("account_type")
                .cloned()
                .unwrap_or(Value::Null);
            rate = num(
                &doc,
                if kind == "Receive" {
                    "source_exchange_rate"
                } else {
                    "target_exchange_rate"
                },
            );
            if rate == 0.0 {
                rate = 1.0;
            }
        }
        _ => {
            let base = currency == base_currency;
            total = billed(&doc, base);
            if base {
                rate = 1.0;
            } else {
                rate = num(&doc, "conversion_rate");
                if rate == 0.0 {
                    rate = get_exchange_rate(ctx, currency, &base_currency, date, Side::Any)?;
                }
            }
            outstanding = match doctype {
                "Sales Invoice" => {
                    account = text(&doc, "debit_to").to_string();
                    num(&doc, "outstanding_amount")
                }
                "Purchase Invoice" => {
                    account = text(&doc, "credit_to").to_string();
                    num(&doc, "outstanding_amount")
                }
                _ => total - num(&doc, "advance_paid"),
            };
            if matches!(doctype, "Sales Order" | "Purchase Order") {
                let kind = if doctype == "Sales Order" {
                    "Customer"
                } else {
                    "Supplier"
                };
                let company = text(&doc, "company");
                account = find_party_account(ctx, kind, text(&doc, party_field(kind)), company)?
                    .unwrap_or_default();
            }
        }
    }
    let mut out = json!({
        "posting_date": posted, "due_date": doc.get("due_date"), "total_amount": number(total),
        "outstanding_amount": number(outstanding), "exchange_rate": number(rate),
        "bill_no": doc.get("bill_no"), "account_type": account_type, "payment_type": payment_type,
    });
    if !account.is_empty() {
        out["account"] = Value::from(account);
    }
    Ok(out)
}

/// `get_party_details` Payment Entry.
fn party_details(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let (company, kind, party) = (
        text(args, "company"),
        text(args, "party_type"),
        text(args, "party"),
    );
    let row = row_of(ctx, kind, party)?;
    if row.is_empty() {
        return throw(format!("{kind} {party} does not exist"));
    }
    require(ctx, kind, Perm::Read, party)?;
    let account = find_party_account(ctx, kind, party, company)?.unwrap_or_default();
    let currency = account_currency(ctx, &account)?;
    let title = match kind {
        "Customer" => "customer_name",
        "Supplier" => "supplier_name",
        "Employee" => "employee_name",
        _ => "name",
    };
    let (mut theirs, mut ours) = (None, None);
    if matches!(kind, "Customer" | "Supplier") {
        theirs = party_bank_account(ctx, kind, party)?;
        ours = default_company_bank_account(ctx, company, kind, party)?;
    }
    Ok(json!({
        "party_account": account, "party_name": row.get(title), "party_account_currency": currency,
        "party_bank_account": theirs.unwrap_or_default(), "bank_account": ours.unwrap_or_default(),
    }))
}

/// `get_party_balance`: saldo debit dikurangi kredit pihak sampai `date`.
fn party_balance(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let (company, kind, party) = (
        text(args, "company"),
        text(args, "party_type"),
        text(args, "party"),
    );
    if !matches!(kind, "Customer" | "Supplier") || !permitted(ctx, kind, Perm::Read, party)? {
        return Ok(Value::Null);
    }
    let account = find_party_account(ctx, kind, party, company)?.unwrap_or_default();
    let date = day(text(args, "date")).unwrap_or_else(|| ctx.now().date());
    let filters = [
        ("party_type", Value::from(kind)),
        ("party", Value::from(party)),
        ("company", Value::from(company)),
        ("is_cancelled", Value::from(0)),
    ];
    let balance: f64 = ctx
        .store
        .find("GL Entry", &filters)?
        .iter()
        .filter(|r| day(text(r, "posting_date")).is_some_and(|d| d <= date))
        .map(|r| num(r, "debit") - num(r, "credit"))
        .sum();
    Ok(json!({"balance": number(balance), "currency": account_currency(ctx, &account)?}))
}

/// `get_company_defaults`.
fn company_defaults(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let company = text(args, "company");
    require(ctx, "Company", Perm::Read, company)?;
    Ok(json!({
        "write_off_account": get_default_account(ctx, company, "WRITE_OFF", false)?,
        "exchange_gain_loss_account": get_default_account(ctx, company, "EXCHANGE_GAIN_LOSS", false)?,
        "cost_center": row_of(ctx, "Company", company)?.get("cost_center"),
    }))
}

pub fn register(reg: &mut Registry) {
    let path = |name: &str| format!("erpnext.accounts.doctype.payment_entry.payment_entry.{name}");
    reg.whitelist(
        &path("get_outstanding_reference_documents"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let args = object_arg(&args, "args")?;
            let rows = get_outstanding_reference_documents(ctx, args)?;
            Ok(json!(rows))
        }),
    );
    reg.whitelist(
        &path("get_reference_details"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| get_reference_details(ctx, &args)),
    );
    reg.whitelist(
        &path("get_party_details"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| party_details(ctx, &args)),
    );
    reg.whitelist(
        &path("get_party_balance"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| party_balance(ctx, &args)),
    );
    reg.whitelist(
        &path("get_company_defaults"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| company_defaults(ctx, &args)),
    );
    reg.whitelist(
        &path("get_account_details"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, "Payment Entry", Perm::Read, "")?;
            let row = row_of(ctx, "Account", text(&args, "account"))?;
            Ok(json!({
                "account_currency": row.get("account_currency"), "account_type": row.get("account_type"),
            }))
        }),
    );
    reg.whitelist(
        &path("get_linked_bank_transactions"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let name = text(&args, "payment_entry");
            require(ctx, "Payment Entry", Perm::Read, name)?;
            let filters = [
                ("payment_document", Value::from("Payment Entry")),
                ("payment_entry", Value::from(name)),
            ];
            let rows = ctx.store.find("Bank Transaction Payments", &filters)?;
            Ok(json!(rows.iter().map(|r| text(r, "parent")).collect::<Vec<_>>()))
        }),
    );
}
