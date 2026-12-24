//! `BudgetValidation` (`controllers/budget_controller.py`).

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, store, test_store};

use erp_transactions::budget_controller::{BUDGET_ERROR, validate_document, validate_gl_map};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Company", "module": "Setup", "fields": [
        {"fieldname": "default_currency", "fieldtype": "Data", "label": "Currency"},
        {"fieldname": "exception_budget_approver_role", "fieldtype": "Data", "label": "Role"}]}"#,
    r#"{"name": "Fiscal Year", "module": "Accounts", "fields": [
        {"fieldname": "year_start_date", "fieldtype": "Date", "label": "Start"},
        {"fieldname": "year_end_date", "fieldtype": "Date", "label": "End"},
        {"fieldname": "disabled", "fieldtype": "Check", "label": "Disabled"}]}"#,
    r#"{"name": "Fiscal Year Company", "module": "Accounts", "istable": 1, "fields": [
        {"fieldname": "company", "fieldtype": "Data", "label": "Company"}]}"#,
    r#"{"name": "Cost Center", "module": "Accounts", "fields": [
        {"fieldname": "is_group", "fieldtype": "Check", "label": "Group"},
        {"fieldname": "lft", "fieldtype": "Int", "label": "Left"},
        {"fieldname": "rgt", "fieldtype": "Int", "label": "Right"}]}"#,
    r#"{"name": "Budget", "module": "Accounts", "is_submittable": 1, "fields": [
        {"fieldname": "company", "fieldtype": "Data", "label": "Company"},
        {"fieldname": "budget_against", "fieldtype": "Data", "label": "Against"},
        {"fieldname": "cost_center", "fieldtype": "Data", "label": "Cost Center"},
        {"fieldname": "account", "fieldtype": "Data", "label": "Account"},
        {"fieldname": "budget_amount", "fieldtype": "Currency", "label": "Amount"},
        {"fieldname": "budget_start_date", "fieldtype": "Date", "label": "Start"},
        {"fieldname": "budget_end_date", "fieldtype": "Date", "label": "End"},
        {"fieldname": "applicable_on_purchase_order", "fieldtype": "Check", "label": "PO"},
        {"fieldname": "action_if_annual_budget_exceeded_on_po", "fieldtype": "Data", "label": "PO Action"},
        {"fieldname": "applicable_on_booking_actual_expenses", "fieldtype": "Check", "label": "Actual"},
        {"fieldname": "action_if_annual_budget_exceeded", "fieldtype": "Data", "label": "Action"},
        {"fieldname": "commitment_version", "fieldtype": "Int", "label": "Version"}]}"#,
    r#"{"name": "Budget Distribution", "module": "Accounts", "istable": 1, "fields": [
        {"fieldname": "start_date", "fieldtype": "Date", "label": "Start"},
        {"fieldname": "amount", "fieldtype": "Currency", "label": "Amount"}]}"#,
    r#"{"name": "Purchase Order", "module": "Buying", "is_submittable": 1, "fields": [
        {"fieldname": "company", "fieldtype": "Data", "label": "Company"},
        {"fieldname": "status", "fieldtype": "Data", "label": "Status"},
        {"fieldname": "transaction_date", "fieldtype": "Date", "label": "Date"},
        {"fieldname": "conversion_rate", "fieldtype": "Float", "label": "Rate"},
        {"fieldname": "items", "fieldtype": "Table", "options": "Purchase Order Item"}]}"#,
    r#"{"name": "Purchase Order Item", "module": "Buying", "istable": 1, "fields": [
        {"fieldname": "expense_account", "fieldtype": "Data", "label": "Account"},
        {"fieldname": "cost_center", "fieldtype": "Data", "label": "Cost Center"},
        {"fieldname": "amount", "fieldtype": "Currency", "label": "Amount"},
        {"fieldname": "billed_amt", "fieldtype": "Currency", "label": "Billed"},
        {"fieldname": "base_net_amount", "fieldtype": "Currency", "label": "Net"},
        {"fieldname": "closed", "fieldtype": "Check", "label": "Closed"}]}"#,
    r#"{"name": "GL Entry", "module": "Accounts", "fields": [
        {"fieldname": "account", "fieldtype": "Data", "label": "Account"},
        {"fieldname": "company", "fieldtype": "Data", "label": "Company"},
        {"fieldname": "fiscal_year", "fieldtype": "Data", "label": "Fiscal Year"},
        {"fieldname": "is_cancelled", "fieldtype": "Check", "label": "Cancelled"},
        {"fieldname": "cost_center", "fieldtype": "Data", "label": "Cost Center"},
        {"fieldname": "posting_date", "fieldtype": "Date", "label": "Date"},
        {"fieldname": "debit", "fieldtype": "Currency", "label": "Debit"},
        {"fieldname": "credit", "fieldtype": "Currency", "label": "Credit"}]}"#,
];

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn order(ctx: &mut Ctx<'_>, name: &str, amount: f64) -> Result<()> {
    ctx.store.insert(
        "Purchase Order",
        row(
            json!({"name": name, "docstatus": 1, "company": "C", "status": "To Bill",
            "transaction_date": "2026-02-01", "conversion_rate": 1.0}),
        ),
    )?;
    ctx.store.insert(
        "Purchase Order Item",
        row(
            json!({"name": format!("{name}-1"), "parent": name, "parenttype": "Purchase Order",
            "parentfield": "items", "idx": 1, "docstatus": 1, "expense_account": "Exp",
            "cost_center": "Main", "amount": amount, "billed_amt": 0.0, "base_net_amount": amount,
            "closed": 0}),
        ),
    )
}

fn gl(debit: f64, credit: f64) -> Vec<Value> {
    vec![
        json!({"company": "C", "posting_date": "2026-03-01", "account": "Exp", "cost_center": "Main",
        "debit": debit, "credit": credit}),
    ]
}

fn kind(result: Result<()>) -> String {
    result.err().map_or_else(String::new, |e| e.kind().to_string())
}

#[test]
fn stop_actions_block_orders_and_gl_entries() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?.load_json(DOCTYPES)?;
    let mut db = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *db, &reg, "Administrator");
    ctx.store
        .insert("Company", row(json!({"name": "C", "default_currency": "IDR"})))?;
    ctx.store.insert(
        "Fiscal Year",
        row(
            json!({"name": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31",
            "disabled": 0}),
        ),
    )?;
    ctx.store
        .insert("Cost Center", row(json!({"name": "Main", "is_group": 0})))?;
    ctx.store.insert(
        "Budget",
        row(
            json!({"name": "B1", "docstatus": 1, "company": "C", "budget_against": "Cost Center",
            "cost_center": "Main", "account": "Exp", "budget_amount": 1000.0,
            "budget_start_date": "2026-01-01", "budget_end_date": "2026-12-31",
            "applicable_on_purchase_order": 1, "action_if_annual_budget_exceeded_on_po": "Stop",
            "applicable_on_booking_actual_expenses": 1, "action_if_annual_budget_exceeded": "Stop",
            "commitment_version": 0}),
        ),
    )?;
    let doc = json!({"company": "C", "transaction_date": "2026-02-01",
        "items": [{"expense_account": "Exp", "cost_center": "Main"}]});

    order(&mut ctx, "PO-1", 700.0)?;
    validate_document(&mut ctx, "Purchase Order", &doc)?;
    let budget = store::get(ctx.store, "Budget", "B1")?.unwrap_or_default();
    assert_eq!(
        frappe_core::num::cint(budget.get("commitment_version").unwrap_or(&Value::Null), 0),
        1
    );

    order(&mut ctx, "PO-2", 400.0)?;
    assert_eq!(
        kind(validate_document(&mut ctx, "Purchase Order", &doc)),
        BUDGET_ERROR
    );
    ctx.store
        .delete("Purchase Order", &[("name", Value::from("PO-2"))])?;

    validate_gl_map(&mut ctx, &gl(200.0, 0.0))?;
    assert_eq!(kind(validate_gl_map(&mut ctx, &gl(1500.0, 0.0))), BUDGET_ERROR);
    // Pembalikan mengurangi beban, jadi tidak diperiksa.
    validate_gl_map(&mut ctx, &gl(0.0, 1500.0))?;
    // DocType lain tidak diperiksa.
    validate_document(&mut ctx, "Sales Order", &doc)?;
    Ok(())
}
