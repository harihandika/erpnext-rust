//! Invoice Discounting (ACC-05-011, ACC-09-028). Port `invoice_discounting.py` beserta pembaruan status dari
//! Journal Entry (`update_invoice_discounting`).

use erp_accounts_core::GlEntry;
use erp_accounts_core::general_ledger::{PostingOptions, reverse_gl_entries};
use frappe_core::document::{self, Controller};
use frappe_core::meta::chrono::{Days, NaiveDate};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::method::Method;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Perm, Registry, Result};

use crate::budget::make_gl_entries;
use crate::common::{
    Money, decimal, doc_arg, flag, float, json as number, object_arg, require, row_of, s, text, throw,
};
use crate::sales_invoice::refresh_status;
use crate::{InvoiceDiscounting, JournalEntry};

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

/// Status diskonto yang sudah cair atau lunas untuk satu invoice, beserta akunnya.
fn active(ctx: &mut Ctx<'_>, sales_invoice: &str) -> Result<Option<(String, Row)>> {
    if !ctx.registry.has("Discounted Invoice") {
        return Ok(None);
    }
    let lines = ctx.store.find(
        "Discounted Invoice",
        &[
            ("sales_invoice", Value::from(sales_invoice)),
            ("docstatus", Value::from(1)),
        ],
    )?;
    for line in lines {
        let parent = row_of(ctx, InvoiceDiscounting::DOCTYPE, text(&line, "parent"))?;
        let status = text(&parent, "status").to_string();
        if num(&parent, "docstatus") == 1.0 && matches!(status.as_str(), "Disbursed" | "Settled") {
            return Ok(Some((status, parent)));
        }
    }
    Ok(None)
}

/// Status invoice diakhiri " and Discounted" selama pinjamannya berjalan.
pub(crate) fn is_disbursed(ctx: &mut Ctx<'_>, sales_invoice: &str) -> Result<bool> {
    Ok(active(ctx, sales_invoice)?.is_some_and(|(status, _)| status == "Disbursed"))
}

/// `get_party_account_based_on_invoice_discounting`.
pub(crate) fn party_account(ctx: &mut Ctx<'_>, sales_invoice: &str) -> Result<Option<String>> {
    Ok(active(ctx, sales_invoice)?.and_then(|(status, parent)| {
        let field = if status == "Disbursed" {
            "accounts_receivable_discounted"
        } else {
            "accounts_receivable_unpaid"
        };
        Some(text(&parent, field).to_string()).filter(|a| !a.is_empty())
    }))
}

/// `update_invoice_discounting` pada submit/cancel Journal Entry.
pub(crate) fn update_from_journal(ctx: &mut Ctx<'_>, journal: &JournalEntry) -> Result<()> {
    let mut names: Vec<String> = Vec::new();
    for row in &journal.accounts {
        let name = s(&row.reference_name);
        if s(&row.reference_type) == InvoiceDiscounting::DOCTYPE && !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    let submitting = journal.base.docstatus == DocStatus::Submitted;
    for name in names {
        let discounting = row_of(ctx, InvoiceDiscounting::DOCTYPE, &name)?;
        let loan = text(&discounting, "short_term_loan").to_string();
        let current = text(&discounting, "status").to_string();
        let found = journal
            .accounts
            .iter()
            .enumerate()
            .find(|(_, r)| s(&r.account) == loan && s(&r.reference_name) == name);
        let Some((i, row)) = found else {
            continue;
        };
        let (expected, next) = if float(row.credit) > 0.0 {
            if submitting {
                ("Sanctioned", "Disbursed")
            } else {
                ("Disbursed", "Sanctioned")
            }
        } else if float(row.debit) > 0.0 {
            if submitting {
                ("Disbursed", "Settled")
            } else {
                ("Settled", "Disbursed")
            }
        } else {
            continue;
        };
        if current != expected {
            return throw(format!(
                "Row #{}: Status must be {expected} for Invoice Discounting {name}",
                i + 1
            ));
        }
        store::set_value(
            ctx.store,
            InvoiceDiscounting::DOCTYPE,
            &name,
            &[("status", Value::from(next))],
        )?;
        let lines = ctx
            .store
            .find("Discounted Invoice", &[("parent", Value::from(name.as_str()))])?;
        for line in lines {
            refresh_status(ctx, "Sales Invoice", text(&line, "sales_invoice"))?;
        }
    }
    Ok(())
}

impl InvoiceDiscounting {
    fn invoice(&self, ctx: &mut Ctx<'_>, name: &str) -> Result<Row> {
        let row = row_of(ctx, "Sales Invoice", name)?;
        if row.is_empty() {
            return throw(format!("Sales Invoice {name} not found"));
        }
        Ok(row)
    }

    /// Tandai invoice; saat dibatalkan tetap bertanda bila masih ada diskonto lain yang tersubmit.
    fn mark_invoices(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for row in &self.invoices {
            let name = s(&row.sales_invoice);
            let discounted = self.base.docstatus == DocStatus::Submitted
                || !ctx
                    .store
                    .find(
                        "Discounted Invoice",
                        &[
                            ("sales_invoice", Value::from(name)),
                            ("docstatus", Value::from(1)),
                        ],
                    )?
                    .iter()
                    .all(|r| text(r, "parent") == self.base.name);
            store::set_value(
                ctx.store,
                "Sales Invoice",
                name,
                &[("is_discounted", Value::from(i32::from(discounted)))],
            )?;
        }
        Ok(())
    }

    fn gl_map(&self, ctx: &mut Ctx<'_>) -> Result<Vec<erp_accounts_core::general_ledger::Posting>> {
        let company = row_of(ctx, "Company", s(&self.company))?;
        let company_currency = text(&company, "default_currency").to_string();
        let receivable = row_of(ctx, "Account", s(&self.accounts_receivable_credit))?;
        let credit_currency = text(&receivable, "account_currency").to_string();
        let money = Money::of(ctx);
        let posting = self.posting_date;
        let mut out = Vec::new();
        for row in &self.invoices {
            let outstanding = float(row.outstanding_amount);
            if outstanding == 0.0 {
                continue;
            }
            let invoice = self.invoice(ctx, s(&row.sales_invoice))?;
            let base = money.flt(outstanding * num(&invoice, "conversion_rate"));
            let debit_to = text(&invoice, "debit_to").to_string();
            let party_currency = text(&invoice, "party_account_currency").to_string();
            let cost_center = Some(text(&invoice, "cost_center").to_string()).filter(|c| !c.is_empty());
            let line = |account: &str, against: &str, currency: &str| GlEntry {
                account: Some(account.to_string()),
                party_type: Some("Customer".into()),
                party: row.customer.clone(),
                against: Some(against.to_string()),
                account_currency: Some(currency.to_string()),
                against_voucher_type: Some("Sales Invoice".into()),
                against_voucher: row.sales_invoice.clone(),
                cost_center: cost_center.clone(),
                company: self.company.clone(),
                posting_date: posting,
                voucher_type: Some(Self::DOCTYPE.into()),
                voucher_no: Some(self.base.name.clone()),
                ..GlEntry::default()
            };
            let in_account = |currency: &str| {
                if currency == company_currency {
                    base
                } else {
                    outstanding
                }
            };
            let mut credit = line(&debit_to, s(&self.accounts_receivable_credit), &party_currency);
            credit.credit = decimal(base);
            credit.credit_in_account_currency = decimal(in_account(&party_currency));
            let mut debit = line(s(&self.accounts_receivable_credit), &debit_to, &credit_currency);
            debit.debit = decimal(base);
            debit.debit_in_account_currency = decimal(in_account(&credit_currency));
            out.push(credit.into());
            out.push(debit.into());
        }
        Ok(out)
    }
}

const NO_OUTSTANDING: PostingOptions = PostingOptions {
    merge_entries: true,
    adv_adj: false,
    update_outstanding: false,
};

impl Controller for InvoiceDiscounting {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &["GL Entry", "Payment Ledger Entry"]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.base.docstatus == DocStatus::Submitted
            && (self.loan_start_date.is_none() || self.loan_period == 0)
        {
            return throw("Loan Start Date and Loan Period are mandatory to save the Invoice Discounting");
        }
        let money = Money::of(ctx);
        let mut total = 0.0;
        for (i, row) in self.invoices.iter().enumerate() {
            let name = s(&row.sales_invoice);
            let others = ctx.store.find(
                "Discounted Invoice",
                &[
                    ("sales_invoice", Value::from(name)),
                    ("docstatus", Value::from(1)),
                ],
            )?;
            if let Some(other) = others.iter().find(|r| text(r, "parent") != self.base.name) {
                return throw(format!(
                    "Row({}): {name} is already discounted in {}",
                    i + 1,
                    text(other, "parent")
                ));
            }
            let actual = num(&self.invoice(ctx, name)?, "outstanding_amount");
            if float(row.outstanding_amount) > actual {
                return throw(format!(
                    "Row({}): Outstanding Amount cannot be greater than actual Outstanding Amount {actual} in {name}",
                    i + 1
                ));
            }
            total += float(row.outstanding_amount);
        }
        self.total_amount = decimal(money.flt(total));
        self.status = Some(
            match self.base.docstatus {
                DocStatus::Submitted => "Sanctioned",
                DocStatus::Cancelled => "Cancelled",
                DocStatus::Draft => "Draft",
            }
            .into(),
        );
        if let (Some(start), period) = (self.loan_start_date, self.loan_period) {
            if period > 0 {
                self.loan_end_date = start.checked_add_days(Days::new(period as u64));
            }
        }
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.mark_invoices(ctx)?;
        let gl_map = self.gl_map(ctx)?;
        make_gl_entries(ctx, gl_map, NO_OUTSTANDING)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        store::set_value(
            ctx.store,
            Self::DOCTYPE,
            &self.base.name,
            &[("status", Value::from("Cancelled"))],
        )?;
        self.status = Some("Cancelled".into());
        self.mark_invoices(ctx)?;
        reverse_gl_entries(ctx, Self::DOCTYPE, &self.base.name, NO_OUTSTANDING)
    }
}

/// `create_disbursement_entry` / `close_loan`: draft Journal Entry.
fn loan_entry(ctx: &mut Ctx<'_>, name: &str, settle: bool) -> Result<JournalEntry> {
    require(ctx, InvoiceDiscounting::DOCTYPE, Perm::Read, name)?;
    let doc: InvoiceDiscounting = document::get(ctx, name)?;
    let company = row_of(ctx, "Company", s(&doc.company))?;
    let cost_center = text(&company, "cost_center").to_string();
    let total = float(doc.total_amount);
    let reference = |account: &Option<String>, column: &str, amount: f64| {
        json!({"account": account, column: number(amount), "cost_center": cost_center,
            "reference_type": InvoiceDiscounting::DOCTYPE, "reference_name": name})
    };
    let plain = |account: &Option<String>, column: &str, amount: f64| json!({"account": account, column: number(amount), "cost_center": cost_center});
    let party = |mut line: Value, customer: &Option<String>| {
        line["party_type"] = Value::from("Customer");
        line["party"] = json!(customer);
        line
    };
    let debit = "debit_in_account_currency";
    let credit = "credit_in_account_currency";
    let mut accounts = Vec::new();
    let remark = if settle {
        accounts.push(reference(&doc.short_term_loan, debit, total));
        accounts.push(plain(&doc.bank_account, credit, total));
        if doc
            .loan_end_date
            .is_some_and(|end: NaiveDate| end > ctx.now().date())
        {
            for row in &doc.invoices {
                let outstanding = num(&doc.invoice(ctx, s(&row.sales_invoice))?, "outstanding_amount");
                if outstanding > 0.0 {
                    accounts.push(party(
                        reference(&doc.accounts_receivable_discounted, credit, outstanding),
                        &row.customer,
                    ));
                    accounts.push(party(
                        reference(&doc.accounts_receivable_unpaid, debit, outstanding),
                        &row.customer,
                    ));
                }
            }
        }
        "Loan Settlement entry against Invoice Discounting: "
    } else {
        let charges = float(doc.bank_charges);
        accounts.push(plain(&doc.bank_account, debit, total - charges));
        if charges != 0.0 {
            accounts.push(plain(&doc.bank_charges_account, debit, charges));
        }
        accounts.push(reference(&doc.short_term_loan, credit, total));
        for row in &doc.invoices {
            let amount = float(row.outstanding_amount);
            accounts.push(party(
                reference(&doc.accounts_receivable_discounted, debit, amount),
                &row.customer,
            ));
            accounts.push(party(
                reference(&doc.accounts_receivable_credit, credit, amount),
                &row.customer,
            ));
        }
        "Loan Disbursement entry against Invoice Discounting: "
    };
    Ok(serde_json::from_value(
        json!({"voucher_type": "Journal Entry", "company": doc.company,
        "remark": format!("{remark}{name}"), "accounts": accounts}),
    )?)
}

/// `get_invoices`: Sales Invoice belum lunas yang belum didiskontokan.
fn open_invoices(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let filters = object_arg(args, "filters")?;
    let company = text(&filters, "company").to_string();
    if company.is_empty() {
        return throw("Please set company on the Document before requesting for invoices.");
    }
    require(ctx, "Company", Perm::Read, &company)?;
    require(ctx, InvoiceDiscounting::DOCTYPE, Perm::Read, "")?;
    let discounted: Vec<String> = ctx
        .store
        .find("Discounted Invoice", &[("docstatus", Value::from(1))])?
        .iter()
        .map(|r| text(r, "sales_invoice").to_string())
        .collect();
    let bound = |key: &str| {
        filters
            .get(key)
            .filter(|v| !v.is_null() && v.as_str() != Some(""))
    };
    let minimum = bound("min_amount").map(|v| float(frappe_core::num::flt(v)));
    let maximum = bound("max_amount").map(|v| float(frappe_core::num::flt(v)));
    let mut out = Vec::new();
    for row in frappe_core::permissions::get_list(ctx, "Sales Invoice", &[])? {
        let name = text(&row, "name").to_string();
        let row = row_of(ctx, "Sales Invoice", &name)?;
        let posting = text(&row, "posting_date");
        let customer = text(&filters, "customer");
        let grand = num(&row, "base_grand_total");
        if text(&row, "company") != company
            || num(&row, "docstatus") != 1.0
            || num(&row, "outstanding_amount") <= 0.0
            || discounted.contains(&name)
            || (!customer.is_empty() && text(&row, "customer") != customer)
            || bound("from_date")
                .and_then(Value::as_str)
                .is_some_and(|d| posting < d)
            || bound("to_date")
                .and_then(Value::as_str)
                .is_some_and(|d| posting > d)
            || minimum.is_some_and(|m| grand < m)
            || maximum.is_some_and(|m| grand > m)
        {
            continue;
        }
        out.push(json!({"sales_invoice": name, "customer": text(&row, "customer"), "posting_date": posting,
            "outstanding_amount": number(num(&row, "outstanding_amount")), "debit_to": text(&row, "debit_to")}));
    }
    Ok(Value::Array(out))
}

pub fn register(reg: &mut Registry) {
    const PATH: &str = "erpnext.accounts.doctype.invoice_discounting.invoice_discounting";
    for (name, settle) in [("create_disbursement_entry", false), ("close_loan", true)] {
        let method = if settle {
            Method::new(|ctx: &mut Ctx<'_>, args: Row| loan_method(ctx, &args, true))
        } else {
            Method::new(|ctx: &mut Ctx<'_>, args: Row| loan_method(ctx, &args, false))
        };
        reg.whitelist(&format!("{PATH}.{name}"), method.methods(&["POST"]));
    }
    reg.whitelist(
        &format!("{PATH}.get_invoices"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| open_invoices(ctx, &args)).methods(&["GET", "POST"]),
    );
}

fn loan_method(ctx: &mut Ctx<'_>, args: &Row, settle: bool) -> Result<Value> {
    let doc = doc_arg(args)?;
    let name = match text(&doc, "name") {
        "" => args.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
        name => name.to_string(),
    };
    Ok(serde_json::to_value(loan_entry(ctx, &name, settle)?)?)
}

/// `is_discounted` pada invoice (dipakai penentuan status).
pub(crate) fn discounted(row: &Row) -> bool {
    flag(row, "is_discounted")
}

/// Akun pihak invoice: akun diskonto bila pinjamannya cair atau lunas, selain itu field invoice.
pub(crate) fn invoice_party_account(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
    stored: &str,
) -> Result<String> {
    if doctype == "Sales Invoice" {
        if let Some(account) = party_account(ctx, name)? {
            return Ok(account);
        }
    }
    Ok(stored.to_string())
}
