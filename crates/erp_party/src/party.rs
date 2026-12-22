//! Customer dan Supplier (SEL-02-001, BUY-02, sebagian): penamaan, grup, akun per company, limit kredit, pihak
//! internal. Port bagian inti `customer.py`, `supplier.py`, dan `accounts/party.py`.
//!
//! Belum: kontak/alamat utama, lead/prospect/opportunity, loyalty otomatis, cek outstanding saat limit kredit
//! diubah, sales team, portal user, mata uang akun terhadap GL yang sudah ada, dan `on_trash`.

use frappe_core::document::Controller;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, defaults};

use crate::{Customer, PartyAccount, Supplier};

fn set(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn flag(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(|v| cint(v, 0) != 0)
}

/// `validate_party_account_rows` dan `validate_party_account_type`.
fn validate_accounts(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
    kind: &str,
    rows: &[PartyAccount],
) -> Result<()> {
    let mut companies: Vec<&str> = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let (idx, company) = (i + 1, s(&row.company));
        if companies.contains(&company) {
            return Err(Error::validation_kind(
                "DuplicatePartyAccountError",
                format!("There can only be 1 Account per Company in {doctype} {name}"),
            ));
        }
        companies.push(company);
        for (account, context) in [
            (set(&row.account), "Debtor/Creditor"),
            (set(&row.advance_account), "Debtor/Creditor Advance"),
        ] {
            let Some(account) = account else { continue };
            let found = store::get(ctx.store, "Account", account)?.unwrap_or_default();
            if text(&found, "company") != company {
                return throw(format!(
                    "Row {idx}: The {context} Account {account} does not belong to the company {company}"
                ));
            }
            if flag(&found, "is_group") {
                return throw(format!(
                    "You selected the account group {account} as {context} Account in row {idx}. Please select a single account."
                ));
            }
            if flag(&found, "disabled") {
                return throw(format!("Row {idx}: Account {account} is disabled"));
            }
            if text(&found, "account_type") != kind {
                return throw(format!("Row {idx}: Account {account} must be a {kind} account"));
            }
        }
    }
    Ok(())
}

fn reject_group(ctx: &mut Ctx<'_>, doctype: &str, name: Option<&str>) -> Result<()> {
    let Some(name) = name else { return Ok(()) };
    if ctx.registry.has(doctype)
        && store::get(ctx.store, doctype, name)?.is_some_and(|r| flag(&r, "is_group"))
    {
        return throw(format!(
            "Cannot select a Group type {doctype}. Please select a non-group {doctype}."
        ));
    }
    Ok(())
}

/// Hanya satu pihak internal aktif per company yang diwakili.
fn unique_internal(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    flag_field: &str,
    name: &str,
    company: &str,
) -> Result<()> {
    let filters = [
        (flag_field, Value::from(1)),
        ("represents_company", Value::from(company)),
        ("disabled", Value::from(0)),
    ];
    if let Some(other) = ctx
        .store
        .find(doctype, &filters)?
        .iter()
        .find(|r| text(r, "name") != name)
    {
        return throw(format!(
            "Internal {doctype} {} already exists for {company}. Disable it to make this {doctype} internal.",
            text(other, "name")
        ));
    }
    Ok(())
}

impl Controller for Customer {
    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if defaults::get_default(ctx, "cust_master_name", "__default")?.as_deref() != Some("Customer Name") {
            return Ok(()); // aturan `autoname` DocType (naming series)
        }
        // `get_customer_name`
        let base = s(&self.customer_name).trim().to_string();
        if base.is_empty() {
            return Err(Error::validation_kind(
                "MandatoryError",
                "Customer Name is mandatory",
            ));
        }
        self.base.name.clone_from(&base);
        if store::get(ctx.store, Self::DOCTYPE, &base)?.is_some() {
            let prefix = format!("{base} - ");
            let count = ctx
                .store
                .find(Self::DOCTYPE, &[])?
                .iter()
                .filter_map(|r| {
                    let rest = text(r, "name").strip_prefix(&prefix)?;
                    let last = rest.rsplit(char::is_whitespace).next().unwrap_or("");
                    let digits: String = last.chars().take_while(char::is_ascii_digit).collect();
                    digits.parse::<u64>().ok()
                })
                .max()
                .unwrap_or(0);
            self.base.name = format!("{base} - {}", count + 1);
        }
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        reject_group(ctx, "Customer Group", set(&self.customer_group))?;
        validate_accounts(ctx, Self::DOCTYPE, &self.base.name, "Receivable", &self.accounts)?;
        let mut companies: Vec<&str> = Vec::new();
        for limit in &self.credit_limits {
            let company = s(&limit.company);
            if companies.contains(&company) {
                return throw(format!(
                    "Credit limit is already defined for the Company {company}"
                ));
            }
            companies.push(company);
        }
        if let Some(account) = set(&self.default_bank_account) {
            let own = ctx.registry.has("Bank Account")
                && store::get(ctx.store, "Bank Account", account)?
                    .is_some_and(|r| flag(&r, "is_company_account"));
            if !own {
                return throw(format!("{account} is not a company bank account"));
            }
        }
        if !self.is_internal_customer {
            self.represents_company = None;
        } else if !self.disabled {
            unique_internal(
                ctx,
                Self::DOCTYPE,
                "is_internal_customer",
                &self.base.name,
                s(&self.represents_company),
            )?;
        }
        Ok(())
    }
}

impl Controller for Supplier {
    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if defaults::get_default(ctx, "supp_master_name", "__default")?.as_deref() == Some("Supplier Name") {
            self.base.name = s(&self.supplier_name).to_string();
        }
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let by_series =
            defaults::get_default(ctx, "supp_master_name", "__default")?.as_deref() == Some("Naming Series");
        if by_series && set(&self.naming_series).is_none() {
            return throw("Series is mandatory");
        }
        validate_accounts(ctx, Self::DOCTYPE, &self.base.name, "Payable", &self.accounts)?;
        reject_group(ctx, "Supplier Group", set(&self.supplier_group))?;
        if !self.is_internal_supplier {
            self.represents_company = None;
        } else if !self.disabled {
            unique_internal(
                ctx,
                Self::DOCTYPE,
                "is_internal_supplier",
                &self.base.name,
                s(&self.represents_company),
            )?;
        }
        Ok(())
    }
}
