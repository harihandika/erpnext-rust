//! Controller master akuntansi: Account, Cost Center, Fiscal Year, Accounting Period, dan master sederhana
//! (ACC-02). Port `erpnext/accounts/doctype/*/*.py`.
//!
//! Belum: sinkron akun ke company anak, cek saldo (`balance_must_be` saat simpan master), laporan Period Closing
//! Voucher, rename dengan nomor akun.

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::{Months, NaiveDate};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::method::Method;
use frappe_core::nestedset;
use frappe_core::num::{Rounding, cint, rounded};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Perm, Registry, Result, permissions};

use crate::*;

fn set(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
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

/// Baris `Company`; company wajib ada.
pub(crate) fn company_row(ctx: &mut Ctx<'_>, company: &str) -> Result<Row> {
    store::get(ctx.store, "Company", company)?.ok_or_else(|| Error::not_found("Company", company))
}

fn has_rows(ctx: &mut Ctx<'_>, doctype: &str, filters: &[(&str, Value)]) -> Result<bool> {
    Ok(ctx.registry.has(doctype) && !ctx.store.find(doctype, filters)?.is_empty())
}

/// `get_autoname_with_number`: `nomor - judul - SINGKATAN`.
pub fn name_with_number(
    ctx: &mut Ctx<'_>,
    number: Option<&str>,
    title: &str,
    company: &str,
) -> Result<String> {
    let abbr = company_row(ctx, company)
        .ok()
        .map(|c| text(&c, "abbr").to_string());
    let Some(abbr) = abbr.filter(|a| !a.is_empty()) else {
        return throw(format!("Company {company} does not exist or has no abbreviation"));
    };
    let mut parts = vec![title.trim().to_string(), abbr];
    if let Some(number) = number.map(str::trim).filter(|n| !n.is_empty()) {
        parts.insert(0, number.to_string());
    }
    Ok(parts.join(" - "))
}

const SAME_TYPE_NOT_ALLOWED: &[&str] = &[
    "Direct Income",
    "Indirect Income",
    "Current Asset",
    "Current Liability",
    "Direct Expense",
    "Indirect Expense",
];

impl Account {
    fn parent_row(&self, ctx: &mut Ctx<'_>) -> Result<Option<Row>> {
        match set(&self.parent_account) {
            Some(parent) => store::get(ctx.store, Self::DOCTYPE, parent),
            None => Ok(None),
        }
    }

    fn gl_exists(&self, ctx: &mut Ctx<'_>) -> Result<bool> {
        has_rows(
            ctx,
            "GL Entry",
            &[("account", Value::from(self.base.name.as_str()))],
        )
    }

    /// `validate_default_accounts_in_company`: akun yang dipakai sebagai default Company tidak boleh dinonaktifkan.
    fn check_company_defaults(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company = company_row(ctx, set(&self.company).unwrap_or(""))?;
        let used = company
            .iter()
            .find(|(k, v)| k.ends_with("_account") && v.as_str() == Some(self.base.name.as_str()));
        if let Some((field, _)) = used {
            let action = if self.disabled {
                "disabled"
            } else {
                "converted to Group"
            };
            return throw(format!(
                "Account {} cannot be {action} as it is already set as {field} for {}.",
                self.base.name,
                text(&company, "name")
            ));
        }
        Ok(())
    }
}

impl Controller for Account {
    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let title = self.account_name.clone().unwrap_or_default();
        let company = self.company.clone().unwrap_or_default();
        self.base.name = name_with_number(ctx, set(&self.account_number), &title, &company)?;
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let previous = document::previous(ctx, &*self)?;
        let name = self.base.name.clone();
        let parent = self.parent_row(ctx)?;
        // validate_parent
        if let Some(parent_name) = set(&self.parent_account) {
            let Some(row) = &parent else {
                return throw(format!(
                    "Account {name}: Parent account {parent_name} does not exist"
                ));
            };
            if parent_name == name {
                return throw(format!(
                    "Account {name}: You can not assign itself as parent account"
                ));
            }
            if !flag(row, "is_group") {
                return throw(format!(
                    "Account {name}: Parent account {parent_name} can not be a ledger"
                ));
            }
            if Some(text(row, "company")) != set(&self.company) {
                return throw(format!(
                    "Account {name}: Parent account {parent_name} does not belong to company: {}",
                    set(&self.company).unwrap_or("")
                ));
            }
        }
        if let (Some(row), Some(kind)) = (&parent, set(&self.account_type)) {
            if SAME_TYPE_NOT_ALLOWED.contains(&kind) && text(row, "account_type") == kind {
                return throw(format!("Only Parent can be of type {kind}"));
            }
        }
        // validate_root_details
        if previous
            .as_ref()
            .is_some_and(|p| set(&p.parent_account).is_none())
        {
            return Err(Error::validation_kind(
                "RootNotEditable",
                "Root cannot be edited.",
            ));
        }
        if set(&self.parent_account).is_none() && !self.is_group {
            return throw(format!("The root account {name} must be a group"));
        }
        // validate_account_number
        if let Some(number) = set(&self.account_number) {
            let company = set(&self.company).unwrap_or("");
            let same = ctx.store.find(
                Self::DOCTYPE,
                &[
                    ("account_number", Value::from(number)),
                    ("company", Value::from(company)),
                ],
            )?;
            if let Some(other) = same.iter().map(|r| text(r, "name")).find(|n| *n != name) {
                return throw(format!("Account Number {number} already used in account {other}"));
            }
        }
        if let Some(previous) = &previous {
            // validate_disabled
            if previous.disabled != self.disabled && self.disabled {
                self.check_company_defaults(ctx)?;
            }
            // validate_group_or_ledger
            if previous.is_group != self.is_group {
                if self.gl_exists(ctx)? {
                    return throw("Account with existing transaction cannot be converted to ledger");
                }
                if self.is_group {
                    if set(&self.account_type).is_some() {
                        return throw("Cannot covert to Group because Account Type is selected.");
                    }
                    self.check_company_defaults(ctx)?;
                } else if has_rows(
                    ctx,
                    Self::DOCTYPE,
                    &[("parent_account", Value::from(name.as_str()))],
                )? {
                    return throw("Account with child nodes cannot be set as ledger");
                }
            }
        }
        // set_root_and_report_type
        if let Some(row) = &parent {
            for (field, value) in [
                ("report_type", &mut self.report_type),
                ("root_type", &mut self.root_type),
            ] {
                if !text(row, field).is_empty() {
                    *value = Some(text(row, field).to_string());
                }
            }
        }
        if set(&self.root_type).is_some() && set(&self.report_type).is_none() {
            let balance = matches!(set(&self.root_type), Some("Asset" | "Liability" | "Equity"));
            self.report_type = Some(
                if balance {
                    "Balance Sheet"
                } else {
                    "Profit and Loss"
                }
                .into(),
            );
        }
        // validate_frozen_accounts_modifier
        if previous
            .as_ref()
            .is_some_and(|p| p.freeze_account != self.freeze_account)
        {
            let company = company_row(ctx, set(&self.company).unwrap_or(""))?;
            let role = text(&company, "role_allowed_for_frozen_entries").to_string();
            let user = ctx.user.clone();
            if role.is_empty() || !permissions::roles(ctx, &user)?.contains(&role) {
                return throw("You are not authorized to set Frozen value");
            }
        }
        // validate_account_currency
        if set(&self.account_currency).is_none() {
            let company = company_row(ctx, set(&self.company).unwrap_or(""))?;
            self.account_currency = Some(text(&company, "default_currency").to_string());
        }
        if ctx.registry.has("GL Entry") {
            let entries = ctx
                .store
                .find("GL Entry", &[("account", Value::from(name.as_str()))])?;
            let other = entries.iter().any(|e| {
                !flag(e, "is_cancelled")
                    && !text(e, "account_currency").is_empty()
                    && Some(text(e, "account_currency")) != set(&self.account_currency)
            });
            if other {
                return throw("Currency can not be changed after making entries using some other currency");
            }
        }
        nestedset::validate_parent(ctx, self)
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // Perubahan report/root type akun grup diteruskan ke keturunannya.
        let changed: Vec<(&str, Option<String>)> = match document::previous(ctx, &*self)? {
            Some(p) if self.is_group => [
                ("report_type", p.report_type, self.report_type.clone()),
                ("root_type", p.root_type, self.root_type.clone()),
            ]
            .into_iter()
            .filter(|(_, old, new)| old != new)
            .map(|(field, _, new)| (field, new))
            .collect(),
            _ => Vec::new(),
        };
        nestedset::on_update(ctx, self)?;
        if changed.is_empty() {
            return Ok(());
        }
        for child in nestedset::descendants_of(ctx, Self::DOCTYPE, &self.base.name)? {
            let values: Vec<(&str, Value)> = changed
                .iter()
                .map(|(f, v)| (*f, v.clone().map_or(Value::Null, Value::from)))
                .collect();
            store::set_value(ctx.store, Self::DOCTYPE, &child, &values)?;
        }
        Ok(())
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.gl_exists(ctx)? {
            return throw("Account with existing transaction can not be deleted");
        }
        nestedset::on_trash(ctx, self)
    }
}

impl Controller for CostCenter {
    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let title = self.cost_center_name.clone().unwrap_or_default();
        let company = self.company.clone().unwrap_or_default();
        self.base.name = name_with_number(ctx, set(&self.cost_center_number), &title, &company)?;
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let name = self.base.name.clone();
        if let Some(previous) = document::previous(ctx, &*self)? {
            if self.company != previous.company {
                return throw("Company cannot be changed for an existing Cost Center");
            }
            if self.is_group != previous.is_group {
                let used = has_rows(ctx, "GL Entry", &[("cost_center", Value::from(name.as_str()))])?;
                if self.is_group && used {
                    return throw("Cost Center with existing transactions can not be converted to group");
                }
                if !self.is_group {
                    let children = [("parent_cost_center", Value::from(name.as_str()))];
                    if has_rows(ctx, Self::DOCTYPE, &children)? {
                        return throw("Cannot convert Cost Center to ledger as it has child nodes");
                    }
                    if used {
                        return throw(
                            "Cost Center with existing transactions can not be converted to ledger",
                        );
                    }
                }
            }
        }
        let is_root = self.cost_center_name == self.company;
        match (is_root, set(&self.parent_cost_center)) {
            (false, None) => return throw("Please enter parent cost center"),
            (true, Some(_)) => return throw("Root cannot have a parent cost center"),
            _ => {}
        }
        if let Some(parent) = set(&self.parent_cost_center) {
            let row = store::get(ctx.store, Self::DOCTYPE, parent)?;
            if !row.as_ref().is_some_and(|r| flag(r, "is_group")) {
                return throw(format!(
                    "{parent} is not a group node. Please select a group node as parent cost center"
                ));
            }
            if row.as_ref().map(|r| text(r, "company")) != set(&self.company) {
                return throw("Parent Cost Center must belong to the same Company");
            }
        }
        nestedset::validate_parent(ctx, self)
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::on_update(ctx, self)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::on_trash(ctx, self)
    }
}

fn overlaps(a: (Option<NaiveDate>, Option<NaiveDate>), b: (&str, &str)) -> bool {
    let parse = |t: &str| NaiveDate::parse_from_str(t, "%Y-%m-%d").ok();
    let (Some(from), Some(to), Some(start), Some(end)) = (a.0, a.1, parse(b.0), parse(b.1)) else {
        return false;
    };
    start <= to && end >= from
}

impl Controller for FiscalYear {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let (Some(start), Some(end)) = (self.year_start_date, self.year_end_date) else {
            return Ok(()); // field wajib dicek pipeline
        };
        if end < start {
            return Err(Error::validation_kind(
                "InvalidDates",
                "Year End Date cannot be before Year Start Date",
            ));
        }
        if !self.is_short_year {
            let expected = start
                .checked_add_months(Months::new(12))
                .and_then(|d| d.pred_opt());
            if Some(end) != expected {
                return Err(Error::validation_kind(
                    "InvalidDates",
                    "Fiscal Year End Date should be one year after Fiscal Year Start Date",
                ));
            }
        }
        let name = if self.base.name.is_empty() {
            self.year.clone().unwrap_or_default()
        } else {
            self.base.name.clone()
        };
        let mine: Vec<&str> = self.companies.iter().filter_map(|c| set(&c.company)).collect();
        for other in ctx.store.find(Self::DOCTYPE, &[])? {
            let other_name = text(&other, "name");
            let dates = (text(&other, "year_start_date"), text(&other, "year_end_date"));
            if other_name == name || !overlaps((Some(start), Some(end)), dates) {
                continue;
            }
            let companies = ctx
                .store
                .find(FiscalYearCompany::DOCTYPE, &[("parent", Value::from(other_name))])?;
            let clash = (mine.is_empty() && companies.is_empty())
                || companies.iter().any(|c| mine.contains(&text(c, "company")));
            if clash {
                return Err(Error::validation_kind(
                    "NameError",
                    format!(
                        "Year start date or end date is overlapping with {other_name}. To avoid please set company"
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// `get_fiscal_year(date, company)`: `(nama, mulai, akhir)` tahun buku aktif yang memuat `date`. Tahun yang
/// menyebut `company` didahulukan; tahun tanpa daftar company berlaku untuk semua.
pub fn get_fiscal_year(
    ctx: &mut Ctx<'_>,
    date: NaiveDate,
    company: Option<&str>,
) -> Result<(String, NaiveDate, NaiveDate)> {
    let parse = |t: &str| NaiveDate::parse_from_str(t, "%Y-%m-%d").ok();
    let mut found: Vec<(bool, NaiveDate, NaiveDate, String)> = Vec::new();
    for year in ctx
        .store
        .find(FiscalYear::DOCTYPE, &[("disabled", Value::from(0))])?
    {
        let (Some(start), Some(end)) = (
            parse(text(&year, "year_start_date")),
            parse(text(&year, "year_end_date")),
        ) else {
            continue;
        };
        if date < start || date > end {
            continue;
        }
        let name = text(&year, "name").to_string();
        let companies = ctx.store.find(
            FiscalYearCompany::DOCTYPE,
            &[("parent", Value::from(name.as_str()))],
        )?;
        let named = company.is_some_and(|c| companies.iter().any(|r| text(r, "company") == c));
        if company.is_some() && !companies.is_empty() && !named {
            continue;
        }
        found.push((named, start, end, name));
    }
    found.sort_by_key(|y| std::cmp::Reverse((y.0, y.1)));
    match found.into_iter().next() {
        Some((_, start, end, name)) => Ok((name, start, end)),
        None => {
            let company = company.map(|c| format!(" for {c}")).unwrap_or_default();
            Err(Error::validation_kind(
                "FiscalYearError",
                format!(
                    "Date {} is not in any active Fiscal Year{company}",
                    date.format("%d-%m-%Y")
                ),
            ))
        }
    }
}

/// `period_closing_doctypes` di hooks.py.
pub const PERIOD_CLOSING_DOCTYPES: [&str; 18] = [
    "Sales Invoice",
    "Purchase Invoice",
    "Journal Entry",
    "Bank Clearance",
    "Stock Entry",
    "Dunning",
    "Invoice Discounting",
    "Payment Entry",
    "Period Closing Voucher",
    "Process Deferred Accounting",
    "Asset",
    "Asset Capitalization",
    "Asset Repair",
    "Delivery Note",
    "Landed Cost Voucher",
    "Purchase Receipt",
    "Stock Reconciliation",
    "Subcontracting Receipt",
];

/// `get_doctypes_for_closing`: baris `closed_documents` untuk DocType yang terdaftar.
pub fn doctypes_for_closing(ctx: &Ctx<'_>) -> Vec<ClosedDocument> {
    PERIOD_CLOSING_DOCTYPES
        .iter()
        .filter(|doctype| ctx.registry.has(doctype))
        .map(|doctype| ClosedDocument {
            document_type: Some((*doctype).to_string()),
            closed: true,
            ..ClosedDocument::default()
        })
        .collect()
}

/// Endpoint Accounting Period (ACC-09-008).
pub fn register_methods(reg: &mut Registry) {
    reg.whitelist(
        "erpnext.accounts.doctype.accounting_period.accounting_period.get_doctypes_for_closing",
        Method::new(|ctx: &mut Ctx<'_>, _: Row| {
            permissions::check(ctx, AccountingPeriod::DOCTYPE, Perm::Read, None)?;
            Ok(doctypes_for_closing(ctx)
                .into_iter()
                .map(|d| json!({"document_type": d.document_type, "closed": i64::from(d.closed)}))
                .collect::<Vec<_>>())
        }),
    );
    reg.whitelist(
        "erpnext.accounts.doctype.accounting_dimension.accounting_dimension.disable_dimension",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            permissions::check(ctx, "Accounting Dimension", Perm::Write, None)?;
            disable_dimension(ctx, args.get("doc").unwrap_or(&Value::Null))?;
            Ok(Value::Null)
        }),
    );
}

/// `toggle_disabling` (sinkron): field dimensi pada dokumen dibuat baca-saja saat dimensinya nonaktif.
fn disable_dimension(ctx: &mut Ctx<'_>, doc: &Value) -> Result<()> {
    let doc = match doc {
        Value::String(text) => frappe_core::meta::serde_json::from_str(text)?,
        other => other.clone(),
    };
    let get = |key: &str| doc.get(key).and_then(Value::as_str).unwrap_or("");
    let (fieldname, target) = (get("fieldname"), get("document_type"));
    if fieldname.is_empty() || target.is_empty() || !ctx.registry.has("Custom Field") {
        return Ok(());
    }
    let read_only = doc.get("disabled").map_or(0, |v| cint(v, 0)).min(1);
    let filters = [("fieldname", Value::from(fieldname))];
    for row in ctx.store.find("Custom Field", &filters)? {
        if text(&row, "options") == target {
            let values = [("read_only", Value::from(read_only))];
            store::set_value(ctx.store, "Custom Field", text(&row, "name"), &values)?;
        }
    }
    Ok(())
}

impl Controller for AccountingPeriod {
    fn before_insert(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.closed_documents.is_empty() {
            self.closed_documents = doctypes_for_closing(ctx);
        }
        Ok(())
    }

    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company = company_row(ctx, set(&self.company).unwrap_or(""))?;
        self.base.name = format!(
            "{} - {}",
            self.period_name.as_deref().unwrap_or(""),
            text(&company, "abbr")
        );
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.start_date > self.end_date {
            return throw("Start Date cannot be after End Date");
        }
        if let Some(end) = self.end_date.filter(|d| *d > ctx.now().date()) {
            return throw(format!(
                "Accounting Period cannot be created for a future date. End Date {} is after today.",
                end.format("%d-%m-%Y")
            ));
        }
        if self.disabled {
            return Ok(());
        }
        let company = set(&self.company).unwrap_or("");
        for other in ctx
            .store
            .find(Self::DOCTYPE, &[("company", Value::from(company))])?
        {
            let dates = (text(&other, "start_date"), text(&other, "end_date"));
            if text(&other, "name") != self.base.name
                && !flag(&other, "disabled")
                && overlaps((self.start_date, self.end_date), dates)
            {
                return Err(Error::validation_kind(
                    "OverlapError",
                    format!("Accounting Period overlaps with {}", text(&other, "name")),
                ));
            }
        }
        Ok(())
    }
}

impl Controller for ModeOfPayment {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // validate_accounts
        for (i, entry) in self.accounts.iter().enumerate() {
            let account_name = set(&entry.default_account).unwrap_or("");
            let company = set(&entry.company).unwrap_or("");
            let account = store::get(ctx.store, Account::DOCTYPE, account_name)?;
            let Some(account) = account.filter(|a| text(a, "company") == company) else {
                return throw(format!(
                    "Account {account_name} does not match with Company {company} in Mode of Account: {}",
                    self.base.name
                ));
            };
            let kind = text(&account, "account_type");
            if flag(&account, "is_group") || !matches!(kind, "Bank" | "Cash" | "Receivable") {
                return throw(format!(
                    "Row {}: Account {account_name} must be a ledger account of type Bank, Cash or Receivable.",
                    i + 1
                ));
            }
            if flag(&account, "disabled") {
                return throw(format!("Row {}: Account {account_name} is disabled.", i + 1));
            }
        }
        // validate_repeating_companies
        let mut companies: Vec<&Option<String>> = self.accounts.iter().map(|a| &a.company).collect();
        companies.sort();
        companies.dedup();
        if companies.len() != self.accounts.len() {
            return throw("Same Company is entered more than once");
        }
        // validate_pos_mode_of_payment
        if !self.enabled && ctx.registry.has("POS Payment Method") {
            let mut profiles: Vec<String> = ctx
                .store
                .find(
                    "POS Payment Method",
                    &[
                        ("parenttype", Value::from("POS Profile")),
                        ("mode_of_payment", Value::from(self.base.name.as_str())),
                    ],
                )?
                .iter()
                .map(|r| text(r, "parent").to_string())
                .collect();
            profiles.sort();
            profiles.dedup();
            if !profiles.is_empty() {
                return throw(format!(
                    "POS Profile {} contains Mode of Payment {}. Please remove them to disable this mode.",
                    profiles.join(", "),
                    self.base.name
                ));
            }
        }
        Ok(())
    }
}

fn hundred(total: Decimal) -> bool {
    round_dp(total, 2) == Decimal::ONE_HUNDRED
}

fn round_dp(value: Decimal, places: u32) -> Decimal {
    rounded(value, places, Rounding::BankersLegacy)
}

impl Controller for MonthlyDistribution {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        let total: Decimal = self.percentages.iter().map(|d| d.percentage_allocation).sum();
        if !hundred(total) {
            return throw(format!(
                "Percentage Allocation should be equal to 100% ({}%)",
                round_dp(total, 2).normalize()
            ));
        }
        Ok(())
    }
}

impl Controller for PaymentTermsTemplate {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if !hundred(self.terms.iter().map(|t| t.invoice_portion).sum()) {
            return throw("Combined invoice portion must equal 100%");
        }
        let mut seen = Vec::new();
        for (i, term) in self.terms.iter().enumerate() {
            if self.allocate_payment_based_on_payment_terms && set(&term.payment_term).is_none() {
                return throw(format!("Row {}: Payment Term is mandatory", i + 1));
            }
            let info = (
                &term.payment_term,
                term.credit_days,
                term.credit_months,
                &term.due_date_based_on,
            );
            if seen.contains(&info) {
                return throw(format!(
                    "The Payment Term at row {} is possibly a duplicate.",
                    i + 1
                ));
            }
            seen.push(info);
        }
        Ok(())
    }
}

impl Controller for PartyLink {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let primary_role = set(&self.primary_role).unwrap_or("");
        let secondary_role = set(&self.secondary_role).unwrap_or("");
        let primary = set(&self.primary_party).unwrap_or("");
        let secondary = set(&self.secondary_party).unwrap_or("");
        if !matches!(primary_role, "Customer" | "Supplier") {
            return throw(
                "Allowed primary roles are 'Customer' and 'Supplier'. Please select one of these roles only.",
            );
        }
        // Tidak seperti Python, dokumen ini sendiri dikecualikan agar bisa disimpan ulang.
        let mut others = |filters: &[(&str, Value)]| -> Result<Option<Row>> {
            Ok(ctx
                .store
                .find(Self::DOCTYPE, filters)?
                .into_iter()
                .find(|r| text(r, "name") != self.base.name))
        };
        let pair = [
            ("primary_party", Value::from(primary)),
            ("secondary_party", Value::from(secondary)),
        ];
        if others(&pair)?.is_some() {
            return throw(format!(
                "{primary_role} {primary} is already linked with {secondary_role} {secondary}"
            ));
        }
        if let Some(link) = others(&[("primary_party", Value::from(secondary))])? {
            return throw(format!(
                "{secondary_role} {secondary} is already linked with another {}",
                text(&link, "primary_role")
            ));
        }
        if let Some(link) = others(&[("secondary_party", Value::from(primary))])? {
            return throw(format!(
                "{primary_role} {primary} is already linked with another {}",
                text(&link, "primary_role")
            ));
        }
        Ok(())
    }
}

impl Controller for AccountClosingBalance {}
impl Controller for BankAccountSubtype {}
impl Controller for BankAccountType {}
impl Controller for FinanceBook {}
impl Controller for PaymentTerm {}
impl Controller for ShareType {}
impl Controller for TaxCategory {}
