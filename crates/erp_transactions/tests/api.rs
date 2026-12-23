//! Fungsi whitelist mesin transaksi (TRX-09) lewat `/api/method` (`method::execute`).

use erp_transactions::api::{
    CHECK_ITEM_QUALITY_INSPECTION, GET_EXISTING_DRAFTS, GET_INVOICE_ITEM_RETURNED_QTY, GET_PAYMENT_DATA,
    GET_PERIOD_DATE_RANGES, GET_ROUND_OFF_APPLICABLE_ACCOUNTS, GET_ROUNDING_TAX_SETTINGS,
    IS_INVOICE_RETURNABLE,
};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, method, single, test_store};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Sales Order", "module": "Test", "autoname": "Prompt", "is_submittable": 1, "fields": [
        {"fieldname": "customer", "fieldtype": "Data"}]}"#,
    r#"{"name": "Sales Invoice", "module": "Test", "autoname": "Prompt", "is_submittable": 1, "fields": [
        {"fieldname": "customer", "fieldtype": "Data"}, {"fieldname": "is_return", "fieldtype": "Check"},
        {"fieldname": "return_against", "fieldtype": "Link", "options": "Sales Invoice"},
        {"fieldname": "items", "fieldtype": "Table", "options": "Sales Invoice Item"},
        {"fieldname": "payments", "fieldtype": "Table", "options": "Sales Invoice Payment"}]}"#,
    r#"{"name": "Sales Invoice Item", "module": "Test", "istable": 1, "fields": [
        {"fieldname": "sales_order", "fieldtype": "Link", "options": "Sales Order"},
        {"fieldname": "sales_invoice_item", "fieldtype": "Data"}, {"fieldname": "qty", "fieldtype": "Float"},
        {"fieldname": "stock_qty", "fieldtype": "Float"},
        {"fieldname": "conversion_factor", "fieldtype": "Float"}]}"#,
    r#"{"name": "Sales Invoice Payment", "module": "Test", "istable": 1, "fields": [
        {"fieldname": "mode_of_payment", "fieldtype": "Data"}, {"fieldname": "amount", "fieldtype": "Currency"}]}"#,
    r#"{"name": "Purchase Invoice", "module": "Test", "autoname": "Prompt", "is_submittable": 1, "fields": [
        {"fieldname": "reference_type", "fieldtype": "Link", "options": "DocType"},
        {"fieldname": "reference_name", "fieldtype": "Dynamic Link", "options": "reference_type"}]}"#,
];

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_party::register(&mut reg)?;
    reg.load_json(DOCTYPES)?;
    erp_transactions::register(&mut reg);
    Ok(reg)
}

fn call(ctx: &mut Ctx<'_>, path: &str, args: Value) -> Result<Value> {
    let args: Row = args.as_object().cloned().unwrap_or_default();
    method::execute(ctx, path, "GET", args)
}

#[test]
fn whitelisted_methods() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    for (name, start, end) in [
        ("2026", "2026-01-01", "2026-12-31"),
        ("2026-27", "2026-07-01", "2027-03-31"),
    ] {
        let year = json!({"name": name, "year": name, "year_start_date": start, "year_end_date": end,
            "disabled": 0, "docstatus": 0});
        ctx.store
            .insert("Fiscal Year", year.as_object().cloned().unwrap_or_default())?;
    }

    let ranges = call(
        &mut ctx,
        GET_PERIOD_DATE_RANGES,
        json!({"period": "Quarterly", "fiscal_year": "2026"}),
    )?;
    assert_eq!(
        ranges,
        json!([
            ["2026-01-01", "2026-03-31"],
            ["2026-04-01", "2026-06-30"],
            ["2026-07-01", "2026-09-30"],
            ["2026-10-01", "2026-12-31"]
        ])
    );
    // tahun buku pendek: periode terakhir berhenti di akhir tahun
    let ranges = call(
        &mut ctx,
        GET_PERIOD_DATE_RANGES,
        json!({"period": "Half-Yearly", "fiscal_year": "2026-27"}),
    )?;
    assert_eq!(
        ranges,
        json!([["2026-07-01", "2026-12-31"], ["2027-01-01", "2027-03-31"]])
    );
    let monthly = call(
        &mut ctx,
        GET_PERIOD_DATE_RANGES,
        json!({"period": "Monthly", "fiscal_year": "2026"}),
    )?;
    assert_eq!(monthly.as_array().map(Vec::len), Some(12));
    assert_eq!(monthly[1], json!(["2026-02-01", "2026-02-28"]));
    for args in [
        json!({"period": "Weekly", "fiscal_year": "2026"}),
        json!({"period": "Monthly", "fiscal_year": "1999"}),
        json!({"period": "Monthly", "year_start_date": "2026-01-01"}),
    ] {
        assert!(call(&mut ctx, GET_PERIOD_DATE_RANGES, args).is_err());
    }

    single::set_value(&mut ctx, "Accounts Settings", &[("round_row_wise_tax", json!(1))])?;
    assert_eq!(call(&mut ctx, GET_ROUNDING_TAX_SETTINGS, json!({}))?, json!(1));
    let accounts = json!({"company": "_C", "account_list": ["PPN"]});
    assert_eq!(
        call(&mut ctx, GET_ROUND_OFF_APPLICABLE_ACCOUNTS, accounts)?,
        Value::Null
    );

    // harus login
    ctx.user = "Guest".to_string();
    assert!(call(&mut ctx, GET_ROUNDING_TAX_SETTINGS, json!({})).is_err());
    Ok(())
}

fn insert(ctx: &mut Ctx<'_>, doctype: &str, v: Value) -> Result<()> {
    let mut row: Row = v.as_object().cloned().unwrap_or_default();
    row.entry("docstatus").or_insert(Value::from(0));
    ctx.store.insert(doctype, row)
}

/// Baris child table `parentfield` milik `parent`.
fn child(ctx: &mut Ctx<'_>, doctype: &str, parent: &str, name: &str, v: Value) -> Result<()> {
    let mut row: Row = v.as_object().cloned().unwrap_or_default();
    let (parenttype, parentfield) = match doctype {
        "Sales Invoice Payment" => ("Sales Invoice", "payments"),
        _ => ("Sales Invoice", "items"),
    };
    for (key, value) in [
        ("name", name),
        ("parent", parent),
        ("parenttype", parenttype),
        ("parentfield", parentfield),
    ] {
        row.insert(key.to_string(), Value::from(value));
    }
    row.insert("idx".into(), Value::from(1));
    insert(ctx, doctype, Value::Object(row))
}

fn invoice(ctx: &mut Ctx<'_>, name: &str, docstatus: i64, return_against: Option<&str>) -> Result<()> {
    insert(
        ctx,
        "Sales Invoice",
        json!({"name": name, "docstatus": docstatus, "customer": "C1", "return_against": return_against,
            "is_return": i64::from(return_against.is_some())}),
    )
}

#[test]
fn drafts_returns_and_inspection() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    const ITEM: &str = "Sales Invoice Item";

    insert(&mut ctx, "Sales Order", json!({"name": "SO-1", "docstatus": 1}))?;
    for (name, docstatus) in [("INV-1", 1), ("DRAFT-1", 0), ("DRAFT-2", 0), ("DONE-1", 1)] {
        invoice(&mut ctx, name, docstatus, None)?;
    }
    child(&mut ctx, ITEM, "DRAFT-1", "d1", json!({"sales_order": "SO-1"}))?;
    child(&mut ctx, ITEM, "DRAFT-1", "d1b", json!({"sales_order": "SO-1"}))?;
    child(&mut ctx, ITEM, "DRAFT-2", "d2", json!({"sales_order": "SO-2"}))?;
    child(&mut ctx, ITEM, "DONE-1", "d3", json!({"sales_order": "SO-1"}))?;
    insert(
        &mut ctx,
        "Purchase Invoice",
        json!({"name": "PI-1", "reference_type": "Sales Order", "reference_name": "SO-1"}),
    )?;
    let drafts = |source: &str, name: &str, target: &str| json!({"source_doctype": source, "source_name": name, "target_doctype": target});
    assert_eq!(
        call(
            &mut ctx,
            GET_EXISTING_DRAFTS,
            drafts("Sales Order", "SO-1", "Sales Invoice")
        )?,
        json!(["DRAFT-1"])
    );
    // Dynamic Link di induk
    assert_eq!(
        call(
            &mut ctx,
            GET_EXISTING_DRAFTS,
            drafts("Sales Order", "SO-1", "Purchase Invoice")
        )?,
        json!(["PI-1"])
    );
    assert!(
        call(
            &mut ctx,
            GET_EXISTING_DRAFTS,
            drafts("Sales Order", "SO-1", "Tidak Ada")
        )
        .is_err()
    );

    // retur: RET-1 submit mengembalikan sebagian R1, RET-2 masih draft
    child(
        &mut ctx,
        ITEM,
        "INV-1",
        "R1",
        json!({"qty": 5.0, "stock_qty": 10.0, "conversion_factor": 2.0}),
    )?;
    child(
        &mut ctx,
        ITEM,
        "INV-1",
        "R2",
        json!({"qty": 3.0, "stock_qty": 3.0, "conversion_factor": 1.0}),
    )?;
    invoice(&mut ctx, "RET-1", 1, Some("INV-1"))?;
    invoice(&mut ctx, "RET-2", 0, Some("INV-1"))?;
    let back = |row: &str, qty: f64, factor: f64| json!({"sales_invoice_item": row, "qty": -qty, "stock_qty": -qty * factor, "conversion_factor": factor});
    child(&mut ctx, ITEM, "RET-1", "x1", back("R1", 2.0, 2.0))?;
    child(&mut ctx, ITEM, "RET-2", "x2", back("R2", 3.0, 1.0))?;
    let returned = |invoice: &str, row: &str| json!({"doctype": "Sales Invoice", "invoice": invoice, "customer": "C1", "item_row_name": row});
    assert_eq!(
        call(&mut ctx, GET_INVOICE_ITEM_RETURNED_QTY, returned("INV-1", "R1"))?,
        json!({"qty": 2.0, "qty_in_stock_uom": 4.0, "stock_qty": 4.0})
    );
    assert_eq!(
        call(&mut ctx, GET_INVOICE_ITEM_RETURNED_QTY, returned("INV-1", "R2"))?,
        json!({"qty": null, "qty_in_stock_uom": null, "stock_qty": null})
    );
    assert_eq!(
        call(&mut ctx, GET_INVOICE_ITEM_RETURNED_QTY, returned("RET-1", "x1"))?,
        Value::Null
    );
    let returnable = json!({"doctype": "Sales Invoice", "invoice": "INV-1"});
    assert_eq!(
        call(&mut ctx, IS_INVOICE_RETURNABLE, returnable.clone())?,
        json!(true)
    );
    invoice(&mut ctx, "RET-3", 1, Some("INV-1"))?;
    child(&mut ctx, ITEM, "RET-3", "x3", back("R1", 3.0, 2.0))?;
    child(&mut ctx, ITEM, "RET-3", "x4", back("R2", 3.0, 1.0))?;
    assert_eq!(
        call(&mut ctx, IS_INVOICE_RETURNABLE, returnable.clone())?,
        json!(false)
    );
    let wrong = json!({"doctype": "Sales Order", "invoice": "SO-1"});
    assert!(call(&mut ctx, IS_INVOICE_RETURNABLE, wrong).is_err());

    child(
        &mut ctx,
        "Sales Invoice Payment",
        "INV-1",
        "p1",
        json!({"mode_of_payment": "Cash", "amount": 100.0}),
    )?;
    assert_eq!(
        call(&mut ctx, GET_PAYMENT_DATA, json!({"invoice": "INV-1"}))?,
        json!([{"mode_of_payment": "Cash", "amount": 100.0}])
    );
    assert_eq!(
        call(&mut ctx, GET_PAYMENT_DATA, json!({"invoice": "INV-404"}))?,
        json!([])
    );

    for (name, inspect) in [("I1", 1), ("I2", 0)] {
        insert(
            &mut ctx,
            "Item",
            json!({"name": name, "item_code": name, "item_group": "G", "stock_uom": "Nos",
                "inspection_required_before_delivery": inspect}),
        )?;
    }
    let items = json!([{"item_code": "I1"}, {"item_code": "I2"}]);
    let inspect = |doctype: &str, docstatus: i64| json!({"doctype": doctype, "docstatus": docstatus, "items": items.to_string()});
    assert_eq!(
        call(
            &mut ctx,
            CHECK_ITEM_QUALITY_INSPECTION,
            inspect("Sales Invoice", 0)
        )?,
        json!([{"item_code": "I1"}])
    );
    assert_eq!(
        call(&mut ctx, CHECK_ITEM_QUALITY_INSPECTION, inspect("Stock Entry", 0))?,
        items
    );
    assert_eq!(
        call(
            &mut ctx,
            CHECK_ITEM_QUALITY_INSPECTION,
            inspect("Journal Entry", 0)
        )?,
        json!([])
    );
    single::set_value(
        &mut ctx,
        "Stock Settings",
        &[(
            "allow_to_make_quality_inspection_after_purchase_or_delivery",
            json!(1),
        )],
    )?;
    assert_eq!(
        call(
            &mut ctx,
            CHECK_ITEM_QUALITY_INSPECTION,
            inspect("Sales Invoice", 1)
        )?,
        items
    );

    // tanpa role: tidak boleh melihat draft maupun pembayaran
    insert(
        &mut ctx,
        "User",
        json!({"name": "tamu@x.com", "email": "tamu@x.com", "first_name": "Tamu", "enabled": 1,
            "user_type": "System User"}),
    )?;
    ctx.user = "tamu@x.com".to_string();
    assert_eq!(
        call(
            &mut ctx,
            GET_EXISTING_DRAFTS,
            drafts("Sales Order", "SO-1", "Sales Invoice")
        )?,
        json!([])
    );
    assert!(call(&mut ctx, GET_PAYMENT_DATA, json!({"invoice": "INV-1"})).is_err());
    assert!(call(&mut ctx, IS_INVOICE_RETURNABLE, returnable).is_err());
    Ok(())
}
