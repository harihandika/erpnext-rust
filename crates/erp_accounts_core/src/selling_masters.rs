//! Validasi master POS Profile (ACC-02-030) dan Pricing Rule (ACC-02-034).
//!
//! Belum: default user `is_pos` saat POS Profile disimpan atau dihapus.

use frappe_core::document::Controller;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde::Serialize;
use frappe_core::meta::serde::de::DeserializeOwned;
use frappe_core::meta::serde_json::{self, Map, Value};
use frappe_core::num::{cint, flt};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

use crate::{PosProfile, PricingRule};

type Doc = Map<String, Value>;

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

fn text<'r>(row: &'r Doc, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn flag(row: &Doc, key: &str) -> bool {
    row.get(key)
        .is_some_and(|v| v.as_bool().unwrap_or_else(|| cint(v, 0) != 0))
}

fn number(row: &Doc, key: &str) -> f64 {
    row.get(key)
        .map_or(0.0, |v| flt(v).to_string().parse().unwrap_or(0.0))
}

fn rows<'r>(row: &'r Doc, table: &str) -> Vec<&'r Doc> {
    row.get(table)
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |r| r.iter().filter_map(Value::as_object).collect())
}

/// `frappe.scrub`.
fn scrub(label: &str) -> String {
    label.replace([' ', '-'], "_").to_lowercase()
}

fn as_map<T: Serialize>(doc: &T) -> Result<Doc> {
    Ok(serde_json::to_value(doc)?
        .as_object()
        .cloned()
        .unwrap_or_default())
}

fn from_map<T: DeserializeOwned>(doc: Doc) -> Result<T> {
    Ok(serde_json::from_value(Value::Object(doc))?)
}

fn lookup(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Row> {
    if name.is_empty() || !ctx.registry.has(doctype) {
        return Ok(Row::new());
    }
    Ok(store::get(ctx.store, doctype, name)?.unwrap_or_default())
}

fn validate_profile(ctx: &mut Ctx<'_>, name: &str, doc: &Doc) -> Result<()> {
    let company = text(doc, "company");
    let terms = text(doc, "tc_name");
    if !terms.is_empty() && ctx.registry.has("Terms and Conditions") {
        let row = lookup(ctx, "Terms and Conditions", terms)?;
        if flag(&row, "disabled") || !flag(&row, "selling") {
            return throw(format!(
                "Terms and Conditions {terms} is not available for selling"
            ));
        }
    }
    if flag(doc, "disabled") {
        let old = lookup(ctx, PosProfile::DOCTYPE, name)?;
        if !old.is_empty() && !flag(&old, "disabled") && ctx.registry.has("POS Opening Entry") {
            let filters = [
                ("pos_profile", Value::from(name)),
                ("status", Value::from("Open")),
            ];
            if !ctx.store.find("POS Opening Entry", &filters)?.is_empty() {
                return throw(format!(
                    "POS Profile {name} cannot be disabled as there are ongoing POS sessions."
                ));
            }
        }
    }
    for user in rows(doc, "applicable_for_users") {
        if text(user, "user").is_empty() || !flag(user, "default") {
            continue;
        }
        let filters = [("user", Value::from(text(user, "user")))];
        for other in ctx.store.find("POS Profile User", &filters)? {
            let parent = text(&other, "parent").to_string();
            if parent == name || !flag(&other, "default") {
                continue;
            }
            let profile = lookup(ctx, PosProfile::DOCTYPE, &parent)?;
            if text(&profile, "company") == company && !flag(&profile, "disabled") {
                return throw(format!(
                    "Already set default in pos profile {parent} for user {}, kindly disabled default",
                    text(user, "user")
                ));
            }
        }
    }
    for (field, doctype) in [
        ("income_account", "Account"),
        ("expense_account", "Account"),
        ("cost_center", "Cost Center"),
        ("warehouse", "Warehouse"),
        ("write_off_account", "Account"),
        ("write_off_cost_center", "Cost Center"),
        ("change_adjustment_account", "Account"),
    ] {
        let value = text(doc, field);
        if value.is_empty() || !ctx.registry.has(doctype) {
            continue;
        }
        let row = lookup(ctx, doctype, value)?;
        if text(&row, "company") != company {
            return throw(format!("{value} does not belong to Company {company}"));
        }
        if !field.starts_with("write_off") && !field.starts_with("change") {
            continue;
        }
        if flag(&row, "is_group") {
            return throw(format!("{value} cannot be a group"));
        }
        if doctype == "Account" && text(&row, "report_type") != "Profit and Loss" {
            return throw(format!("{value} must be a Profit and Loss account"));
        }
    }
    for (table, field, label) in [
        ("item_groups", "item_group", "item"),
        ("customer_groups", "customer_group", "customer"),
    ] {
        let mut values: Vec<&str> = rows(doc, table).iter().map(|r| text(r, field)).collect();
        let total = values.len();
        values.sort_unstable();
        values.dedup();
        if values.len() != total {
            return throw(format!(
                "Duplicate {label} group found in the {label} group table"
            ));
        }
    }
    let payments = rows(doc, "payments");
    if payments.is_empty() {
        return throw("Payment methods are mandatory. Please add at least one payment method.");
    }
    match payments.iter().filter(|p| flag(p, "default")).count() {
        0 => return throw("Please select a default mode of payment"),
        1 => {}
        _ => return throw("You can only select one mode of payment as default"),
    }
    let mut missing = Vec::new();
    for payment in payments {
        let mode = text(payment, "mode_of_payment");
        let filters = [("parent", Value::from(mode)), ("company", Value::from(company))];
        let accounts = ctx.store.find("Mode of Payment Account", &filters)?;
        if accounts.iter().all(|a| text(a, "default_account").is_empty()) {
            missing.push(mode.to_string());
        }
    }
    if !missing.is_empty() {
        return throw(format!(
            "Please set default Cash or Bank account in Mode of Payment {}",
            missing.join(", ")
        ));
    }
    Ok(())
}

impl Controller for PosProfile {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let doc = as_map(self)?;
        validate_profile(ctx, &self.base.name, &doc)
    }
}

/// Field tabel untuk tiap pilihan `apply_on`.
const APPLY_ON: [(&str, &str); 3] = [
    ("Item Code", "items"),
    ("Item Group", "item_groups"),
    ("Brand", "brands"),
];
const PARTIES: [&str; 7] = [
    "Customer",
    "Customer Group",
    "Territory",
    "Sales Partner",
    "Campaign",
    "Supplier",
    "Supplier Group",
];

/// `validate_condition`: kondisi berbentuk penugasan (`a = b`) ditolak.
fn assigns(condition: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | ':');
    let rest = condition.trim_start_matches(word);
    if rest.len() == condition.len() {
        return false;
    }
    let Some(rest) = rest.trim_start().strip_prefix('=') else {
        return false;
    };
    rest.trim_start()
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '@' | '\'' | '"'))
}

fn validate_rule(ctx: &mut Ctx<'_>, doc: &mut Doc) -> Result<()> {
    let apply_on = text(doc, "apply_on").to_string();
    let applicable = text(doc, "applicable_for").to_string();
    let product = text(doc, "price_or_product_discount") == "Product";
    let priority = cint(doc.get("priority").unwrap_or(&Value::Null), 0);
    // validate_mandatory
    if flag(doc, "has_priority") && priority == 0 {
        return throw("Priority is mandatory");
    }
    if priority != 0 {
        doc.insert("has_priority".into(), Value::from(true));
    }
    let table = APPLY_ON.iter().find(|(label, _)| *label == apply_on).map(|a| a.1);
    if table.is_some_and(|t| rows(doc, t).is_empty()) {
        return throw(format!("{apply_on} is not added in the table"));
    }
    if !applicable.is_empty() && text(doc, &scrub(&applicable)).is_empty() {
        return throw(format!("{applicable} is required"));
    }
    let other = text(doc, "apply_rule_on_other").to_string();
    if !other.is_empty() && text(doc, &format!("other_{}", scrub(&other))).is_empty() {
        return throw(format!(
            "For the 'Apply Rule On Other' condition the field {other} is mandatory"
        ));
    }
    if !product && text(doc, "rate_or_discount").is_empty() {
        return throw("Rate or Discount is required for the price discount.");
    }
    if flag(doc, "apply_discount_on_rate") {
        if priority == 0 {
            return throw(
                "As the field Apply Discount on Discounted Rate is enabled, the field Priority is mandatory.",
            );
        }
        if priority == 1 {
            return throw(
                "As the field Apply Discount on Discounted Rate is enabled, the value of the field Priority \
                 should be more than 1.",
            );
        }
    }
    // validate_duplicate_apply_on
    if let Some(table) = table {
        let field = scrub(&apply_on);
        let mut values: Vec<String> = rows(doc, table)
            .iter()
            .map(|r| text(r, &field).to_string())
            .filter(|v| !v.is_empty())
            .collect();
        let total = values.len();
        values.sort_unstable();
        values.dedup();
        if values.len() != total {
            return throw(format!("Duplicate {apply_on} found in the table"));
        }
        if apply_on == "Item Code" {
            for item in &values {
                let template = text(&lookup(ctx, "Item", item)?, "variant_of").to_string();
                if values.contains(&template) {
                    return throw(format!(
                        "Variant {item} and its template {template} cannot both be added to the same \
                         Pricing Rule"
                    ));
                }
            }
        }
    }
    // validate_applicable_for_selling_or_buying
    let (selling, buying) = (flag(doc, "selling"), flag(doc, "buying"));
    if !selling && !buying {
        return throw("At least one of the Selling or Buying must be selected");
    }
    let sales_party = PARTIES[..5].contains(&applicable.as_str());
    if !selling && sales_party {
        return throw(format!(
            "Selling must be checked, if Applicable For is selected as {applicable}"
        ));
    }
    if !buying && PARTIES[5..].contains(&applicable.as_str()) {
        return throw(format!(
            "Buying must be checked, if Applicable For is selected as {applicable}"
        ));
    }
    for (low, high, label) in [("min_amt", "max_amt", "Amt"), ("min_qty", "max_qty", "Qty")] {
        let (min, max) = (number(doc, low), number(doc, high));
        if min != 0.0 && max != 0.0 && min > max {
            return throw(format!("Min {label} can not be greater than Max {label}"));
        }
    }
    // validate_recursion
    if product {
        if (!text(doc, "free_item").is_empty() || flag(doc, "same_item")) && number(doc, "recurse_for") <= 0.0
        {
            doc.insert("recurse_for".into(), Value::from(1));
        }
        if flag(doc, "is_recursive") {
            if apply_on == "Transaction" {
                return throw("Is Recursive is not supported when Apply On is Transaction");
            }
            let over = number(doc, "apply_recursion_over");
            if over > number(doc, "min_qty") {
                return throw("Min Qty should be greater than Recurse Over Qty");
            }
            if over < 0.0 {
                return throw("Recurse Over Qty cannot be less than 0");
            }
        }
    }
    // cleanup_fields_value: hanya field pilihan yang dipertahankan
    for (label, field) in APPLY_ON {
        if label != apply_on {
            doc.insert(field.into(), Value::Array(Vec::new()));
        }
    }
    for party in PARTIES {
        if party != applicable {
            doc.insert(scrub(party), Value::Null);
        }
    }
    let kind = text(doc, "rate_or_discount").to_string();
    for label in ["Rate", "Discount Percentage", "Discount Amount"] {
        if label != kind {
            doc.insert(scrub(label), Value::from(0));
        }
    }
    if flag(doc, "mixed_conditions") && flag(doc, "same_item") {
        doc.insert("same_item".into(), Value::from(false));
    }
    for label in ["Item Code", "Item Group", "Brand"] {
        if label != other {
            doc.insert(format!("other_{}", scrub(label)), Value::Null);
        }
    }
    // validate_rate_or_discount dan batas diskon
    if number(doc, "rate") < 0.0 {
        return throw("Rate can not be negative");
    }
    if product && text(doc, "free_item").is_empty() {
        if flag(doc, "mixed_conditions") {
            return throw("Free item code is not selected");
        }
        doc.insert("same_item".into(), Value::from(true));
    }
    if kind == "Discount Percentage" {
        for row in rows(doc, "items") {
            let item = text(row, "item_code").to_string();
            let max = number(&lookup(ctx, "Item", &item)?, "max_discount");
            if max != 0.0 && number(doc, "discount_percentage") > max {
                return throw(format!("Max discount allowed for item: {item} is {max}%"));
            }
        }
    }
    let (currency, price_list) = (text(doc, "currency"), text(doc, "for_price_list"));
    if !currency.is_empty() && !price_list.is_empty() {
        let expected = text(&lookup(ctx, "Price List", price_list)?, "currency").to_string();
        if !expected.is_empty() && expected != currency {
            return throw(format!(
                "Currency should be same as Price List Currency: {expected}"
            ));
        }
    }
    let (from, upto) = (text(doc, "valid_from"), text(doc, "valid_upto"));
    if flag(doc, "is_cumulative") && (from.is_empty() || upto.is_empty()) {
        return throw("Valid from and valid upto fields are mandatory for the cumulative");
    }
    if !from.is_empty() && !upto.is_empty() && from > upto {
        return throw("Valid Upto date cannot be before Valid From date");
    }
    if assigns(text(doc, "condition")) {
        return throw("Invalid condition expression");
    }
    if flag(doc, "mixed_conditions") && flag(doc, "is_recursive") {
        return throw("Recursive Discounts with Mixed condition is not supported by the system");
    }
    if text(doc, "margin_type").is_empty() {
        doc.insert("margin_rate_or_amount".into(), Value::from(0));
    }
    Ok(())
}

impl Controller for PricingRule {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut doc = as_map(self)?;
        validate_rule(ctx, &mut doc)?;
        *self = from_map(doc)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::assigns;

    #[test]
    fn only_assignments_are_rejected() {
        assert!(assigns("customer = 'A'"));
        assert!(assigns("doc.qty=1"));
        assert!(!assigns("qty == 1"));
        assert!(!assigns("qty >= 1"));
        assert!(!assigns("a and b"));
    }
}
