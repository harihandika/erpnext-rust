//! Endpoint `accounts_controller.py`: aturan ongkos kirim, uang muka, dan data company.

use erp_transactions::accounts_endpoints::{
    apply_shipping_rule, get_missing_company_details, update_company_master_and_address,
};
use erp_transactions::advances::set_advances;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Company", "module": "Setup", "fields": [
        {"fieldname": "default_currency", "fieldtype": "Data"},
        {"fieldname": "default_advance_received_account", "fieldtype": "Data"},
        {"fieldname": "company_logo", "fieldtype": "Data"}, {"fieldname": "website", "fieldtype": "Data"},
        {"fieldname": "phone_no", "fieldtype": "Data"}, {"fieldname": "email", "fieldtype": "Data"}]}"#,
    r#"{"name": "Sales Order", "module": "Selling", "fields": [
        {"fieldname": "company", "fieldtype": "Data"},
        {"fieldname": "company_address", "fieldtype": "Data"},
        {"fieldname": "company_address_display", "fieldtype": "Small Text"}]}"#,
    r#"{"name": "Account", "module": "Accounts", "fields": [{"fieldname": "company", "fieldtype": "Data"}]}"#,
    r#"{"name": "Party Type", "module": "Setup", "fields": [{"fieldname": "account_type", "fieldtype": "Data"}]}"#,
    r#"{"name": "Journal Entry", "module": "Accounts", "fields": [
        {"fieldname": "posting_date", "fieldtype": "Date"}, {"fieldname": "remark", "fieldtype": "Data"}]}"#,
    r#"{"name": "Journal Entry Account", "module": "Accounts", "istable": 1, "fields": [
        {"fieldname": "account", "fieldtype": "Data"}, {"fieldname": "party_type", "fieldtype": "Data"},
        {"fieldname": "party", "fieldtype": "Data"}, {"fieldname": "is_advance", "fieldtype": "Data"},
        {"fieldname": "credit_in_account_currency", "fieldtype": "Currency"},
        {"fieldname": "debit_in_account_currency", "fieldtype": "Currency"},
        {"fieldname": "reference_type", "fieldtype": "Data"}, {"fieldname": "reference_name", "fieldtype": "Data"},
        {"fieldname": "exchange_rate", "fieldtype": "Float"}]}"#,
    r#"{"name": "Payment Entry", "module": "Accounts", "fields": [
        {"fieldname": "payment_type", "fieldtype": "Data"}, {"fieldname": "party_type", "fieldtype": "Data"},
        {"fieldname": "party", "fieldtype": "Data"}, {"fieldname": "paid_from", "fieldtype": "Data"},
        {"fieldname": "unallocated_amount", "fieldtype": "Currency"},
        {"fieldname": "source_exchange_rate", "fieldtype": "Float"},
        {"fieldname": "posting_date", "fieldtype": "Date"}, {"fieldname": "remarks", "fieldtype": "Data"},
        {"fieldname": "book_advance_payments_in_separate_party_account", "fieldtype": "Check"}]}"#,
    r#"{"name": "Shipping Rule", "module": "Accounts", "fields": [
        {"fieldname": "label", "fieldtype": "Data"}, {"fieldname": "shipping_rule_type", "fieldtype": "Data"},
        {"fieldname": "calculate_based_on", "fieldtype": "Data"},
        {"fieldname": "shipping_amount", "fieldtype": "Currency"}, {"fieldname": "account", "fieldtype": "Data"},
        {"fieldname": "cost_center", "fieldtype": "Data"},
        {"fieldname": "conditions", "fieldtype": "Table", "options": "Shipping Rule Condition"}]}"#,
    r#"{"name": "Shipping Rule Condition", "module": "Accounts", "istable": 1, "fields": [
        {"fieldname": "from_value", "fieldtype": "Float"}, {"fieldname": "to_value", "fieldtype": "Float"},
        {"fieldname": "shipping_amount", "fieldtype": "Currency"}]}"#,
    r#"{"name": "Sales Invoice", "module": "Accounts", "fields": [
        {"fieldname": "company", "fieldtype": "Data"}, {"fieldname": "currency", "fieldtype": "Data"},
        {"fieldname": "conversion_rate", "fieldtype": "Float"},
        {"fieldname": "base_net_total", "fieldtype": "Currency"},
        {"fieldname": "taxes", "fieldtype": "Table", "options": "Sales Taxes and Charges"}]}"#,
    r#"{"name": "Sales Taxes and Charges", "module": "Accounts", "istable": 1, "fields": [
        {"fieldname": "charge_type", "fieldtype": "Data"}]}"#,
];

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn num(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => s.parse().unwrap_or(f64::NAN),
        _ => f64::NAN,
    }
}

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    reg.load_json(DOCTYPES)?;
    Ok(reg)
}

fn insert(ctx: &mut Ctx<'_>, doctype: &str, value: Value) -> Result<()> {
    ctx.store.insert(doctype, row(value))
}

#[test]
fn shipping_rule_adds_one_tax_row() -> Result<()> {
    let reg = registry()?;
    let mut db = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *db, &reg, "Administrator");
    insert(
        &mut ctx,
        "Company",
        json!({"name": "Co", "default_currency": "IDR"}),
    )?;
    insert(
        &mut ctx,
        "Shipping Rule",
        json!({"name": "R", "label": "Ongkir", "shipping_rule_type": "Selling",
            "calculate_based_on": "Net Total", "account": "Freight - Co", "cost_center": "Main"}),
    )?;
    for (i, (from, to, amount)) in [(0.0, 100.0, 10.0), (101.0, 0.0, 20.0)].into_iter().enumerate() {
        insert(
            &mut ctx,
            "Shipping Rule Condition",
            json!({"name": format!("c{i}"), "parent": "R", "parenttype": "Shipping Rule",
                "parentfield": "conditions", "idx": i + 1, "from_value": from, "to_value": to,
                "shipping_amount": amount}),
        )?;
    }
    let mut doc = json!({"company": "Co", "currency": "IDR", "conversion_rate": 1.0,
        "shipping_rule": "R", "base_net_total": 500.0, "taxes": [],
        "items": [{"item_code": "A", "idx": 1, "qty": 1.0, "rate": 500.0, "conversion_factor": 1.0}]});
    apply_shipping_rule(&mut ctx, "Sales Invoice", &mut doc)?;
    apply_shipping_rule(&mut ctx, "Sales Invoice", &mut doc)?;
    let taxes = doc["taxes"].as_array().cloned().unwrap_or_default();
    assert_eq!(taxes.len(), 1);
    assert_eq!(taxes[0]["account_head"], Value::from("Freight - Co"));
    assert_eq!(num(&taxes[0]["tax_amount"]), 20.0);
    Ok(())
}

#[test]
fn advances_are_allocated_in_order() -> Result<()> {
    let reg = registry()?;
    let mut db = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *db, &reg, "Administrator");
    insert(
        &mut ctx,
        "Company",
        json!({"name": "Co", "default_currency": "IDR", "default_advance_received_account": "Adv - Co"}),
    )?;
    insert(
        &mut ctx,
        "Account",
        json!({"name": "Debtors - Co", "company": "Co"}),
    )?;
    insert(
        &mut ctx,
        "Party Type",
        json!({"name": "Customer", "account_type": "Receivable"}),
    )?;
    insert(
        &mut ctx,
        "Journal Entry",
        json!({"name": "JV-1", "docstatus": 1, "posting_date": "2026-01-01", "remark": "DP"}),
    )?;
    insert(
        &mut ctx,
        "Journal Entry Account",
        json!({"name": "jva1", "parent": "JV-1", "parenttype": "Journal Entry", "parentfield": "accounts",
            "idx": 1, "docstatus": 1, "account": "Debtors - Co", "party_type": "Customer", "party": "K",
            "is_advance": "Yes", "credit_in_account_currency": 30.0, "exchange_rate": 1.0}),
    )?;
    for (name, account, amount) in [("PE-1", "Debtors - Co", 100.0), ("PE-2", "Other", 50.0)] {
        insert(
            &mut ctx,
            "Payment Entry",
            json!({"name": name, "docstatus": 1, "payment_type": "Receive", "party_type": "Customer",
                "party": "K", "paid_from": account, "unallocated_amount": amount,
                "source_exchange_rate": 1.0, "posting_date": "2026-01-02"}),
        )?;
    }
    let mut doc = json!({"company": "Co", "customer": "K", "debit_to": "Debtors - Co",
        "party_account_currency": "IDR", "base_grand_total": 80.0, "items": [],
        "advances": [{"reference_name": "lama"}]});
    set_advances(&mut ctx, "Sales Invoice", &mut doc)?;
    let advances = doc["advances"].as_array().cloned().unwrap_or_default();
    assert_eq!(advances.len(), 2);
    assert_eq!(advances[0]["reference_name"], Value::from("JV-1"));
    assert_eq!(num(&advances[0]["allocated_amount"]), 30.0);
    assert_eq!(advances[1]["reference_name"], Value::from("PE-1"));
    assert_eq!(num(&advances[1]["allocated_amount"]), 50.0);
    assert_eq!(num(&advances[1]["advance_amount"]), 100.0);
    Ok(())
}

#[test]
fn company_details_are_completed() -> Result<()> {
    let reg = registry()?;
    let mut db = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *db, &reg, "Administrator");
    insert(
        &mut ctx,
        "Company",
        json!({"name": "Co", "default_currency": "IDR"}),
    )?;
    insert(&mut ctx, "Sales Order", json!({"name": "SO-1", "company": "Co"}))?;
    let missing = get_missing_company_details(&mut ctx, "Sales Order", "SO-1")?;
    assert_eq!(missing["company"], Value::from("Co"));
    assert_eq!(missing["address_line"], Value::from(""));

    let details = json!({"email": "a@co.test", "phone_no": "021", "company_logo": "/l.png",
        "website": "co.test", "address_title": "Co", "address_type": "Billing",
        "address_line1": "Jalan 1", "city": "Jakarta", "country": "Indonesia"});
    insert(
        &mut ctx,
        "Country",
        json!({"name": "Indonesia", "country_name": "Indonesia"}),
    )?;
    update_company_master_and_address(&mut ctx, "Sales Order", "SO-1", "Co", &details)?;
    let company = ctx.store.find("Company", &[("name", Value::from("Co"))])?;
    assert_eq!(company[0]["email"], Value::from("a@co.test"));
    let order = ctx.store.find("Sales Order", &[("name", Value::from("SO-1"))])?;
    let display = order[0]["company_address_display"].as_str().unwrap_or_default();
    assert!(
        display.contains("Jalan 1<br>") && display.contains("Jakarta<br>"),
        "{display}"
    );
    assert_eq!(
        get_missing_company_details(&mut ctx, "Sales Order", "SO-1")?,
        Value::Bool(false)
    );

    let invalid = json!({"email": "salah"});
    assert!(update_company_master_and_address(&mut ctx, "Sales Order", "SO-1", "Co", &invalid).is_err());
    Ok(())
}
