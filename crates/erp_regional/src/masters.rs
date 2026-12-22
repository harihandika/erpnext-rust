//! South Africa dan UAE VAT Settings (REG-02-003, REG-02-004).

use frappe_core::document::{self, Controller};
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::{Ctx, Error, Result};

use crate::{SouthAfricaVatSettings, UaeVatSettings};

fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

fn check_region(ctx: &mut Ctx<'_>, company: &str, country: &str) -> Result<()> {
    if company.is_empty() {
        return Ok(());
    }
    let found = ctx.store.find("Company", &[("name", Value::from(company))])?;
    let region = found
        .first()
        .and_then(|r| r.get("country"))
        .and_then(Value::as_str);
    if region != Some(country) {
        return Err(Error::validation(format!(
            "Company {company} is not in {country}."
        )));
    }
    Ok(())
}

fn check_accounts(ctx: &mut Ctx<'_>, company: &str, accounts: &[&str]) -> Result<()> {
    let mut seen: Vec<&str> = Vec::new();
    for (i, &account) in accounts.iter().enumerate() {
        let idx = i + 1;
        if account.is_empty() {
            return Err(Error::validation(format!("Row #{idx}: Account is mandatory")));
        }
        if seen.contains(&account) {
            return Err(Error::validation(format!(
                "Row #{idx}: Account {account} is added more than once"
            )));
        }
        let found = ctx.store.find("Account", &[("name", Value::from(account))])?;
        let row = found.first();
        if row.and_then(|r| r.get("company")).and_then(Value::as_str) != Some(company) {
            return Err(Error::validation(format!(
                "Row #{idx}: Account {account} does not belong to company {company}"
            )));
        }
        if row
            .and_then(|r| r.get("is_group"))
            .is_some_and(|v| cint(v, 0) != 0)
        {
            return Err(Error::validation(format!(
                "Row #{idx}: Account {account} is a group account"
            )));
        }
        seen.push(account);
    }
    Ok(())
}

impl Controller for SouthAfricaVatSettings {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company = s(&self.company).to_string();
        let previous = document::previous(ctx, &*self)?;
        if previous.is_some_and(|p| s(&p.company) != company) {
            return Err(Error::validation(format!(
                "Company cannot be changed, create South Africa VAT Settings for {company} instead"
            )));
        }
        check_region(ctx, &company, "South Africa")?;
        let accounts: Vec<&str> = self.vat_accounts.iter().map(|r| s(&r.account)).collect();
        check_accounts(ctx, &company, &accounts)
    }
}

impl Controller for UaeVatSettings {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company = s(&self.company).to_string();
        check_region(ctx, &company, "United Arab Emirates")?;
        let accounts: Vec<&str> = self.uae_vat_accounts.iter().map(|r| s(&r.account)).collect();
        check_accounts(ctx, &company, &accounts)
    }
}
