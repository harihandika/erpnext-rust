//! `TransactionBase` (`erpnext/utilities/transaction_base.py`): waktu posting, UOM bilangan bulat, dokumen
//! sebelumnya, rate yang sama, field default tabel, mata uang akun pihak, dan `process_item_selection`.

use erp_transactions::transaction_base::{
    PreviousDoc, UOM_MUST_BE_INTEGER_ERROR, process_item_selection, reset_default_field_value,
    validate_currency_for_party_account, validate_item_stock_uom_is_integer, validate_posting_time,
    validate_rate_with_reference_doc, validate_uom_is_integer, validate_with_previous_doc,
};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{Map, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, single, test_store};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Sales Order", "module": "Test", "autoname": "Prompt", "is_submittable": 1, "fields": [
        {"fieldname": "company", "fieldtype": "Data", "label": "Company"},
        {"fieldname": "currency", "fieldtype": "Data", "label": "Currency"},
        {"fieldname": "set_warehouse", "fieldtype": "Data", "label": "Warehouse"},
        {"fieldname": "items", "fieldtype": "Table", "options": "Sales Order Item"},
        {"fieldname": "taxes", "fieldtype": "Table", "options": "Sales Taxes and Charges"}]}"#,
    r#"{"name": "Sales Order Item", "module": "Test", "istable": 1, "fields": [
        {"fieldname": "item_code", "fieldtype": "Data", "label": "Item"},
        {"fieldname": "item_name", "fieldtype": "Data", "label": "Item Name"},
        {"fieldname": "qty", "fieldtype": "Float", "label": "Qty"},
        {"fieldname": "uom", "fieldtype": "Data", "label": "UOM"},
        {"fieldname": "stock_uom", "fieldtype": "Data", "label": "Stock UOM"},
        {"fieldname": "conversion_factor", "fieldtype": "Float", "label": "Conversion"},
        {"fieldname": "stock_qty", "fieldtype": "Float", "label": "Stock Qty"},
        {"fieldname": "rate", "fieldtype": "Currency", "label": "Rate"},
        {"fieldname": "price_list_rate", "fieldtype": "Currency", "label": "Price List Rate"},
        {"fieldname": "item_tax_rate", "fieldtype": "Code", "label": "Tax Rate"},
        {"fieldname": "warehouse", "fieldtype": "Data", "label": "Warehouse"},
        {"fieldname": "so_detail", "fieldtype": "Data", "label": "Detail"},
        {"fieldname": "prev_order", "fieldtype": "Data", "label": "Previous"}]}"#,
    r#"{"name": "Selling Settings", "module": "Test", "issingle": 1, "fields": [
        {"fieldname": "maintain_same_rate_action", "fieldtype": "Data", "label": "Action"},
        {"fieldname": "role_to_override_stop_action", "fieldtype": "Data", "label": "Role"}]}"#,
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
    Ok(reg)
}

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn message<T>(result: Result<T>) -> String {
    result.err().map(|e| e.to_string()).unwrap_or_default()
}

fn kind<T>(result: Result<T>) -> String {
    result.err().map_or_else(String::new, |e| e.kind().to_string())
}

fn num(v: &Value, key: &str) -> f64 {
    match v.get(key) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => s.parse().unwrap_or(f64::NAN),
        _ => f64::NAN,
    }
}

fn txt<'v>(v: &'v Value, key: &str) -> &'v str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

macro_rules! setup {
    ($ctx:ident) => {
        let reg = registry()?;
        let mut store = test_store(&reg)?;
        let mut $ctx = Ctx::new(&mut *store, &reg, "Administrator");
        $ctx.clock = || {
            NaiveDate::from_ymd_opt(2026, 12, 23)
                .unwrap_or_default()
                .and_hms_opt(8, 0, 0)
                .unwrap_or_default()
        };
        fixtures(&mut $ctx)?;
    };
}

fn insert(ctx: &mut Ctx<'_>, doctype: &str, v: Value) -> Result<()> {
    let mut r = row(v);
    r.entry("docstatus").or_insert(Value::from(0));
    ctx.store.insert(doctype, r)
}

fn child(ctx: &mut Ctx<'_>, doctype: &str, parent: (&str, &str, &str), idx: usize, v: Value) -> Result<()> {
    let (parenttype, name, field) = parent;
    let mut r: Map<String, Value> = row(v);
    r.insert("name".into(), Value::from(format!("{name}-{field}-{idx}")));
    r.insert("parent".into(), Value::from(name));
    r.insert("parenttype".into(), Value::from(parenttype));
    r.insert("parentfield".into(), Value::from(field));
    r.insert("idx".into(), Value::from(idx));
    insert(ctx, doctype, Value::Object(r))
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    insert(
        ctx,
        "Currency",
        json!({"name": "IDR", "currency_name": "IDR", "enabled": 1}),
    )?;
    insert(
        ctx,
        "Company",
        json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR"}),
    )?;
    for (name, currency) in [("PPN - C", "IDR"), ("Piutang USD", "USD")] {
        insert(
            ctx,
            "Account",
            json!({"name": name, "account_name": name, "company": "_C", "account_currency": currency,
                "is_group": 0, "lft": 0, "rgt": 0}),
        )?;
    }
    for (name, enabled, whole) in [("Nos", 1, 1), ("Lama", 0, 0)] {
        insert(
            ctx,
            "UOM",
            json!({"name": name, "uom_name": name, "enabled": enabled, "must_be_whole_number": whole}),
        )?;
    }
    insert(
        ctx,
        "Item Group",
        json!({"name": "_G", "item_group_name": "_G", "is_group": 0, "lft": 1, "rgt": 2}),
    )?;
    insert(
        ctx,
        "Item",
        json!({"name": "_I", "item_code": "_I", "item_name": "Barang I", "item_group": "_G",
            "stock_uom": "Nos", "is_stock_item": 0, "disabled": 0, "has_variants": 0}),
    )?;
    insert(
        ctx,
        "Item Tax Template",
        json!({"name": "T5 - C", "title": "T5", "company": "_C", "disabled": 0}),
    )?;
    child(
        ctx,
        "Item Tax Template Detail",
        ("Item Tax Template", "T5 - C", "taxes"),
        1,
        json!({"tax_type": "PPN - C", "tax_rate": 5.0, "not_applicable": 0}),
    )?;
    child(
        ctx,
        "Item Tax",
        ("Item", "_I", "taxes"),
        1,
        json!({"item_tax_template": "T5 - C", "tax_category": "", "valid_from": "2026-01-01"}),
    )?;
    insert(
        ctx,
        "Price List",
        json!({"name": "Jual", "price_list_name": "Jual", "currency": "IDR", "enabled": 1, "selling": 1,
            "buying": 0, "price_not_uom_dependent": 0}),
    )?;
    insert(
        ctx,
        "Item Price",
        json!({"name": "IP-1", "item_code": "_I", "price_list": "Jual", "uom": "Nos", "packing_unit": 0,
            "price_list_rate": 100.0, "valid_from": "2026-01-01", "currency": "IDR", "selling": 1}),
    )?;
    insert(
        ctx,
        "Sales Order",
        json!({"name": "SO-1", "docstatus": 1, "company": "_C", "currency": "IDR"}),
    )?;
    child(
        ctx,
        "Sales Order Item",
        ("Sales Order", "SO-1", "items"),
        1,
        json!({"item_code": "_I", "uom": "Nos", "rate": 100.0}),
    )?;
    Ok(())
}

#[test]
fn posting_time_and_whole_number_uom() -> Result<()> {
    setup!(ctx);
    let mut doc = json!({});
    validate_posting_time(&ctx, &mut doc, false)?;
    assert_eq!(txt(&doc, "posting_date"), "2026-12-23");
    let mut doc = json!({"set_posting_time": 1, "posting_date": "2026-01-01", "posting_time": "25:00:00"});
    assert_eq!(
        message(validate_posting_time(&ctx, &mut doc, false)),
        "Invalid Posting Time"
    );

    let doc = |uom: &str, qty: f64| {
        json!({"items": [{"idx": 1, "item_code": "_I", "uom": uom, "qty": qty,
        "stock_qty": qty}]})
    };
    validate_uom_is_integer(&mut ctx, "Sales Order", &doc("Nos", 2.0), "uom", &["qty"], None)?;
    let fraction = validate_uom_is_integer(&mut ctx, "Sales Order", &doc("Nos", 1.5), "uom", &["qty"], None);
    assert_eq!(kind(fraction), UOM_MUST_BE_INTEGER_ERROR);
    assert_eq!(
        message(validate_uom_is_integer(
            &mut ctx,
            "Sales Order",
            &doc("Lama", 1.0),
            "uom",
            &["qty"],
            None
        )),
        "Unit of Measure Lama is disabled."
    );
    let stock = validate_item_stock_uom_is_integer(
        &mut ctx,
        "Sales Order",
        &doc("Box", 2.5),
        "item_code",
        &["stock_qty"],
        Some("Sales Order Item"),
        None,
    );
    assert_eq!(kind(stock), UOM_MUST_BE_INTEGER_ERROR);
    validate_item_stock_uom_is_integer(
        &mut ctx,
        "Sales Order",
        &doc("Box", 2.5),
        "item_code",
        &["stock_qty"],
        None,
        Some(&|r: &Value| num(r, "stock_qty") > 3.0),
    )?;
    Ok(())
}

#[test]
fn previous_documents_and_same_rate() -> Result<()> {
    setup!(ctx);
    let header = PreviousDoc {
        reference: "Sales Order",
        ref_dn_field: "prev_order",
        compare_fields: &[("company", "="), ("currency", "=")],
        is_child_table: false,
        allow_duplicate_prev_row_id: false,
    };
    let detail = PreviousDoc {
        reference: "Sales Order Item",
        ref_dn_field: "so_detail",
        compare_fields: &[("item_code", "="), ("uom", "=")],
        is_child_table: true,
        allow_duplicate_prev_row_id: false,
    };
    let item = |idx: i64, uom: &str, rate: f64| {
        json!({"idx": idx, "item_code": "_I", "uom": uom, "rate": rate,
        "so_detail": "SO-1-items-1", "prev_order": "SO-1"})
    };
    let doc = json!({"company": "_C", "currency": "IDR", "items": [item(1, "Nos", 100.0)]});
    validate_with_previous_doc(&mut ctx, "Sales Order", &doc, &[header, detail])?;

    let wrong = json!({"company": "_C", "currency": "USD", "items": [item(1, "Nos", 100.0)]});
    assert_eq!(
        message(validate_with_previous_doc(
            &mut ctx,
            "Sales Order",
            &wrong,
            &[header]
        )),
        "Incorrect value: Currency must be = IDR"
    );
    let wrong = json!({"company": "_C", "currency": "IDR", "items": [item(1, "Box", 100.0)]});
    assert_eq!(
        message(validate_with_previous_doc(
            &mut ctx,
            "Sales Order",
            &wrong,
            &[detail]
        )),
        "Incorrect value in row 1: UOM must be = Nos"
    );
    let twice = json!({"items": [item(1, "Nos", 100.0), item(2, "Nos", 100.0)]});
    assert_eq!(
        message(validate_with_previous_doc(
            &mut ctx,
            "Sales Order",
            &twice,
            &[detail]
        )),
        "Duplicate row 2 with same Sales Order Item"
    );
    // Retur tidak membandingkan satuan.
    let returned = json!({"is_return": 1, "items": [item(1, "Box", 100.0)]});
    validate_with_previous_doc(&mut ctx, "Sales Order", &returned, &[detail])?;

    let references = [("Sales Order", "prev_order", "so_detail")];
    let cheap = json!({"company": "_C", "items": [item(1, "Nos", 90.0)]});
    single::set_value(
        &mut ctx,
        "Selling Settings",
        &[("maintain_same_rate_action", Value::from("Warn"))],
    )?;
    validate_rate_with_reference_doc(&mut ctx, "Sales Order", &cheap, &references)?;
    single::set_value(
        &mut ctx,
        "Selling Settings",
        &[("maintain_same_rate_action", Value::from("Stop"))],
    )?;
    assert_eq!(
        message(validate_rate_with_reference_doc(
            &mut ctx,
            "Sales Order",
            &cheap,
            &references
        )),
        "Row #1: Rate must be same as Sales Order: SO-1 (90.0 / 100.0)"
    );
    Ok(())
}

#[test]
fn default_fields_and_party_account_currency() -> Result<()> {
    setup!(ctx);
    let mut doc = json!({"set_warehouse": "A", "items": [{"name": "r1", "warehouse": "A"},
        {"name": "r2", "warehouse": "B"}]});
    reset_default_field_value(
        &mut ctx,
        "Sales Order",
        &mut doc,
        None,
        "set_warehouse",
        "items",
        "warehouse",
    )?;
    assert!(doc.get("set_warehouse").is_some_and(Value::is_null));

    let before = json!({"set_warehouse": "A", "items": [{"name": "r1", "warehouse": "A"}]});
    let mut doc = json!({"set_warehouse": "B", "items": [{"name": "r1", "warehouse": "A"}]});
    reset_default_field_value(
        &mut ctx,
        "Sales Order",
        &mut doc,
        Some(&before),
        "set_warehouse",
        "items",
        "warehouse",
    )?;
    assert_eq!(txt(&doc["items"][0], "warehouse"), "B");
    assert_eq!(txt(&doc, "set_warehouse"), "B");

    let customer = |currency: &str| {
        json!({"default_currency": currency,
        "accounts": [{"company": "_C", "account": "Piutang USD"}]})
    };
    validate_currency_for_party_account(&mut ctx, "Customer", &customer("USD"))?;
    assert!(
        message(validate_currency_for_party_account(
            &mut ctx,
            "Customer",
            &customer("IDR")
        ))
        .starts_with("Receivable Account: Piutang USD (USD) must be in either")
    );
    Ok(())
}

#[test]
fn item_selection_fills_row_and_totals() -> Result<()> {
    setup!(ctx);
    single::set_value(
        &mut ctx,
        "Accounts Settings",
        &[("add_taxes_from_item_tax_template", Value::from(1))],
    )?;
    let mut doc = json!({"company": "_C", "currency": "IDR", "conversion_rate": 1.0,
        "selling_price_list": "Jual", "price_list_currency": "IDR", "plc_conversion_rate": 1.0,
        "items": [{"idx": 1, "item_code": "_I", "qty": 2.0}]});
    process_item_selection(&mut ctx, "Sales Order", &mut doc, &json!({"item_idx": 1}))?;

    let item = &doc["items"][0];
    assert_eq!(txt(item, "item_name"), "Barang I");
    assert_eq!(txt(item, "uom"), "Nos");
    assert_eq!(num(item, "conversion_factor"), 1.0);
    assert_eq!(num(item, "stock_qty"), 2.0);
    assert_eq!(num(item, "price_list_rate"), 100.0);
    assert_eq!(num(item, "rate"), 100.0);
    assert_eq!(num(item, "amount"), 200.0);
    assert_eq!(txt(&doc["taxes"][0], "account_head"), "PPN - C");
    assert_eq!(num(&doc["taxes"][0], "tax_amount"), 10.0);
    assert_eq!(num(&doc, "grand_total"), 210.0);

    let missing = process_item_selection(
        &mut ctx,
        "Sales Order",
        &mut doc,
        &json!({"item_idx": 1, "parentfield": "bukan"}),
    );
    assert_eq!(message(missing), "bukan is not a child table of Sales Order");
    Ok(())
}
