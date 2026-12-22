//! Controller master data Setup (SET-02). Port `erpnext/setup/doctype/*/*.py`.
//!
//! Cek yang membaca master modul lain (Account, Customer, Sales Team, GL Entry, ...) dijalankan bila DocType
//! itu terdaftar di registri.
//!
//! Belum: template Jinja Terms and Conditions, hari libur nasional Holiday List (pustaka `holidays`), halaman web
//! Sales Partner, `validate_party_account_rows` untuk akun nonaktif di modul Accounts yang belum diport.

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::{Datelike, Duration, NaiveDate, Weekday};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::nestedset;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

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

fn exists(ctx: &mut Ctx<'_>, doctype: &str, filters: &[(&str, Value)]) -> Result<bool> {
    Ok(ctx.registry.has(doctype) && !ctx.store.find(doctype, filters)?.is_empty())
}

fn lookup(ctx: &mut Ctx<'_>, doctype: &str, name: &str, field: &str) -> Result<Option<Value>> {
    if !ctx.registry.has(doctype) {
        return Ok(None);
    }
    Ok(store::get(ctx.store, doctype, name)?.and_then(|mut r| r.remove(field)))
}

/// `set_root_as_default_parent`.
fn root_as_parent(ctx: &mut Ctx<'_>, doctype: &str, name: &str, parent: &mut Option<String>) -> Result<()> {
    if set(parent).is_none() {
        let root = nestedset::root_of(ctx, doctype)?;
        if root.as_deref() != Some(name) {
            *parent = root;
        }
    }
    Ok(())
}

/// `validate_targets` dan cek "qty atau amount wajib".
fn validate_targets(targets: &[TargetDetail]) -> Result<()> {
    let mut seen = Vec::new();
    for t in targets {
        if t.target_qty < Decimal::ZERO || t.target_amount < Decimal::ZERO {
            return throw(format!(
                "Row {}: Target Qty and Target Amount cannot be negative",
                t.base.idx
            ));
        }
        let key = (t.fiscal_year.clone(), set(&t.item_group).map(str::to_string));
        if seen.contains(&key) {
            return throw(format!(
                "Row {}: A target already exists for this fiscal year and item group.",
                t.base.idx
            ));
        }
        seen.push(key);
    }
    Ok(())
}

fn require_target_value(targets: &[TargetDetail], message: &str) -> Result<()> {
    if targets
        .iter()
        .any(|t| t.target_qty.is_zero() && t.target_amount.is_zero())
    {
        return throw(message);
    }
    Ok(())
}

/// `validate_party_account_rows` dan cek mata uang akun piutang/utang vs akun uang muka.
fn validate_party_accounts(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
    rows: &[Value],
    kind: &str,
) -> Result<()> {
    let mut companies = Vec::new();
    for row in rows.iter().filter_map(Value::as_object) {
        let company = text(row, "company").to_string();
        if companies.contains(&company) {
            return Err(Error::validation_kind(
                "DuplicatePartyAccountError",
                format!("There can only be 1 Account per Company in {doctype} {name}"),
            ));
        }
        companies.push(company.clone());
        let mut currencies = Vec::new();
        for field in ["account", "advance_account"] {
            let account = text(row, field);
            if account.is_empty() || !ctx.registry.has("Account") {
                continue;
            }
            let account_row = store::get(ctx.store, "Account", account)?.unwrap_or_default();
            if text(&account_row, "company") != company {
                return throw(format!(
                    "The Account {account} does not belong to the company {company}"
                ));
            }
            let flag = |k: &str| {
                account_row
                    .get(k)
                    .is_some_and(|v| frappe_core::num::cint(v, 0) != 0)
            };
            if flag("is_group") {
                return throw(format!(
                    "You selected the account group {account}. Please select a single account."
                ));
            }
            if flag("disabled") {
                return throw(format!("Account {account} is disabled"));
            }
            currencies.push(text(&account_row, "account_currency").to_string());
        }
        if let [first, second] = currencies.as_slice() {
            if !first.is_empty() && !second.is_empty() && first != second {
                return throw(format!(
                    "Both {kind} Account: {} and Advance Account: {} must be of same currency for company: {company}",
                    text(row, "account"),
                    text(row, "advance_account"),
                ));
            }
        }
    }
    Ok(())
}

/// `validate_item_defaults`.
fn validate_item_defaults(ctx: &mut Ctx<'_>, rows: &[ItemDefault]) -> Result<()> {
    let rows = rows
        .iter()
        .map(|r| match serde_json::to_value(r)? {
            Value::Object(row) => Ok(row),
            _ => Err(Error::validation("row must serialize to an object")),
        })
        .collect::<Result<Vec<Row>>>()?;
    let mut companies: Vec<&str> = rows.iter().map(|r| text(r, "company")).collect();
    companies.sort_unstable();
    companies.dedup();
    if companies.len() != rows.len() {
        return throw("Cannot set multiple Item Defaults for a company.");
    }
    if !ctx.registry.has("Item Default") {
        return Ok(());
    }
    let links: Vec<(String, String)> = ctx
        .doctype("Item Default")?
        .fields
        .iter()
        .filter_map(|f| {
            let target = f.options.clone()?;
            matches!(target.as_str(), "Warehouse" | "Cost Center" | "Account")
                .then(|| (target, f.fieldname.clone()))
        })
        .collect();
    for row in &rows {
        for (doctype, field) in &links {
            let value = text(row, field);
            if value.is_empty() {
                continue;
            }
            let company = lookup(ctx, doctype, value, "company")?;
            let company = company.as_ref().and_then(Value::as_str).unwrap_or("");
            if !company.is_empty() && company != text(row, "company") {
                return throw(format!(
                    "{doctype} {value} does not belong to Company {}. Please select valid {doctype}.",
                    text(row, "company")
                ));
            }
        }
    }
    Ok(())
}

impl Controller for Branch {}
impl Controller for Designation {}
impl Controller for Incoterm {}
impl Controller for QuotationLostReason {}

impl Controller for Brand {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        validate_item_defaults(ctx, &self.brand_defaults)
    }
}

impl Controller for Uom {
    fn before_rename(
        &mut self,
        ctx: &mut Ctx<'_>,
        old: &str,
        new: &str,
        merge: bool,
    ) -> Result<Option<String>> {
        if !merge || !ctx.registry.has("UOM Conversion Detail") {
            return Ok(None);
        }
        let uses = |ctx: &mut Ctx<'_>, uom: &str| -> Result<Vec<String>> {
            Ok(ctx
                .store
                .find(
                    "UOM Conversion Detail",
                    &[("parenttype", Value::from("Item")), ("uom", Value::from(uom))],
                )?
                .iter()
                .map(|r| text(r, "parent").to_string())
                .collect())
        };
        let with_new = uses(ctx, new)?;
        if let Some(item) = uses(ctx, old)?.into_iter().find(|i| with_new.contains(i)) {
            return throw(format!(
                "Cannot merge Unit of Measure {old} into {new} because Item {item} uses both."
            ));
        }
        Ok(None)
    }
}

/// `validate_uoms_are_enabled`.
pub fn validate_uoms_are_enabled(ctx: &mut Ctx<'_>, uoms: &[&str]) -> Result<()> {
    let mut disabled: Vec<&str> = Vec::new();
    for &uom in uoms.iter().filter(|u| !u.is_empty()) {
        let off =
            lookup(ctx, Uom::DOCTYPE, uom, "enabled")?.is_some_and(|v| frappe_core::num::cint(&v, 1) == 0);
        if off && !disabled.contains(&uom) {
            disabled.push(uom);
        }
    }
    if disabled.is_empty() {
        return Ok(());
    }
    throw(format!("Unit of Measure {} is disabled.", disabled.join(", ")))
}

impl Controller for UomConversionFactor {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.value <= Decimal::ZERO {
            return throw("Value must be greater than zero.");
        }
        if self.from_uom == self.to_uom {
            return throw("From UOM and To UOM must be different.");
        }
        let pair = [set(&self.from_uom), set(&self.to_uom)];
        let category = set(&self.category).unwrap_or("");
        let duplicate = ctx
            .store
            .find(Self::DOCTYPE, &[("category", Value::from(category))])?
            .iter()
            .any(|r| {
                let (from, to) = (Some(text(r, "from_uom")), Some(text(r, "to_uom")));
                text(r, "name") != self.base.name
                    && ((from == pair[0] && to == pair[1]) || (from == pair[1] && to == pair[0]))
            });
        if duplicate {
            return throw("A conversion factor already exists between these UOMs.");
        }
        Ok(())
    }
}

impl Controller for CurrencyExchange {
    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let date = *self.date.get_or_insert_with(|| ctx.now().date());
        let purpose = match (self.for_buying, self.for_selling) {
            (false, true) => "Selling",
            (true, false) => "Buying",
            _ => "Selling-Buying",
        };
        self.base.name = format!(
            "{}-{}-{}-{purpose}",
            date.format("%Y-%m-%d"),
            set(&self.from_currency).unwrap_or("None"),
            set(&self.to_currency).unwrap_or("None"),
        );
        Ok(())
    }

    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if self.exchange_rate <= Decimal::ZERO {
            return throw("Value of Exchange Rate must be greater than 0");
        }
        if self.from_currency == self.to_currency {
            return throw("From Currency and To Currency cannot be same");
        }
        if !self.for_buying && !self.for_selling {
            return throw("Currency Exchange must be applicable for Buying or for Selling.");
        }
        Ok(())
    }
}

const DISCOUNT_BASIS: &[&str] = &[
    "Average Discount",
    "Customerwise Discount",
    "Itemwise Discount",
    "Item Group wise Discount",
];

impl Controller for AuthorizationRule {
    fn before_link_validation(&mut self) {
        let target = match set(&self.based_on) {
            Some("Customerwise Discount") => "Customer",
            Some("Itemwise Discount") => "Item",
            Some("Item Group wise Discount") => "Item Group",
            _ => "",
        };
        self.customer_or_item = Some(target.into());
        if target.is_empty() {
            self.master_name = Some(String::new());
        }
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let based_on = set(&self.based_on).unwrap_or("");
        let discount = DISCOUNT_BASIS.contains(&based_on);
        let transaction = set(&self.transaction).unwrap_or("");
        if set(&self.approving_role).is_none() && set(&self.approving_user).is_none() {
            return throw("Please enter Approving Role or Approving User");
        }
        if set(&self.system_user).is_some() && self.system_user == self.approving_user {
            return throw("Approving User cannot be same as user the rule is Applicable To");
        }
        if set(&self.system_role).is_some() && self.system_role == self.approving_role {
            return throw("Approving Role cannot be same as role the rule is Applicable To");
        }
        if discount
            && matches!(
                transaction,
                "Purchase Order" | "Purchase Receipt" | "Purchase Invoice" | "Stock Entry"
            )
        {
            return throw(format!(
                "Cannot set authorization on basis of Discount for {transaction}"
            ));
        }
        if discount && (self.value < Decimal::ZERO || self.value > Decimal::from(100)) {
            return throw("Discount must be between 0 and 100");
        }
        if based_on == "Customerwise Discount" && set(&self.master_name).is_none() {
            return throw("Customer required for 'Customerwise Discount'");
        }
        // `check_duplicate_entry`: semua penentu sama dan nilai sama.
        let mine = frappe_core::meta::serde_json::to_value(&*self)?;
        let same = ctx.store.find(Self::DOCTYPE, &[])?.into_iter().find(|r| {
            text(r, "name") != self.base.name
                && [
                    "transaction",
                    "based_on",
                    "system_user",
                    "system_role",
                    "approving_user",
                    "approving_role",
                    "to_emp",
                    "to_designation",
                    "master_name",
                    "company",
                ]
                .iter()
                .all(|k| text(r, k) == mine.get(*k).and_then(Value::as_str).unwrap_or(""))
                && frappe_core::num::flt(r.get("value").unwrap_or(&Value::Null)) == self.value
        });
        match same {
            Some(rule) => throw(format!(
                "Duplicate Entry. Please check Authorization Rule {}",
                text(&rule, "name")
            )),
            None => Ok(()),
        }
    }
}

impl Controller for Driver {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if let (Some(issued), Some(expiry)) = (self.issuing_date, self.expiry_date) {
            if expiry < issued {
                return throw("The licence expiry date cannot precede its issuing date.");
            }
        }
        let user_of = |ctx: &mut Ctx<'_>, employee: &str| -> Result<Option<String>> {
            Ok(lookup(ctx, "Employee", employee, "user_id")?
                .and_then(|v| v.as_str().map(str::to_string))
                .filter(|u| !u.is_empty()))
        };
        let employee_user = match set(&self.employee) {
            Some(e) => user_of(ctx, e)?,
            None => None,
        };
        if let Some(user) = employee_user {
            self.user = Some(user);
        } else if let Some(previous) = document::previous(ctx, &*self)? {
            // Karyawan diganti/dikosongkan: user lama milik karyawan itu ikut dilepas.
            let old = set(&previous.employee);
            if old.is_some()
                && previous.employee != self.employee
                && previous.user == self.user
                && user_of(ctx, old.unwrap_or(""))? == self.user
            {
                self.user = None;
            }
        }
        Ok(())
    }
}

impl Controller for EmployeeGroup {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        let mut seen = Vec::new();
        for employee in self.employee_list.iter().filter_map(|r| set(&r.employee)) {
            if seen.contains(&employee) {
                return throw("An employee can only appear once in an Employee Group");
            }
            seen.push(employee);
        }
        Ok(())
    }
}

impl Controller for Vehicle {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if let (Some(start), Some(end)) = (self.start_date, self.end_date) {
            if start > end {
                return throw("Insurance Start date should be less than Insurance End date");
            }
        }
        if self.carbon_check_date.is_some_and(|d| d > ctx.now().date()) {
            return throw("Last carbon check date cannot be a future date");
        }
        Ok(())
    }
}

impl Controller for PartyType {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if document::previous(ctx, &*self)?.is_none()
            || !document::has_value_changed(ctx, &*self, "account_type")?
        {
            return Ok(());
        }
        let filters = [("party_type", Value::from(self.base.name.as_str()))];
        if exists(ctx, "GL Entry", &filters)? {
            return throw(format!(
                "Cannot change Account Type for {} after ledger entries exist",
                self.base.name
            ));
        }
        Ok(())
    }
}

impl Controller for TermsAndConditions {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if !self.disabled && !self.buying && !self.selling {
            return throw("At least one of the Applicable Modules should be selected");
        }
        Ok(())
    }
}

/// `validate_terms_and_conditions`: template harus aktif dan berlaku untuk modul (`selling`/`buying`).
pub fn validate_terms(ctx: &mut Ctx<'_>, template: &str, module: Option<&str>) -> Result<()> {
    let terms: TermsAndConditions = document::get(ctx, template)?;
    if terms.disabled {
        return throw(format!("Terms and Conditions {template} is disabled"));
    }
    let applicable = match module {
        Some("selling") => terms.selling,
        Some("buying") => terms.buying,
        _ => true,
    };
    if !applicable {
        let label = if module == Some("selling") {
            "Selling"
        } else {
            "Buying"
        };
        return throw(format!(
            "Terms and Conditions {template} is not applicable to {label}"
        ));
    }
    Ok(())
}

const WEEKDAYS: [(&str, Weekday); 7] = [
    ("Monday", Weekday::Mon),
    ("Tuesday", Weekday::Tue),
    ("Wednesday", Weekday::Wed),
    ("Thursday", Weekday::Thu),
    ("Friday", Weekday::Fri),
    ("Saturday", Weekday::Sat),
    ("Sunday", Weekday::Sun),
];

impl HolidayList {
    fn update_total(&mut self) {
        self.total_holidays = self
            .holidays
            .iter()
            .map(|h| {
                if h.is_half_day {
                    Decimal::new(5, 1)
                } else {
                    Decimal::ONE
                }
            })
            .sum();
    }

    /// `get_weekly_off_dates`: menambah semua hari libur mingguan dalam rentang yang belum ada.
    pub fn add_weekly_off_dates(&mut self) -> Result<()> {
        let day = set(&self.weekly_off);
        let Some((name, weekday)) = WEEKDAYS.iter().find(|(n, _)| Some(*n) == day) else {
            return throw("Please select weekly off day");
        };
        let (Some(from), Some(to)) = (self.from_date, self.to_date) else {
            return throw("From Date and To Date are required");
        };
        let offset = (7 + weekday.num_days_from_monday() - from.weekday().num_days_from_monday()) % 7;
        let mut date = from + Duration::days(i64::from(offset));
        while date <= to {
            if !self.holidays.iter().any(|h| h.holiday_date == Some(date)) {
                self.holidays.push(Holiday {
                    holiday_date: Some(date),
                    description: Some((*name).to_string()),
                    weekly_off: true,
                    is_half_day: self.is_half_day,
                    ..Holiday::default()
                });
            }
            date += Duration::days(7);
        }
        self.update_total();
        Ok(())
    }
}

impl Controller for HolidayList {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        let (from, to) = (self.from_date, self.to_date);
        if from > to {
            return throw("To Date cannot be before From Date");
        }
        for day in &self.holidays {
            if day.holiday_date < from || day.holiday_date > to {
                let date = day.holiday_date.map(|d| d.format("%d-%m-%Y").to_string());
                return throw(format!(
                    "The holiday on {} is not between From Date and To Date",
                    date.unwrap_or_default()
                ));
            }
        }
        self.update_total();
        let mut seen: Vec<Option<NaiveDate>> = Vec::new();
        for day in &self.holidays {
            if seen.contains(&day.holiday_date) {
                let date = day.holiday_date.map(|d| d.format("%d-%m-%Y").to_string());
                return throw(format!(
                    "Holiday Date {} added multiple times",
                    date.unwrap_or_default()
                ));
            }
            seen.push(day.holiday_date);
        }
        self.holidays.sort_by_key(|h| (h.weekly_off, h.holiday_date));
        for (i, h) in self.holidays.iter_mut().enumerate() {
            h.base.idx = i64::try_from(i + 1).unwrap_or_default();
        }
        Ok(())
    }
}

/// `is_holiday` / `is_half_holiday`.
pub fn is_holiday(ctx: &mut Ctx<'_>, holiday_list: &str, date: NaiveDate, half_day: bool) -> Result<bool> {
    if holiday_list.is_empty() {
        return Ok(false);
    }
    let filters = [
        ("parent", Value::from(holiday_list)),
        ("holiday_date", Value::from(date.format("%Y-%m-%d").to_string())),
        ("is_half_day", Value::from(i64::from(half_day))),
    ];
    Ok(!ctx.store.find(Holiday::DOCTYPE, &filters)?.is_empty())
}

impl Controller for ItemGroup {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if set(&self.parent_item_group).is_none() {
            let root = nestedset::root_of(ctx, Self::DOCTYPE)?;
            if root.as_deref() != Some(self.base.name.as_str()) {
                self.parent_item_group = root;
            }
        }
        validate_item_defaults(ctx, &self.item_group_defaults)?;
        let mut seen = Vec::new();
        for row in self.taxes.iter().filter_map(Value::as_object) {
            let template = text(row, "item_tax_template");
            if template.is_empty() {
                continue;
            }
            let key = (template.to_string(), text(row, "tax_category").to_string());
            if seen.contains(&key) {
                let category = if key.1.is_empty() {
                    String::new()
                } else {
                    format!("for tax category {}", key.1)
                };
                return throw(format!("{template} entered twice {category} in Item Taxes"));
            }
            seen.push(key);
        }
        nestedset::validate_parent(ctx, self)
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::on_update(ctx, self)?;
        nestedset::validate_one_root(ctx, self)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::on_trash(ctx, self)
    }
}

impl Controller for CustomerGroup {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        root_as_parent(
            ctx,
            Self::DOCTYPE,
            &self.base.name,
            &mut self.parent_customer_group,
        )?;
        let name = self.base.name.clone();
        if exists(ctx, "Customer", &[("name", Value::from(name.as_str()))])? {
            return Err(Error::validation_kind(
                "NameError",
                format!("A Customer exists with the same name: {name}"),
            ));
        }
        let was_leaf = document::previous(ctx, &*self)?.is_some_and(|p| !p.is_group);
        if self.is_group
            && was_leaf
            && exists(ctx, "Customer", &[("customer_group", Value::from(name.as_str()))])?
        {
            return throw(format!(
                "Cannot make Customer Group {name} a group while it has customers"
            ));
        }
        validate_party_accounts(ctx, Self::DOCTYPE, &name, &self.accounts, "Receivable")?;
        let mut companies = Vec::new();
        for limit in self.credit_limits.iter().filter_map(Value::as_object) {
            let company = text(limit, "company");
            if companies.contains(&company) {
                return throw(format!(
                    "Credit limit is already defined for the Company {company}"
                ));
            }
            companies.push(company);
        }
        if let Some(price_list) = set(&self.default_price_list) {
            let selling = lookup(ctx, "Price List", price_list, "selling")?;
            if selling.is_some_and(|v| frappe_core::num::cint(&v, 0) == 0) {
                return throw(format!(
                    "Default Price List {price_list} is not applicable for Selling"
                ));
            }
        }
        nestedset::validate_parent(ctx, self)
    }

    fn before_rename(
        &mut self,
        ctx: &mut Ctx<'_>,
        _old: &str,
        new: &str,
        _merge: bool,
    ) -> Result<Option<String>> {
        let new = new.trim();
        if exists(ctx, "Customer", &[("name", Value::from(new))])? {
            return Err(Error::validation_kind(
                "NameError",
                format!("A Customer exists with the same name: {new}"),
            ));
        }
        Ok(None)
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::on_update(ctx, self)?;
        nestedset::validate_one_root(ctx, self)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::on_trash(ctx, self)
    }
}

impl Controller for SupplierGroup {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        root_as_parent(
            ctx,
            Self::DOCTYPE,
            &self.base.name,
            &mut self.parent_supplier_group,
        )?;
        validate_party_accounts(
            ctx,
            Self::DOCTYPE,
            &self.base.name.clone(),
            &self.accounts,
            "Payable",
        )?;
        nestedset::validate_parent(ctx, self)
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::on_update(ctx, self)?;
        nestedset::validate_one_root(ctx, self)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::on_trash(ctx, self)
    }
}

impl Controller for Territory {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        validate_targets(&self.targets)?;
        root_as_parent(ctx, Self::DOCTYPE, &self.base.name, &mut self.parent_territory)?;
        require_target_value(&self.targets, "Either target qty or target amount is mandatory")?;
        nestedset::validate_parent(ctx, self)
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::on_update(ctx, self)?;
        nestedset::validate_one_root(ctx, self)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::on_trash(ctx, self)
    }
}

impl SalesPerson {
    /// `get_disable_blocker`: alasan Sales Person tidak boleh dinonaktifkan.
    fn disable_blocker(&self, ctx: &mut Ctx<'_>) -> Result<Option<String>> {
        if !ctx.registry.has("Sales Team") {
            return Ok(None);
        }
        let team = ctx.store.find(
            "Sales Team",
            &[("sales_person", Value::from(self.base.name.as_str()))],
        )?;
        if team.iter().any(|r| text(r, "parenttype") == "Customer") {
            return Ok(Some("The Sales Person is linked with Customers".into()));
        }
        for doctype in ["Sales Order", "Delivery Note"] {
            for row in team.iter().filter(|r| text(r, "parenttype") == doctype) {
                if !ctx.registry.has(doctype) {
                    continue;
                }
                let Some(doc) = store::get(ctx.store, doctype, text(row, "parent"))? else {
                    continue;
                };
                let status = text(&doc, "status");
                let unfinished = if doctype == "Sales Order" {
                    !matches!(status, "Completed" | "Closed")
                } else {
                    matches!(status, "To Bill" | "Partially Billed")
                };
                if unfinished && doc.get("docstatus").and_then(Value::as_i64) == Some(1) {
                    return Ok(Some(format!(
                        "Sales Person {} cannot be disabled because {doctype} {} is unfinished.",
                        self.base.name,
                        text(&doc, "name")
                    )));
                }
            }
        }
        Ok(None)
    }
}

impl Controller for SalesPerson {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        validate_targets(&self.targets)?;
        if !self.enabled {
            if let Some(reason) = self.disable_blocker(ctx)? {
                return throw(reason);
            }
        }
        root_as_parent(ctx, Self::DOCTYPE, &self.base.name, &mut self.parent_sales_person)?;
        require_target_value(&self.targets, "Either target qty or target amount is mandatory.")?;
        if let Some(employee) = set(&self.employee) {
            let others = ctx
                .store
                .find(Self::DOCTYPE, &[("employee", Value::from(employee))])?;
            if let Some(other) = others
                .iter()
                .map(|r| text(r, "name"))
                .find(|n| *n != self.base.name)
            {
                return throw(format!(
                    "Another Sales Person {other} exists with the same Employee id"
                ));
            }
        }
        nestedset::validate_parent(ctx, self)
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::on_update(ctx, self)?;
        nestedset::validate_one_root(ctx, self)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::on_trash(ctx, self)
    }
}

/// `frappe.scrub`.
fn scrub(text: &str) -> String {
    text.replace([' ', '-'], "_").to_lowercase()
}

/// Situs partner selalu `https` (`urlunsplit` sederhana).
fn https(url: &str) -> String {
    match url.split_once("://") {
        Some(("http", rest)) => format!("https://{rest}"),
        Some(_) => url.to_string(),
        None => format!("https://{}", url.trim_start_matches('/')),
    }
}

impl Controller for SalesPartner {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        validate_targets(&self.targets)?;
        if set(&self.route).is_none() {
            let name = self.partner_name.as_deref().unwrap_or("");
            self.route = Some(format!("partners/{}", scrub(name)));
        }
        let route = self.route.clone().unwrap_or_default();
        let others = ctx
            .store
            .find(Self::DOCTYPE, &[("route", Value::from(route.as_str()))])?;
        if others.iter().any(|r| text(r, "name") != self.base.name) {
            return throw(format!(
                "Route {route} is already used by another Sales Partner. Please choose another route."
            ));
        }
        for target in &self.targets {
            if target.target_qty.is_zero() && target.target_amount.is_zero() {
                return throw(format!(
                    "Row #{}: Either Target Qty or Target Amount is mandatory",
                    target.base.idx
                ));
            }
        }
        if let Some(site) = set(&self.partner_website) {
            self.partner_website = Some(https(site));
        }
        Ok(())
    }
}

/// `get_abbreviated_name`: `Nama - SINGKATAN`.
fn abbreviated(ctx: &mut Ctx<'_>, name: &str, company: &str) -> Result<String> {
    let abbr = lookup(ctx, "Company", company, "abbr")?;
    let abbr = abbr.as_ref().and_then(Value::as_str).unwrap_or("None");
    Ok(format!("{name} - {abbr}"))
}

impl Controller for Department {
    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let name = self.department_name.clone().unwrap_or_default();
        self.base.name = match set(&self.company) {
            Some(company) => abbreviated(ctx, &name, company)?,
            None => name,
        };
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if document::previous(ctx, &*self)?.is_some() && document::has_value_changed(ctx, &*self, "company")?
        {
            return throw("Department company cannot be changed");
        }
        if set(&self.parent_department).is_none() {
            if let Some(root) = nestedset::root_of(ctx, Self::DOCTYPE)? {
                if root != self.base.name {
                    self.parent_department = Some(root);
                }
            }
        }
        if let Some(parent) = set(&self.parent_department) {
            if let Some(row) = store::get(ctx.store, Self::DOCTYPE, parent)? {
                if !row
                    .get("is_group")
                    .is_some_and(|v| frappe_core::num::cint(v, 0) != 0)
                {
                    return throw("Parent Department must be a group");
                }
                let company = text(&row, "company");
                if !company.is_empty() && Some(company) != set(&self.company) {
                    return throw("Parent Department must belong to the same company");
                }
            }
        }
        nestedset::validate_parent(ctx, self)
    }

    fn before_rename(
        &mut self,
        ctx: &mut Ctx<'_>,
        _old: &str,
        new: &str,
        _merge: bool,
    ) -> Result<Option<String>> {
        let Some(company) = set(&self.company) else {
            return Ok(None);
        };
        let suffix = abbreviated(ctx, "", company)?;
        if new.ends_with(&suffix) {
            return Ok(None);
        }
        abbreviated(ctx, new, company).map(Some)
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::on_update(ctx, self)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::on_trash(ctx, self)
    }
}
