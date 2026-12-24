//! Pratinjau ledger (`erpnext/controllers/ledger_preview.py`): entri uji coba diformat lalu dibatalkan.

use erp_transactions::ledger_preview::{Voucher, accounting_ledger_preview, stock_ledger_preview};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, test_store};

const DOCTYPES: &[&str] = &[
    r#"{"name": "GL Entry", "module": "Accounts", "fields": [
        {"fieldname": "voucher_type", "fieldtype": "Data"}, {"fieldname": "voucher_no", "fieldtype": "Data"},
        {"fieldname": "posting_date", "fieldtype": "Date"}, {"fieldname": "account", "fieldtype": "Data"},
        {"fieldname": "debit", "fieldtype": "Currency"}, {"fieldname": "credit", "fieldtype": "Currency"},
        {"fieldname": "against", "fieldtype": "Data"}, {"fieldname": "party_type", "fieldtype": "Data"},
        {"fieldname": "party", "fieldtype": "Data"}, {"fieldname": "cost_center", "fieldtype": "Data"},
        {"fieldname": "against_voucher_type", "fieldtype": "Data"},
        {"fieldname": "against_voucher", "fieldtype": "Data"}]}"#,
    r#"{"name": "Stock Ledger Entry", "module": "Stock", "fields": [
        {"fieldname": "voucher_type", "fieldtype": "Data"}, {"fieldname": "voucher_no", "fieldtype": "Data"},
        {"fieldname": "item_code", "fieldtype": "Data"}, {"fieldname": "stock_uom", "fieldtype": "Data"},
        {"fieldname": "actual_qty", "fieldtype": "Float"},
        {"fieldname": "qty_after_transaction", "fieldtype": "Float"},
        {"fieldname": "warehouse", "fieldtype": "Data"}, {"fieldname": "incoming_rate", "fieldtype": "Float"},
        {"fieldname": "valuation_rate", "fieldtype": "Float"}, {"fieldname": "stock_value", "fieldtype": "Float"},
        {"fieldname": "stock_value_difference", "fieldtype": "Float"}]}"#,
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

#[test]
fn preview_formats_entries_and_rolls_back() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?.load_json(DOCTYPES)?;
    let mut db = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *db, &reg, "Administrator");
    let report = vec![
        json!({"fieldname": "account", "label": "Account", "fieldtype": "Link"}),
        json!({"fieldname": "debit", "label": "Debit", "fieldtype": "Currency"}),
        json!({"fieldname": "credit", "label": "Credit", "fieldtype": "Currency", "hidden": 1}),
        json!({"fieldname": "remarks", "label": "Remarks", "fieldtype": "Data"}),
    ];
    let voucher = Voucher {
        doctype: "Sales Invoice",
        name: "SI-1",
        company_currency: "IDR",
    };
    // Request POST pun tidak menyimpan hasil pratinjau.
    let preview = ctx.transaction_with(true, |ctx| {
        accounting_ledger_preview(ctx, voucher, &report, |ctx| {
            ctx.store.insert(
                "GL Entry",
                row(
                    json!({"name": "g1", "voucher_type": "Sales Invoice", "voucher_no": "SI-1",
                    "posting_date": "2026-01-02", "account": "Debtors", "debit": 10.0, "credit": 0.0}),
                ),
            )
        })
    })?;
    assert_eq!(preview.columns.len(), 2);
    assert_eq!(preview.columns[1]["options"], Value::from("IDR"));
    let first = preview.data.first().cloned().unwrap_or_default();
    assert_eq!(first.len(), 10);
    assert_eq!(first[1], Value::from("Debtors"));
    assert_eq!(num(&first[2]), 10.0);
    assert_eq!(first[3], Value::from(""));
    assert!(ctx.store.find("GL Entry", &[])?.is_empty());

    let receipt = Voucher {
        doctype: "Delivery Note",
        name: "DN-1",
        company_currency: "IDR",
    };
    let preview = stock_ledger_preview(&mut ctx, receipt, false, &[], |ctx| {
        ctx.store.insert(
            "Stock Ledger Entry",
            row(
                json!({"name": "s1", "voucher_type": "Delivery Note", "voucher_no": "DN-1",
                "item_code": "A", "actual_qty": -4.0, "stock_value_difference": -200.0}),
            ),
        )
    })?;
    let first = preview.data.first().cloned().unwrap_or_default();
    // in_qty 0 ditampilkan kosong, out_qty 4, rate keluar 50.
    assert_eq!(first[2], Value::from(""));
    assert_eq!(num(&first[3]), 4.0);
    assert_eq!(num(&first[7]), 50.0);
    assert!(ctx.store.find("Stock Ledger Entry", &[])?.is_empty());

    let invoice = Voucher {
        doctype: "Sales Invoice",
        name: "SI-1",
        company_currency: "IDR",
    };
    assert!(
        stock_ledger_preview(&mut ctx, invoice, false, &[], |_| Ok(()))?
            .data
            .is_empty()
    );
    // Flag tidak terbawa ke transaksi berikutnya.
    ctx.transaction(|ctx| ctx.store.insert("GL Entry", row(json!({"name": "g2"}))))?;
    assert_eq!(ctx.store.find("GL Entry", &[])?.len(), 1);
    Ok(())
}
