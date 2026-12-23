//! Laporan tren (`erpnext/controllers/trends.py`): kolom periode, pengelompokan, rincian `group_by`, dan total.

use erp_transactions::trends::{TrendFilters, get_columns, get_data, get_period_month_ranges};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, test_store};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Company", "module": "Setup", "fields": [
        {"fieldname": "default_currency", "fieldtype": "Data", "label": "Currency"}]}"#,
    r#"{"name": "Fiscal Year", "module": "Accounts", "fields": [
        {"fieldname": "year_start_date", "fieldtype": "Date", "label": "Start"},
        {"fieldname": "year_end_date", "fieldtype": "Date", "label": "End"},
        {"fieldname": "disabled", "fieldtype": "Check", "label": "Disabled"}]}"#,
    r#"{"name": "Customer", "module": "Selling", "fields": [
        {"fieldname": "customer_name", "fieldtype": "Data", "label": "Name"},
        {"fieldname": "territory", "fieldtype": "Data", "label": "Territory"}]}"#,
    r#"{"name": "Sales Order", "module": "Selling", "is_submittable": 1, "fields": [
        {"fieldname": "company", "fieldtype": "Data", "label": "Company"},
        {"fieldname": "customer", "fieldtype": "Data", "label": "Customer"},
        {"fieldname": "status", "fieldtype": "Data", "label": "Status"},
        {"fieldname": "transaction_date", "fieldtype": "Date", "label": "Date"},
        {"fieldname": "items", "fieldtype": "Table", "options": "Sales Order Item"}]}"#,
    r#"{"name": "Sales Order Item", "module": "Selling", "istable": 1, "fields": [
        {"fieldname": "item_code", "fieldtype": "Data", "label": "Item"},
        {"fieldname": "stock_qty", "fieldtype": "Float", "label": "Qty"},
        {"fieldname": "base_net_amount", "fieldtype": "Currency", "label": "Amount"}]}"#,
];

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn order(ctx: &mut Ctx<'_>, name: &str, customer: &str, on: &str, status: &str) -> Result<()> {
    ctx.store.insert(
        "Sales Order",
        row(
            json!({"name": name, "docstatus": 1, "company": "C", "customer": customer, "status": status,
            "transaction_date": on}),
        ),
    )
}

fn line(ctx: &mut Ctx<'_>, order: &str, idx: i64, item: &str, qty: f64, amount: f64) -> Result<()> {
    ctx.store.insert(
        "Sales Order Item",
        row(
            json!({"name": format!("{order}-{idx}"), "parent": order, "parenttype": "Sales Order",
            "parentfield": "items", "idx": idx, "docstatus": 1, "item_code": item, "stock_qty": qty,
            "base_net_amount": amount}),
        ),
    )
}

/// Nilai baris sebagai teks; angka dibulatkan dua desimal supaya sama di semua `Store`.
fn show(data: &[Vec<Value>]) -> Vec<Vec<String>> {
    data.iter()
        .map(|r| {
            r.iter()
                .map(|v| match v {
                    Value::Null => "-".to_string(),
                    Value::String(s) => s.clone(),
                    other => format!("{}", other.as_f64().unwrap_or(f64::NAN)),
                })
                .collect()
        })
        .collect()
}

#[test]
fn quarterly_sales_order_trends() -> Result<()> {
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
    for (name, label) in [("K1", "Satu"), ("K2", "Dua")] {
        ctx.store.insert(
            "Customer",
            row(json!({"name": name, "customer_name": label, "territory": "ID"})),
        )?;
    }
    order(&mut ctx, "SO-1", "K1", "2026-02-10", "To Bill")?;
    line(&mut ctx, "SO-1", 1, "A", 2.0, 20.0)?;
    line(&mut ctx, "SO-1", 2, "B", 1.0, 5.0)?;
    order(&mut ctx, "SO-2", "K2", "2026-07-01", "To Bill")?;
    line(&mut ctx, "SO-2", 1, "A", 3.0, 30.0)?;
    order(&mut ctx, "SO-3", "K1", "2026-11-30", "Closed")?;
    line(&mut ctx, "SO-3", 1, "A", 100.0, 1000.0)?;
    order(&mut ctx, "SO-4", "K1", "2025-12-31", "To Bill")?;
    line(&mut ctx, "SO-4", 1, "A", 100.0, 1000.0)?;

    let mut filters = TrendFilters {
        period: "Quarterly".into(),
        based_on: "Customer".into(),
        group_by: Some("Item".into()),
        fiscal_year: "2026".into(),
        company: "C".into(),
        ..TrendFilters::default()
    };
    let conditions = get_columns(&mut ctx, &mut filters, "Sales Order")?;
    assert_eq!(conditions.columns.len(), 4 + 1 + 8 + 2);
    assert_eq!(conditions.columns[5], Value::from("Jan-Mar (Qty):Float:120"));
    assert_eq!(conditions.company_currency.as_deref(), Some("IDR"));

    let data = show(&get_data(&mut ctx, &filters, &conditions)?);
    let expected: Vec<Vec<&str>> = vec![
        vec![
            "K1", "Satu", "ID", "IDR", "", "3", "25", "-", "-", "-", "-", "-", "-", "3", "25",
        ],
        vec![
            "", "", "", "IDR", "A", "2", "20", "-", "-", "-", "-", "-", "-", "2", "20",
        ],
        vec![
            "", "", "", "IDR", "B", "1", "5", "-", "-", "-", "-", "-", "-", "1", "5",
        ],
        vec![
            "K2", "Dua", "ID", "IDR", "", "-", "-", "-", "-", "3", "30", "-", "-", "3", "30",
        ],
        vec![
            "", "", "", "IDR", "A", "-", "-", "-", "-", "3", "30", "-", "-", "3", "30",
        ],
        vec![
            "'Total'", "-", "-", "-", "-", "3", "25", "0", "0", "3", "30", "0", "0", "6", "55",
        ],
    ];
    assert_eq!(data, expected);

    let mut same = TrendFilters {
        group_by: Some("Customer".into()),
        ..filters.clone()
    };
    assert_eq!(
        get_columns(&mut ctx, &mut same, "Sales Order")
            .err()
            .map(|e| e.to_string())
            .as_deref(),
        Some("'Based On' and 'Group By' can not be the same")
    );
    let months = get_period_month_ranges(&mut ctx, "Half-Yearly", "2026")?;
    assert_eq!(months.first().map(Vec::len), Some(6));
    Ok(())
}
