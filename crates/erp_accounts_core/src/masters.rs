//! Master akuntansi lain (ACC-02): template pajak, Item Tax Template, Tax Rule, Shipping Rule, Dunning Type,
//! Journal Entry Template, Subscription Plan, rekening bank, Coupon Code, dan Shareholder.

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::naming::hash_name;
use frappe_core::num::cint;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

use crate::controllers::company_row;
use crate::*;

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

fn field<'v>(value: &'v Value, key: &str) -> &'v str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn int(value: &Value, key: &str) -> i64 {
    value.get(key).map_or(0, |v| cint(v, 0))
}

fn account_row(ctx: &mut Ctx<'_>, name: &str) -> Result<Row> {
    Ok(store::get(ctx.store, Account::DOCTYPE, name)?.unwrap_or_default())
}

/// `judul - SINGKATAN`.
fn title_with_abbr(
    ctx: &mut Ctx<'_>,
    title: &Option<String>,
    company: &Option<String>,
) -> Result<Option<String>> {
    match (set(title), set(company)) {
        (Some(title), Some(company)) => {
            let abbr = text(&company_row(ctx, company)?, "abbr").to_string();
            Ok(Some(format!("{title} - {abbr}")))
        }
        _ => Ok(None),
    }
}

fn from_before_to(from: Option<NaiveDate>, to: Option<NaiveDate>) -> Result<()> {
    match (from, to) {
        (Some(from), Some(to)) if from > to => throw("To Date must be after From Date"),
        _ => Ok(()),
    }
}

/// `validate_account_head`.
pub fn validate_account_head(
    ctx: &mut Ctx<'_>,
    idx: usize,
    account: &str,
    company: &str,
    context: &str,
) -> Result<()> {
    let row = account_row(ctx, account)?;
    if text(&row, "company") != company {
        return throw(format!(
            "Row {idx}: The {context} Account {account} does not belong to the company {company}"
        ));
    }
    if flag(&row, "is_group") {
        return throw(format!(
            "You selected the account group {account} as {context} Account in row {idx}. Please select a single account."
        ));
    }
    Ok(())
}

impl Controller for ItemTaxTemplate {
    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if let Some(name) = title_with_abbr(ctx, &self.title, &self.company)? {
            self.base.name = name;
        }
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company = s(&self.company).to_string();
        let mut seen: Vec<String> = Vec::new();
        for (i, row) in self.taxes.iter_mut().enumerate() {
            if row.not_applicable {
                row.tax_rate = Decimal::ZERO;
            }
            let Some(tax_type) = set(&row.tax_type) else {
                continue;
            };
            let account = account_row(ctx, tax_type)?;
            let idx = i + 1;
            if text(&account, "company") != company {
                return throw(format!(
                    "Item Tax Row {idx}: Account must belong to Company - {company}"
                ));
            }
            if flag(&account, "is_group") {
                return throw(format!(
                    "Item Tax Row {idx}: Account {tax_type} is a group account"
                ));
            }
            if !matches!(
                text(&account, "account_type"),
                "Tax"
                    | "Chargeable"
                    | "Income Account"
                    | "Expense Account"
                    | "Expenses Included In Valuation"
            ) {
                return throw(format!(
                    "Item Tax Row {idx} must have account of type Tax or Income or Expense or Chargeable"
                ));
            }
            if seen.iter().any(|a| a == tax_type) {
                return throw(format!("{tax_type} entered twice in Item Tax"));
            }
            seen.push(tax_type.to_string());
        }
        Ok(())
    }
}

/// Isi template pajak yang dipakai bersama penjualan dan pembelian (`valdiate_taxes_and_charges_template`).
struct Template<'a> {
    doctype: &'static str,
    name: &'a str,
    company: &'a str,
    tax_category: &'a str,
    is_default: bool,
    disabled: bool,
}

fn validate_tax_template(ctx: &mut Ctx<'_>, t: &Template<'_>, taxes: &mut [Value]) -> Result<()> {
    if t.is_default {
        let filters = [
            ("company", Value::from(t.company)),
            ("is_default", Value::from(1)),
        ];
        for other in ctx.store.find(t.doctype, &filters)? {
            if text(&other, "name") != t.name {
                let zero = [("is_default", Value::from(0))];
                store::set_value(ctx.store, t.doctype, text(&other, "name"), &zero)?;
            }
        }
        if t.disabled {
            return throw("Disabled template must not be default template");
        }
    }
    if !t.tax_category.is_empty() {
        let filters = [
            ("company", Value::from(t.company)),
            ("tax_category", Value::from(t.tax_category)),
            ("disabled", Value::from(0)),
        ];
        if ctx
            .store
            .find(t.doctype, &filters)?
            .iter()
            .any(|r| text(r, "name") != t.name)
        {
            return throw(format!(
                "A template with tax category {} already exists. Only one template is allowed with each tax category",
                t.tax_category
            ));
        }
    }
    for i in 0..taxes.len() {
        let idx = i + 1;
        let charge_type = field(&taxes[i], "charge_type").to_string();
        let row_id = int(&taxes[i], "row_id");
        let previous = matches!(
            charge_type.as_str(),
            "On Previous Row Amount" | "On Previous Row Total"
        );
        // validate_taxes_and_charges
        if previous {
            if idx == 1 {
                return throw(
                    "Cannot select charge type as 'On Previous Row Amount' or 'On Previous Row Total' for first row",
                );
            }
            if row_id == 0 {
                return throw(format!("Please specify a valid Row ID for row {idx}"));
            }
            if usize::try_from(row_id).map_or(true, |r| r >= idx) {
                return throw(
                    "Cannot refer row number greater than or equal to current row number for this Charge type",
                );
            }
        } else if row_id != 0 && matches!(charge_type.as_str(), "Actual" | "On Net Total" | "On Paid Amount")
        {
            return throw(
                "Can refer row only if the charge type is 'On Previous Row Amount' or 'Previous Row Total'",
            );
        }
        if charge_type == "Actual" {
            if let Some(row) = taxes[i].as_object_mut() {
                row.insert("rate".into(), Value::Null);
            }
        }
        let account = field(&taxes[i], "account_head").to_string();
        validate_account_head(ctx, idx, &account, t.company, "Taxes and Charges")?;
        let kind = text(&account_row(ctx, &account)?, "account_type").to_string();
        if matches!(kind.as_str(), "Receivable" | "Payable") {
            return throw(format!(
                "Row {idx}: {account} is a {kind} account and cannot be used as Taxes and Charges Account. Please select a different account."
            ));
        }
        let cost_center = field(&taxes[i], "cost_center").to_string();
        if !cost_center.is_empty() {
            let center = store::get(ctx.store, CostCenter::DOCTYPE, &cost_center)?.unwrap_or_default();
            if text(&center, "company") != t.company {
                return throw(format!(
                    "Row {idx}: Cost Center {cost_center} does not belong to Company {}",
                    t.company
                ));
            }
        }
        // validate_inclusive_tax
        if int(&taxes[i], "included_in_print_rate") != 0 {
            let inclusive = |row: &Value| int(row, "included_in_print_rate") != 0;
            let referred = usize::try_from(row_id).unwrap_or(0);
            let missing = |rows: String| {
                throw(format!(
                    "To include tax in row {idx} in Item rate, taxes in rows {rows} must also be included"
                ))
            };
            if charge_type == "Actual" {
                return throw(format!(
                    "Charge of type 'Actual' in row {idx} cannot be included in Item Rate or Paid Amount"
                ));
            } else if charge_type == "On Previous Row Amount" && !inclusive(&taxes[referred - 1]) {
                return missing(referred.to_string());
            } else if charge_type == "On Previous Row Total" && !taxes[..referred].iter().all(inclusive) {
                return missing(format!("1 - {referred}"));
            } else if field(&taxes[i], "category") == "Valuation" {
                return throw("Valuation type charges can not be marked as Inclusive");
            }
        }
    }
    Ok(())
}

macro_rules! tax_template {
    ($type:ty, $deduct:expr) => {
        impl Controller for $type {
            fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
                if let Some(name) = title_with_abbr(ctx, &self.title, &self.company)? {
                    self.base.name = name;
                }
                Ok(())
            }

            fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
                let template = Template {
                    doctype: Self::DOCTYPE,
                    name: &self.base.name,
                    company: s(&self.company),
                    tax_category: s(&self.tax_category),
                    is_default: self.is_default,
                    disabled: self.disabled,
                };
                validate_tax_template(ctx, &template, &mut self.taxes)?;
                // validate_deduct_with_valuation_category
                if $deduct {
                    for (i, tax) in self.taxes.iter().enumerate() {
                        if field(tax, "add_deduct_tax") == "Deduct" && field(tax, "category") == "Valuation" {
                            return throw(format!(
                                "Row {}: Add or Deduct cannot be Deduct when Consider Tax or Charge for is Valuation",
                                i + 1
                            ));
                        }
                    }
                }
                Ok(())
            }
        }
    };
}

tax_template!(SalesTaxesAndChargesTemplate, false);
tax_template!(PurchaseTaxesAndChargesTemplate, true);

impl Controller for TaxRule {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // validate_tax_template
        if s(&self.tax_type) == "Sales" {
            self.purchase_tax_template = None;
            self.supplier = None;
            self.supplier_group = None;
            if set(&self.customer).is_some() {
                self.customer_group = None;
            }
        } else {
            self.sales_tax_template = None;
            self.customer = None;
            self.customer_group = None;
            if set(&self.supplier).is_some() {
                self.supplier_group = None;
            }
        }
        if set(&self.sales_tax_template).is_none() && set(&self.purchase_tax_template).is_none() {
            return throw("Tax Template is mandatory.");
        }
        from_before_to(self.from_date, self.to_date)?;
        // validate_filters
        let filters = [
            ("tax_type", &self.tax_type),
            ("customer", &self.customer),
            ("customer_group", &self.customer_group),
            ("supplier", &self.supplier),
            ("supplier_group", &self.supplier_group),
            ("billing_city", &self.billing_city),
            ("billing_county", &self.billing_county),
            ("billing_state", &self.billing_state),
            ("billing_zipcode", &self.billing_zipcode),
            ("billing_country", &self.billing_country),
            ("shipping_city", &self.shipping_city),
            ("shipping_county", &self.shipping_county),
            ("shipping_state", &self.shipping_state),
            ("shipping_zipcode", &self.shipping_zipcode),
            ("shipping_country", &self.shipping_country),
            ("tax_category", &self.tax_category),
            ("company", &self.company),
        ];
        let date = |row: &Row, key: &str| NaiveDate::parse_from_str(text(row, key), "%Y-%m-%d").ok();
        for other in ctx.store.find(Self::DOCTYPE, &[])? {
            if text(&other, "name") == self.base.name || filters.iter().any(|(k, v)| text(&other, k) != s(v))
            {
                continue;
            }
            let (from, to) = (date(&other, "from_date"), date(&other, "to_date"));
            let overlaps = match (self.from_date, self.to_date) {
                (Some(a), Some(b)) => {
                    from.is_some_and(|f| f > a && f < b)
                        || to.is_some_and(|t| t > a && t < b)
                        || from.zip(to).is_some_and(|(f, t)| a > f && a < t)
                        || (from == Some(a) && to == Some(b))
                }
                (Some(a), None) => to.is_some_and(|t| t > a),
                (None, Some(b)) => from.is_some_and(|f| f < b),
                (None, None) => true,
            };
            // Python hanya memeriksa baris pertama hasil query (urutannya tidak ditentukan); di sini semua.
            if overlaps && other.get("priority").map_or(0, |v| cint(v, 0)) == self.priority {
                return Err(Error::validation_kind(
                    "ConflictingTaxRule",
                    format!("Tax Rule Conflicts with {}", text(&other, "name")),
                ));
            }
        }
        Ok(())
    }
}

impl Controller for ShippingRule {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if let (Some(company), Some(account)) = (set(&self.company), set(&self.account)) {
            if text(&account_row(ctx, account)?, "company") != company {
                return throw(format!(
                    "Shipping Account {account} does not belong to Company {company}"
                ));
            }
        }
        // validate_from_to_values
        if s(&self.calculate_based_on) == "Fixed" {
            self.conditions.clear();
        }
        let mut open_ended = 0;
        for (i, row) in self.conditions.iter().enumerate() {
            let idx = i + 1;
            for (label, value) in [("From Value", row.from_value), ("To Value", row.to_value)] {
                if value < Decimal::ZERO {
                    return throw(format!("Row {idx}: {label} must be >= 0"));
                }
            }
            if row.to_value.is_zero() {
                open_ended += 1;
            } else if row.from_value >= row.to_value {
                return Err(Error::validation_kind(
                    "FromGreaterThanToError",
                    format!("From value must be less than to value in row {idx}"),
                ));
            }
        }
        if open_ended >= 2 {
            return Err(Error::validation_kind(
                "ManyBlankToValuesError",
                "There can only be one Shipping Rule Condition with 0 or blank value for \"To Value\"",
            ));
        }
        // validate_overlapping_shipping_rule_conditions
        let range = |c: &ShippingRuleCondition| {
            let to = if c.to_value.is_zero() {
                c.from_value
            } else {
                c.to_value
            };
            (c.from_value, to)
        };
        let mut overlaps = Vec::new();
        for (i, a) in self.conditions.iter().enumerate() {
            for b in &self.conditions[i + 1..] {
                let ((x1, x2), (y1, y2)) = (range(a), range(b));
                let separate = (x1 <= x2 && x2 <= y1 && y1 <= y2) || (y1 <= y2 && y2 <= x1 && x1 <= x2);
                if !separate {
                    overlaps.push(format!(
                        "{}-{} and {}-{}",
                        a.from_value.normalize(),
                        a.to_value.normalize(),
                        b.from_value.normalize(),
                        b.to_value.normalize()
                    ));
                }
            }
        }
        if !overlaps.is_empty() {
            return Err(Error::validation_kind(
                "OverlappingConditionError",
                format!("Overlapping conditions found between: {}", overlaps.join("; ")),
            ));
        }
        Ok(())
    }
}

impl ShippingRule {
    /// `get_shipping_amount_from_rules`: ongkos kirim untuk nilai (total bersih atau berat).
    #[must_use]
    pub fn amount_for(&self, value: Decimal) -> Decimal {
        self.conditions
            .iter()
            .find(|c| c.to_value.is_zero() || (c.from_value <= value && value <= c.to_value))
            .map_or(Decimal::ZERO, |c| c.shipping_amount)
    }
}

impl Controller for DunningType {
    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let abbr = text(&company_row(ctx, s(&self.company))?, "abbr").to_string();
        self.base.name = format!("{} - {abbr}", s(&self.dunning_type));
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut languages: Vec<&str> = self.dunning_letter_text.iter().map(|d| s(&d.language)).collect();
        languages.sort_unstable();
        languages.dedup();
        if languages.len() != self.dunning_letter_text.len() {
            return throw("Duplicate languages found on Dunning Letter Text. Keep only one of them.");
        }
        let defaults: Vec<&str> = self
            .dunning_letter_text
            .iter()
            .filter(|d| d.is_default_language)
            .map(|d| s(&d.language))
            .collect();
        if defaults.len() > 1 {
            return throw(format!(
                "{} languages are marked as default languages. Please select only one of them.",
                defaults.join(", ")
            ));
        }
        let company = s(&self.company).to_string();
        let mut problems = Vec::new();
        if let Some(income) = set(&self.income_account) {
            let row = account_row(ctx, income)?;
            if text(&row, "company") != company {
                problems.push(format!(
                    "{income} doesn't belong to Company {company}. Please select an Income Account that belongs to Company {company}."
                ));
            }
            if flag(&row, "disabled") {
                problems.push(format!(
                    "{income} is disabled. Please select a valid Income Account."
                ));
            }
            if text(&row, "root_type") != "Income" {
                problems.push(format!(
                    "{income} is not an Income Account. Please select a valid Income Account."
                ));
            }
            if flag(&row, "is_group") {
                problems.push(format!(
                    "{income} is a group account. Please select a non-group Income Account."
                ));
            }
        }
        if let Some(center) = set(&self.cost_center) {
            let row = store::get(ctx.store, CostCenter::DOCTYPE, center)?.unwrap_or_default();
            if text(&row, "company") != company {
                problems.push(format!(
                    "{center} doesn't belong to Company {company}. Please select a Cost Center that belongs to Company {company}."
                ));
            }
            if flag(&row, "disabled") {
                problems.push(format!(
                    "{center} is disabled. Please select an enabled Cost Center."
                ));
            }
            if flag(&row, "is_group") {
                problems.push(format!(
                    "{center} is a group Cost Center. Please select a non-group Cost Center."
                ));
            }
        }
        if !problems.is_empty() {
            return throw(problems.join("\n"));
        }
        if self.is_default {
            let filters = [
                ("company", Value::from(company.as_str())),
                ("is_default", Value::from(1)),
            ];
            for other in ctx.store.find(Self::DOCTYPE, &filters)? {
                if text(&other, "name") != self.base.name {
                    let zero = [("is_default", Value::from(0))];
                    store::set_value(ctx.store, Self::DOCTYPE, text(&other, "name"), &zero)?;
                }
            }
        }
        Ok(())
    }
}

impl Controller for JournalEntryTemplate {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        for (i, row) in self.accounts.iter().enumerate() {
            let (idx, account) = (i + 1, s(&row.account));
            if set(&row.party_type).is_some() {
                let kind = text(&account_row(ctx, account)?, "account_type").to_string();
                if !matches!(kind.as_str(), "Receivable" | "Payable") {
                    return throw(format!(
                        "Check row {idx} for account {account}: Party Type is only allowed for Receivable or Payable accounts"
                    ));
                }
            }
            if set(&row.party).is_some() && set(&row.party_type).is_none() {
                return throw(format!(
                    "Check row {idx} for account {account}: Party is only allowed if Party Type is set"
                ));
            }
        }
        for (i, row) in self.accounts.iter().enumerate() {
            let account = s(&row.account);
            if !account.is_empty() && text(&account_row(ctx, account)?, "company") != s(&self.company) {
                return throw(format!(
                    "Row {}: Account {account} does not belong to company {}",
                    i + 1,
                    s(&self.company)
                ));
            }
        }
        Ok(())
    }
}

impl Controller for SubscriptionPlan {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if self.billing_interval_count < 1 {
            return throw("Billing Interval Count cannot be less than 1");
        }
        Ok(())
    }
}

impl Controller for BankAccount {
    fn autoname(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        self.base.name = format!("{} - {}", s(&self.account_name), s(&self.bank));
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.is_company_account {
            let Some(company) = set(&self.company) else {
                return throw("Company is mandatory for company account");
            };
            let Some(account) = set(&self.account) else {
                return throw("Company Account is mandatory");
            };
            let row = account_row(ctx, account)?;
            if text(&row, "company") != company {
                return throw(format!("Account {account} does not belong to Company {company}"));
            }
            if flag(&row, "is_group") || text(&row, "account_type") != "Bank" {
                return throw(format!(
                    "Account {account} must be a non-group account of type Bank"
                ));
            }
            let used: Vec<String> = ctx
                .store
                .find(Self::DOCTYPE, &[("account", Value::from(account))])?
                .iter()
                .map(|r| text(r, "name").to_string())
                .filter(|n| *n != self.base.name)
                .collect();
            if !used.is_empty() {
                return throw(format!(
                    "'{account}' account is already used by {}. Use another account.",
                    used.join(", ")
                ));
            }
        }
        if self.disabled {
            self.is_default = false;
        }
        if self.is_default {
            let wanted = [
                ("party_type", s(&self.party_type)),
                ("party", s(&self.party)),
                ("company", s(&self.company)),
            ];
            for other in ctx.store.find(Self::DOCTYPE, &[("is_default", Value::from(1))])? {
                let same = wanted.iter().all(|(k, v)| text(&other, k) == *v)
                    && flag(&other, "is_company_account") == self.is_company_account;
                if same && text(&other, "name") != self.base.name {
                    let zero = [("is_default", Value::from(0))];
                    store::set_value(ctx.store, Self::DOCTYPE, text(&other, "name"), &zero)?;
                }
            }
        }
        Ok(())
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let filters = [("bank_account", Value::from(self.base.name.as_str()))];
        ctx.store.delete(BankAccountBalance::DOCTYPE, &filters)?;
        Ok(())
    }
}

impl Controller for BankAccountBalance {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let account = s(&self.bank_account).to_string();
        let company_account = store::get(ctx.store, BankAccount::DOCTYPE, &account)?
            .is_some_and(|r| flag(&r, "is_company_account"));
        if !company_account {
            return throw("Closing balances can only be recorded for company bank accounts.");
        }
        let Some(date) = self.date else { return Ok(()) };
        let filters = [
            ("bank_account", Value::from(account.as_str())),
            ("date", Value::from(date.format("%Y-%m-%d").to_string())),
        ];
        if ctx
            .store
            .find(Self::DOCTYPE, &filters)?
            .iter()
            .any(|r| text(r, "name") != self.base.name)
        {
            return Err(Error::validation_kind(
                "DuplicateEntryError",
                format!(
                    "A closing balance already exists for Bank Account {account} on {}.",
                    date.format("%d-%m-%Y")
                ),
            ));
        }
        Ok(())
    }
}

impl Controller for CouponCode {
    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let name = s(&self.coupon_name).trim().to_string();
        self.coupon_name = Some(name.clone());
        self.base.name.clone_from(&name);
        if set(&self.coupon_code).is_some() {
            return Ok(());
        }
        let random = |ctx: &Ctx<'_>| hash_name(ctx.now()).to_uppercase();
        match s(&self.coupon_type) {
            "Promotional" => {
                let prefix: String = name
                    .chars()
                    .filter(|c| !c.is_numeric() && !c.is_whitespace())
                    .take(8)
                    .collect::<String>()
                    .to_uppercase();
                let mut code = prefix.clone();
                while code.is_empty()
                    || !ctx
                        .store
                        .find(Self::DOCTYPE, &[("coupon_code", Value::from(code.as_str()))])?
                        .is_empty()
                {
                    let tail: String = random(ctx).chars().rev().take(6).collect();
                    code = format!("{prefix}{tail}");
                }
                self.coupon_code = Some(code);
            }
            "Gift Card" => self.coupon_code = Some(random(ctx)),
            _ => {}
        }
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        from_before_to(self.valid_from, self.valid_upto)?;
        if let Some(rule) = set(&self.pricing_rule).filter(|_| !self.from_external_ecomm_platform) {
            let previous = document::previous(ctx, &*self)?;
            let changed = previous.is_none_or(|p| {
                p.pricing_rule != self.pricing_rule
                    || p.from_external_ecomm_platform != self.from_external_ecomm_platform
            });
            if changed
                && ctx.registry.has("Pricing Rule")
                && store::get(ctx.store, "Pricing Rule", rule)?.is_some_and(|r| flag(&r, "disable"))
            {
                return throw(format!("Pricing Rule {rule} is disabled"));
            }
        }
        if s(&self.coupon_type) == "Gift Card" {
            self.maximum_use = 1;
            if set(&self.customer).is_none() {
                return throw("Please select the customer.");
            }
        }
        Ok(())
    }
}

impl Shareholder {
    fn has_submitted_transfers(&self, ctx: &mut Ctx<'_>) -> Result<bool> {
        if !ctx.registry.has("Share Transfer") {
            return Ok(false);
        }
        let name = self.base.name.as_str();
        Ok(ctx
            .store
            .find("Share Transfer", &[("docstatus", Value::from(1))])?
            .iter()
            .any(|r| {
                text(r, "from_shareholder") == name
                    || text(r, "to_shareholder") == name
                    || (self.is_company && text(r, "company") == s(&self.company))
            }))
    }
}

/// Isi saldo saham tanpa metadata baris, untuk membandingkan perubahan.
fn balances(rows: &[ShareBalance]) -> Vec<(&Option<String>, i64, i64, i64, Decimal)> {
    rows.iter()
        .map(|r| (&r.share_type, r.from_no, r.to_no, r.no_of_shares, r.rate))
        .collect()
}

impl Controller for Shareholder {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let previous = document::previous(ctx, &*self)?;
        let changed = match &previous {
            None => !self.share_balance.is_empty(),
            Some(p) => {
                let changed = balances(&p.share_balance) != balances(&self.share_balance);
                if (p.company != self.company || p.is_company != self.is_company)
                    && (!p.share_balance.is_empty() || p.has_submitted_transfers(ctx)?)
                {
                    return throw(
                        "Cannot change the company or company shareholder status while shares or submitted share transfers exist",
                    );
                }
                changed
            }
        };
        // Share Transfer (`erp_accounts`) menyimpan dengan `ignore_validate` (`flags.from_share_transfer`).
        if changed {
            return throw("Share balances can only be changed through Share Transfer");
        }
        Ok(())
    }

    fn before_save(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        for row in &mut self.share_balance {
            row.amount = Decimal::from(row.no_of_shares) * row.rate;
        }
        Ok(())
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !self.share_balance.is_empty() || self.has_submitted_transfers(ctx)? {
            return throw("Cannot delete a shareholder with shares or submitted share transfers");
        }
        Ok(())
    }
}

impl Controller for AccountCategory {}

impl Controller for Bank {}
impl Controller for BisectNodes {}
impl Controller for LedgerHealth {}
impl Controller for LoyaltyPointEntry {}
impl Controller for ProcessPaymentReconciliationLog {}
impl Controller for TaxWithholdingGroup {}

impl Controller for TaxWithholdingCategory {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // validate_dates: tidak boleh tumpang tindih dalam satu group
        let mut ranges = Vec::new();
        for (i, rate) in self.rates.iter().enumerate() {
            let (Some(from), Some(to)) = (rate.from_date, rate.to_date) else {
                continue; // field wajib dicek pipeline
            };
            if from >= to {
                return throw(format!("Row #{}: From Date cannot be before To Date", i + 1));
            }
            ranges.push((s(&rate.tax_withholding_group), from, to, i + 1));
        }
        ranges.sort_unstable();
        for pair in ranges.windows(2) {
            let ((group, _, end, _), (next, start, _, idx)) = (pair[0], pair[1]);
            if group == next && start < end {
                let name = if group.is_empty() { "Default" } else { group };
                return throw(format!(
                    "Row #{idx}: Dates overlapping with other row in group {name}"
                ));
            }
        }
        // validate_companies_and_accounts
        let (mut companies, mut accounts): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
        for (i, row) in self.accounts.iter().enumerate() {
            let (company, account) = (s(&row.company), s(&row.account));
            if companies.contains(&company) {
                return throw(format!("Company {company} added multiple times"));
            }
            companies.push(company);
            if accounts.contains(&account) {
                return throw(format!("Account {account} added multiple times"));
            }
            validate_account_head(ctx, i + 1, account, company, "")?;
            accounts.push(account);
        }
        // validate_thresholds
        for (i, rate) in self.rates.iter().enumerate() {
            let (cumulative, single) = (rate.cumulative_threshold, rate.single_threshold);
            if !cumulative.is_zero() && !single.is_zero() && cumulative < single {
                return throw(format!(
                    "Row #{}: Cumulative threshold cannot be less than Single Transaction threshold",
                    i + 1
                ));
            }
        }
        Ok(())
    }
}

impl Controller for LoyaltyProgram {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        let lowest = self.collection_rules.iter().map(|r| r.min_spent).min();
        if lowest.is_some_and(|m| !m.is_zero()) {
            return throw(
                "The lowest tier must have a minimum spent amount of 0. Customers need to be part of a tier as soon as they are enrolled in the program.",
            );
        }
        Ok(())
    }
}

impl Controller for AccountingDimensionFilter {
    fn before_save(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if !self.apply_restriction_on_values {
            self.allow_or_restrict = Some("Restrict".into());
            self.dimensions.clear();
        }
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let dimension = s(&self.accounting_dimension).to_string();
        let own = if ctx.registry.has("Accounting Dimension") {
            let filters = [("document_type", Value::from(dimension.as_str()))];
            ctx.store
                .find("Accounting Dimension", &filters)?
                .first()
                .map(|r| text(r, "fieldname").to_string())
                .filter(|f| !f.is_empty())
        } else {
            None
        };
        // dimensi bawaan (mis. Cost Center): `frappe.scrub`
        self.fieldname = Some(own.unwrap_or_else(|| dimension.replace([' ', '-'], "_").to_lowercase()));
        for (i, row) in self.accounts.iter().enumerate() {
            let account = s(&row.applicable_on_account);
            if !account.is_empty() && flag(&account_row(ctx, account)?, "is_group") {
                return throw(format!(
                    "Row {}: {account} is a group account. Select a ledger account.",
                    i + 1
                ));
            }
        }
        if self.disabled {
            return Ok(());
        }
        let filters = [
            ("accounting_dimension", Value::from(dimension.as_str())),
            ("disabled", Value::from(0)),
        ];
        let mut taken: Vec<String> = Vec::new();
        for other in ctx.store.find(Self::DOCTYPE, &filters)? {
            let name = text(&other, "name");
            if name == self.base.name {
                continue;
            }
            for row in ctx
                .store
                .find(ApplicableOnAccount::DOCTYPE, &[("parent", Value::from(name))])?
            {
                taken.push(text(&row, "applicable_on_account").to_string());
            }
        }
        for (i, row) in self.accounts.iter().enumerate() {
            let account = s(&row.applicable_on_account);
            if taken.iter().any(|a| a == account) {
                return throw(format!(
                    "Row {}: {account} account already applied for Accounting Dimension {dimension}",
                    i + 1
                ));
            }
        }
        Ok(())
    }
}

/// `validate_amount_formula`: angka, `transaction_amount`, `+ - * / % ^`, dan kurung.
fn formula_value(formula: &str) -> Option<f64> {
    struct Parser<'a>(&'a str);
    impl Parser<'_> {
        fn eat(&mut self, c: char) -> bool {
            self.0 = self.0.trim_start();
            match self.0.strip_prefix(c) {
                Some(rest) => {
                    self.0 = rest;
                    true
                }
                None => false,
            }
        }
        fn sum(&mut self, depth: u8) -> Option<f64> {
            let mut value = self.product(depth)?;
            loop {
                if self.eat('+') {
                    value += self.product(depth)?;
                } else if self.eat('-') {
                    value -= self.product(depth)?;
                } else {
                    return Some(value);
                }
            }
        }
        fn product(&mut self, depth: u8) -> Option<f64> {
            let mut value = self.signed(depth)?;
            loop {
                let op = ['*', '/', '%'].into_iter().find(|c| self.eat(*c));
                let Some(op) = op else {
                    return Some(value);
                };
                let other = self.signed(depth)?;
                if op != '*' && other == 0.0 {
                    return None;
                }
                value = match op {
                    '*' => value * other,
                    '/' => value / other,
                    _ => value % other,
                };
            }
        }
        fn signed(&mut self, depth: u8) -> Option<f64> {
            let depth = depth.checked_sub(1)?;
            if self.eat('-') {
                return Some(-self.signed(depth)?);
            }
            if self.eat('+') {
                return self.signed(depth);
            }
            let base = self.atom(depth)?;
            if self.eat('^') {
                return Some(base.powf(self.signed(depth)?));
            }
            Some(base)
        }
        fn atom(&mut self, depth: u8) -> Option<f64> {
            if self.eat('(') {
                let value = self.sum(depth)?;
                return self.eat(')').then_some(value);
            }
            if let Some(rest) = self.0.strip_prefix("transaction_amount") {
                self.0 = rest;
                return Some(1.0);
            }
            let digits = |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let mut end = digits(self.0);
            if end == 0 {
                return None;
            }
            if let Some(fraction) = self.0.get(end..).and_then(|r| r.strip_prefix('.')) {
                match digits(fraction) {
                    0 => return None,
                    n => end += n + 1,
                }
            }
            let (number, rest) = self.0.split_at(end);
            self.0 = rest;
            number.parse().ok()
        }
    }
    let mut parser = Parser(formula.trim());
    let value = parser.sum(64)?;
    parser.0.trim().is_empty().then_some(value)
}

fn validate_amount_formula(formula: &str) -> Result<()> {
    if formula.is_empty() || formula_value(formula).is_some_and(f64::is_finite) {
        return Ok(());
    }
    throw(format!("Invalid debit/credit formula: {formula}"))
}

impl Controller for BankTransactionRule {
    fn before_insert(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.priority == 0 {
            let filters = [("company", Value::from(s(&self.company)))];
            let highest = ctx
                .store
                .find(Self::DOCTYPE, &filters)?
                .iter()
                .map(|r| r.get("priority").map_or(0, |v| cint(v, 0)))
                .max()
                .unwrap_or(0);
            self.priority = highest + 1;
        }
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !self.min_amount.is_zero() && !self.max_amount.is_zero() && self.min_amount > self.max_amount {
            return throw("Min amount cannot be greater than max amount.");
        }
        let entry_type = set(&self.bank_entry_type).unwrap_or("Single Account");
        match s(&self.classify_as) {
            "Payment Entry" => {
                if set(&self.party_type).is_none() {
                    return throw("Party type is required to create a payment entry.");
                }
                if set(&self.party).is_none() {
                    return throw("Party is required to create a payment entry.");
                }
                if set(&self.account).is_none() {
                    return throw("Party account is required to create a payment entry.");
                }
            }
            "Bank Entry" if entry_type == "Single Account" => {
                if set(&self.account).is_none() {
                    return throw("Please add an account for the Bank Entry rule.");
                }
            }
            "Bank Entry" => {
                if self.accounts.is_empty() {
                    return throw("Please configure accounts for the Bank Entry rule.");
                }
                let last = self.accounts.len() - 1;
                for (i, row) in self.accounts.iter().enumerate() {
                    if i < last {
                        validate_amount_formula(s(&row.debit))?;
                        validate_amount_formula(s(&row.credit))?;
                    } else if set(&row.debit).is_some() || set(&row.credit).is_some() {
                        return throw("The last account row must not have any debit or credit amounts set.");
                    }
                }
            }
            _ => {}
        }
        // Beda dari Python: pencocokan regex belum ada, jadi aturannya ditolak daripada diam-diam diabaikan.
        if self.description_rules.iter().any(|r| s(&r.check) == "Regex") {
            return throw("Regex description rules are not supported yet");
        }
        let accounts: Vec<String> = match s(&self.bank_entry_type) {
            "Single Account" => set(&self.account).map(str::to_string).into_iter().collect(),
            "Multiple Accounts" => self
                .accounts
                .iter()
                .filter_map(|r| set(&r.account).map(str::to_string))
                .collect(),
            _ => Vec::new(),
        };
        for account in accounts {
            let row = store::get(ctx.store, Account::DOCTYPE, &account)?.unwrap_or_default();
            if text(&row, "company") != s(&self.company) {
                return throw("Account company does not match with the rule company.");
            }
        }
        Ok(())
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !ctx.registry.has("Bank Transaction") {
            return Ok(());
        }
        let filters = [("matched_transaction_rule", Value::from(self.base.name.as_str()))];
        for row in ctx.store.find("Bank Transaction", &filters)? {
            let values = [("matched_transaction_rule", Value::Null)];
            store::set_value(ctx.store, "Bank Transaction", text(&row, "name"), &values)?;
        }
        Ok(())
    }

    fn after_delete(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let filters = [("company", Value::from(s(&self.company)))];
        let mut rules = ctx.store.find(Self::DOCTYPE, &filters)?;
        rules.retain(|r| text(r, "name") != self.base.name);
        rules.sort_by_key(|r| r.get("priority").map_or(0, |v| cint(v, 0)));
        for (i, rule) in rules.iter().enumerate() {
            let values = [("priority", Value::from(i + 1))];
            store::set_value(ctx.store, Self::DOCTYPE, text(rule, "name"), &values)?;
        }
        Ok(())
    }
}
