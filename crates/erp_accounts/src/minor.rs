//! Bank Guarantee (ACC-05-003) dan Cashier Closing (ACC-05-006).

use frappe_core::document::Controller;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::{Map, Value};
use frappe_core::method::Method;
use frappe_core::num::flt;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Registry, Result};

use crate::common::{decimal, float, require, row_of, s, set, text, throw};
use crate::{BankGuarantee, CashierClosing};

impl Controller for BankGuarantee {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if set(&self.customer).is_none() && set(&self.supplier).is_none() {
            return throw("Select the customer or supplier.");
        }
        Ok(())
    }

    fn on_submit(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if set(&self.bank_guarantee_number).is_none() {
            return throw("Enter the Bank Guarantee Number before submitting.");
        }
        if set(&self.name_of_beneficiary).is_none() {
            return throw("Enter the name of the Beneficiary before submitting.");
        }
        if set(&self.bank).is_none() {
            return throw("Enter the name of the bank or lending institution before submitting.");
        }
        Ok(())
    }
}

impl CashierClosing {
    /// `get_outstanding`: piutang Sales Invoice kasir pada rentang jam tutup kasir.
    fn get_outstanding(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut total = 0.0;
        if ctx.registry.has("Sales Invoice") {
            let filters = [
                ("docstatus", Value::from(1)),
                ("owner", Value::from(s(&self.user))),
            ];
            let date = self.date.map(|d| d.to_string()).unwrap_or_default();
            let time = |t: Option<frappe_core::meta::chrono::NaiveTime>| t.map(|t| t.to_string());
            let (from, to) = (time(self.from_time), time(self.time));
            for invoice in ctx.store.find("Sales Invoice", &filters)? {
                let posted = text(&invoice, "posting_time").to_string();
                let posted = posted.split('.').next().unwrap_or("");
                let posted = if posted.len() == 7 {
                    format!("0{posted}")
                } else {
                    posted.to_string()
                };
                if text(&invoice, "posting_date") == date
                    && from.as_deref().is_some_and(|f| posted.as_str() >= f)
                    && to.as_deref().is_some_and(|t| posted.as_str() <= t)
                {
                    total += invoice.get("outstanding_amount").map_or(0.0, |v| float(flt(v)));
                }
            }
        }
        self.outstanding_amount = decimal(total);
        Ok(())
    }
}

impl Controller for CashierClosing {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if self.from_time >= self.time {
            return throw("From Time Should Be Less Than To Time");
        }
        Ok(())
    }

    fn before_save(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.get_outstanding(ctx)?;
        let paid: frappe_core::meta::rust_decimal::Decimal = self.payments.iter().map(|p| p.amount).sum();
        self.net_amount = paid + self.outstanding_amount + self.expense - self.custody + self.returns;
        Ok(())
    }
}

/// `get_voucher_details` Bank Guarantee: nilai dan pihak dari order rujukan.
fn voucher_details(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    require(ctx, BankGuarantee::DOCTYPE, Perm::Read, "")?;
    let arg = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let receiving = arg("bank_guarantee_type") == "Receiving";
    let (doctype, fields): (&str, &[&str]) = if receiving {
        ("Sales Order", &["grand_total", "customer", "project"])
    } else {
        ("Purchase Order", &["grand_total", "supplier"])
    };
    let name = arg("reference_name");
    if !ctx.registry.has(doctype) {
        return Ok(Value::Null);
    }
    // pembatasan User Permission pemanggil (Company) berlaku pada order yang dirujuk
    require(ctx, doctype, Perm::Select, &name)?;
    let row = row_of(ctx, doctype, &name)?;
    if row.is_empty() {
        return Ok(Value::Null);
    }
    let out: Map<String, Value> = fields
        .iter()
        .map(|f| ((*f).to_string(), row.get(*f).cloned().unwrap_or(Value::Null)))
        .collect();
    Ok(Value::Object(out))
}

pub fn register(reg: &mut Registry) {
    reg.whitelist(
        "erpnext.accounts.doctype.bank_guarantee.bank_guarantee.get_voucher_details",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| voucher_details(ctx, &args)),
    );
}
