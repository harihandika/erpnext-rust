//! Controller master sederhana modul ini. Port langsung dari controller Python masing-masing.

use frappe_core::document::Controller;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::{Ctx, Error, Result};

use crate::{Operation, WorkstationOperatingComponent};

impl Controller for Operation {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if self.description.as_deref().unwrap_or("").is_empty() {
            self.description = Some(self.base.name.clone());
        }
        let mut seen: Vec<&str> = Vec::new();
        for row in &self.sub_operations {
            let operation = row.operation.as_deref().unwrap_or("");
            if seen.contains(&operation) {
                return Err(Error::validation(format!(
                    "The operation {operation} cannot be added multiple times"
                )));
            }
            if self.base.name == operation {
                return Err(Error::validation(format!(
                    "The operation {operation} cannot be its own sub-operation"
                )));
            }
            seen.push(operation);
        }
        self.total_operation_time = self.sub_operations.iter().map(|r| r.time_in_mins).sum();
        Ok(())
    }
}

impl Controller for WorkstationOperatingComponent {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut companies: Vec<&str> = Vec::new();
        for (i, row) in self.accounts.iter().enumerate() {
            let company = row.company.as_deref().unwrap_or("");
            if companies.contains(&company) {
                return Err(Error::validation(format!(
                    "Row #{}: Company {company} already has an expense account",
                    i + 1
                )));
            }
            companies.push(company);
        }
        for (i, row) in self.accounts.iter().enumerate() {
            let Some(name) = row.expense_account.as_deref().filter(|a| !a.is_empty()) else {
                continue;
            };
            let found = ctx.store.find("Account", &[("name", Value::from(name))])?;
            let Some(account) = found.first() else {
                continue;
            };
            let text = |key: &str| account.get(key).and_then(Value::as_str).unwrap_or("");
            let company = row.company.as_deref().unwrap_or("");
            if account.get("is_group").is_some_and(|v| cint(v, 0) != 0)
                || text("root_type") != "Expense"
                || text("company") != company
            {
                return Err(Error::validation(format!(
                    "Row #{}: Account {name} must be an Expense ledger account of company {company}",
                    i + 1
                )));
            }
        }
        Ok(())
    }
}
