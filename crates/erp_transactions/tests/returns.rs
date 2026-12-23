//! Retur (`sales_and_purchase_return.py`): dokumen retur dan batas qty yang bisa diretur.

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Error, Registry, Result, Row, test_store};

use erp_transactions::returns::{STOCK_OVER_RETURN_ERROR, make_return_doc, validate_return};
use erp_transactions::value::float;

const DOCTYPES: &[&str] = &[
    r#"{"name": "Company", "module": "Setup", "autoname": "field:company_name", "fields": [
        {"fieldname": "company_name", "fieldtype": "Data", "label": "Company"},
        {"fieldname": "default_currency", "fieldtype": "Data", "label": "Currency"},
        {"fieldname": "default_warehouse_for_sales_return", "fieldtype": "Data", "label": "Warehouse"}]}"#,
    r#"{"name": "Sales Invoice", "module": "Accounts", "is_submittable": 1, "fields": [
        {"fieldname": "customer", "fieldtype": "Data", "label": "Customer"},
        {"fieldname": "company", "fieldtype": "Data", "label": "Company"},
        {"fieldname": "currency", "fieldtype": "Data", "label": "Currency"},
        {"fieldname": "conversion_rate", "fieldtype": "Float", "label": "Rate"},
        {"fieldname": "posting_date", "fieldtype": "Date", "label": "Date"},
        {"fieldname": "posting_time", "fieldtype": "Time", "label": "Time"},
        {"fieldname": "is_return", "fieldtype": "Check", "label": "Is Return"},
        {"fieldname": "return_against", "fieldtype": "Data", "label": "Return Against"},
        {"fieldname": "update_stock", "fieldtype": "Check", "label": "Update Stock"},
        {"fieldname": "items", "fieldtype": "Table", "options": "Sales Invoice Item"}]}"#,
    r#"{"name": "Sales Invoice Item", "module": "Accounts", "istable": 1, "fields": [
        {"fieldname": "item_code", "fieldtype": "Data", "label": "Item"},
        {"fieldname": "item_name", "fieldtype": "Data", "label": "Item Name"},
        {"fieldname": "qty", "fieldtype": "Float", "label": "Qty"},
        {"fieldname": "stock_qty", "fieldtype": "Float", "label": "Stock Qty"},
        {"fieldname": "uom", "fieldtype": "Data", "label": "UOM"},
        {"fieldname": "stock_uom", "fieldtype": "Data", "label": "Stock UOM"},
        {"fieldname": "conversion_factor", "fieldtype": "Float", "label": "Factor"},
        {"fieldname": "rate", "fieldtype": "Currency", "label": "Rate"},
        {"fieldname": "amount", "fieldtype": "Currency", "label": "Amount"},
        {"fieldname": "warehouse", "fieldtype": "Data", "label": "Warehouse"},
        {"fieldname": "sales_invoice_item", "fieldtype": "Data", "label": "Source Row"}]}"#,
];

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn invoice(ctx: &mut Ctx<'_>, name: &str, against: &str, child: &str, qty: f64) -> Result<()> {
    ctx.store.insert(
        "Sales Invoice",
        row(
            json!({"name": name, "docstatus": 1, "customer": "A", "company": "C", "currency": "IDR",
            "conversion_rate": 1.0, "posting_date": "2026-01-01", "posting_time": "10:00:00",
            "is_return": i32::from(!against.is_empty()), "return_against": against}),
        ),
    )?;
    let source = if against.is_empty() { "" } else { "r1" };
    ctx.store.insert(
        "Sales Invoice Item",
        row(
            json!({"name": child, "parent": name, "parenttype": "Sales Invoice", "parentfield": "items",
            "idx": 1, "docstatus": 1, "item_code": "Pena", "item_name": "Pena", "qty": qty,
            "stock_qty": qty, "uom": "Nos", "stock_uom": "Nos", "conversion_factor": 1.0, "rate": 100.0,
            "amount": qty * 100.0, "sales_invoice_item": source}),
        ),
    )
}

fn draft(customer: &str, qty: f64) -> Value {
    json!({"customer": customer, "company": "C", "currency": "IDR", "conversion_rate": 1.0,
        "posting_date": "2026-01-02", "is_return": 1, "return_against": "SI-1",
        "items": [{"idx": 1, "item_code": "Pena", "item_name": "Pena", "qty": qty, "rate": 100.0,
            "conversion_factor": 1.0, "sales_invoice_item": "r1"}]})
}

fn message(result: Result<()>) -> (String, String) {
    match result {
        Err(e) => (e.kind().to_string(), e.to_string()),
        Ok(()) => (String::new(), String::new()),
    }
}

#[test]
fn return_documents_take_what_is_left() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?.load_json(DOCTYPES)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.store.insert(
        "Company",
        row(json!({"name": "C", "company_name": "C", "default_currency": "IDR"})),
    )?;
    invoice(&mut ctx, "SI-1", "", "r1", 5.0)?;

    let doc = Value::Object(make_return_doc(&mut ctx, "Sales Invoice", "SI-1", None, false)?);
    assert_eq!(doc["return_against"], json!("SI-1"));
    assert_eq!(doc["is_return"], json!(1));
    assert_eq!(float(&doc["items"][0], "qty"), -5.0);
    assert_eq!(float(&doc["items"][0], "stock_qty"), -5.0);
    assert_eq!(doc["items"][0]["sales_invoice_item"], json!("r1"));
    assert_eq!(float(&doc, "grand_total"), -500.0);

    invoice(&mut ctx, "SI-2", "SI-1", "r2", -2.0)?;
    let doc = Value::Object(make_return_doc(&mut ctx, "Sales Invoice", "SI-1", None, false)?);
    assert_eq!(float(&doc["items"][0], "qty"), -3.0);
    assert_eq!(float(&doc["items"][0], "stock_qty"), -3.0);

    validate_return(&mut ctx, "Sales Invoice", &draft("A", -3.0))?;
    let (kind, text) = message(validate_return(&mut ctx, "Sales Invoice", &draft("A", -4.0)));
    assert_eq!(kind, STOCK_OVER_RETURN_ERROR, "{text}");
    let (_, text) = message(validate_return(&mut ctx, "Sales Invoice", &draft("A", 1.0)));
    assert!(text.contains("must be negative"), "{text}");
    let (_, text) = message(validate_return(&mut ctx, "Sales Invoice", &draft("B", -1.0)));
    assert!(text.contains("does not match"), "{text}");

    let mut empty = draft("A", -1.0);
    empty["items"] = json!([]);
    let result = validate_return(&mut ctx, "Sales Invoice", &empty);
    assert!(matches!(result, Err(Error::Validation { .. })), "{result:?}");
    Ok(())
}
