//! Bagian dasar `StockController` (TRX-04-005): item harus ada, faktor konversi satuan stok, rate per satuan stok,
//! item dari customer, peringatan rate nol, validasi gudang, referensi Closed/On Hold, dan pasangan item-gudang.
//!
//! Skenario mengikuti `erpnext/controllers/tests/test_stock_controller.py` dan `stock/tests/test_utils.py`.
//! Sales Order dan Sales Invoice di sini DocType uji kecil (DocType aslinya ada di crate modul).

use std::collections::BTreeSet;

use erp_transactions::stock_controller::{
    check_for_on_hold_or_closed_status, check_zero_rate, get_item_warehouses, get_stock_qty_sign,
    has_stock_update, validate, validate_items_exist, validate_warehouse,
};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Sales Order", "module": "Test", "autoname": "Prompt", "is_submittable": 1, "fields": [
        {"fieldname": "status", "fieldtype": "Data"}]}"#,
    r#"{"name": "Sales Invoice", "module": "Test", "autoname": "Prompt", "is_submittable": 1, "fields": [
        {"fieldname": "update_stock", "fieldtype": "Check"}]}"#,
];

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    reg.load_json(DOCTYPES)?;
    Ok(reg)
}

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn insert(ctx: &mut Ctx<'_>, doctype: &str, v: Value) -> Result<()> {
    let mut r = row(v);
    r.entry("docstatus").or_insert(Value::from(0));
    ctx.store.insert(doctype, r)
}

macro_rules! setup {
    ($ctx:ident) => {
        let reg = registry()?;
        let mut store = test_store(&reg)?;
        let mut $ctx = Ctx::new(&mut *store, &reg, "Administrator");
        fixtures(&mut $ctx)?;
    };
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    for (name, stock, provided) in [("_I", 1, 0), ("_S", 0, 0), ("_CP", 1, 1)] {
        insert(
            ctx,
            "Item",
            json!({"name": name, "item_code": name, "item_name": name, "stock_uom": "Nos",
                "is_stock_item": stock, "is_customer_provided_item": provided, "disabled": 0}),
        )?;
    }
    for (name, company, disabled, group, lft, rgt) in [
        ("W-A", "_C", 0, 0, 1, 2),
        ("W-Off", "_C", 1, 0, 3, 4),
        ("W-X", "_X", 0, 0, 5, 6),
        ("W-G", "_C", 0, 1, 7, 8),
    ] {
        insert(
            ctx,
            "Warehouse",
            json!({"name": name, "warehouse_name": name, "company": company, "disabled": disabled,
                "is_group": group, "lft": lft, "rgt": rgt}),
        )?;
    }
    for (name, status) in [
        ("SO-1", "Closed"),
        ("SO-2", "To Deliver and Bill"),
        ("SO-3", "On Hold"),
    ] {
        insert(
            ctx,
            "Sales Order",
            json!({"name": name, "status": status, "docstatus": 1}),
        )?;
    }
    Ok(())
}

fn message<T>(result: Result<T>) -> String {
    result.err().map(|e| e.to_string()).unwrap_or_default()
}

fn kind<T>(result: Result<T>) -> String {
    result.err().map(|e| e.kind().to_string()).unwrap_or_default()
}

fn items(doc: &Value) -> &[Value] {
    doc.get("items")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
}

fn num(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(Value::as_f64).unwrap_or(f64::NAN)
}

#[test]
fn items_must_exist() -> Result<()> {
    setup!(ctx);
    let doc = json!({"items": [{"item_code": "_I"}, {"item_code": "_Z"}, {"item_code": "_Z"}]});
    assert_eq!(
        message(validate_items_exist(&mut ctx, &doc)),
        "Items _Z do not exist in the Item master."
    );
    validate_items_exist(&mut ctx, &json!({"items": [{"item_code": "_I"}]}))?;
    validate_items_exist(&mut ctx, &json!({}))?;
    Ok(())
}

#[test]
fn conversion_factor_rate_and_customer_provided() -> Result<()> {
    setup!(ctx);
    let mut doc = json!({"items": [
        {"item_code": "_I", "uom": "Nos", "stock_uom": "Nos", "conversion_factor": 2.0, "rate": 10.0},
        {"item_code": "_I", "uom": "Box", "stock_uom": "Nos", "conversion_factor": 12.0, "rate": 120.0},
        {"item_code": "_CP", "uom": "Nos", "stock_uom": "Nos", "conversion_factor": 1.0, "rate": 7.0},
        {"item_code": "_S", "uom": "Jam", "stock_uom": "Nos", "conversion_factor": 0, "rate": 5.0}]});
    let messages = validate(&mut ctx, "Sales Order", &mut doc)?;
    assert_eq!(
        messages,
        [
            "Conversion factor for item <strong>_I</strong> has been reset to 1.0 as the uom <strong>Nos</strong> \
          is same as stock uom <strong>Nos</strong>."
        ]
    );
    let rows = items(&doc);
    assert_eq!(num(&rows[0], "conversion_factor"), 1.0);
    assert_eq!(num(&rows[0], "stock_uom_rate"), 10.0);
    assert_eq!(num(&rows[1], "stock_uom_rate"), 10.0);
    assert_eq!(num(&rows[3], "stock_uom_rate"), 5.0);
    assert_eq!(num(&rows[2], "allow_zero_valuation_rate"), 1.0);
    assert!(rows[0].get("allow_zero_valuation_rate").is_none());

    // dokumen stok lain tidak mengisi rate per satuan stok
    let mut doc = json!({"items": [{"item_code": "_I", "uom": "Box", "stock_uom": "Nos", "rate": 1.0}]});
    validate(&mut ctx, "Stock Entry", &mut doc)?;
    assert!(items(&doc)[0].get("stock_uom_rate").is_none());
    Ok(())
}

#[test]
fn zero_rate_warnings() -> Result<()> {
    setup!(ctx);
    let doc = json!({"items": [
        {"idx": 1, "item_code": "_I", "valuation_rate": 0, "allow_zero_valuation_rate": 0},
        {"idx": 2, "item_code": "_I", "valuation_rate": 0, "allow_zero_valuation_rate": 1},
        {"idx": 3, "item_code": "_S", "valuation_rate": 0, "allow_zero_valuation_rate": 0},
        {"idx": 4, "item_code": "_I", "incoming_rate": 0.0, "allow_zero_valuation_rate": 0},
        {"idx": 5, "item_code": "_I", "valuation_rate": 0},
        {"idx": 6, "item_code": "_I", "valuation_rate": 3.5, "allow_zero_valuation_rate": 0}]});
    let warn = |n: u32| {
        format!(
            "Row #{n}: Item <strong>_I</strong> has zero rate but 'Allow Zero Valuation Rate' is not enabled."
        )
    };
    assert_eq!(
        check_zero_rate(&mut ctx, "Delivery Note", &doc)?,
        [warn(1), warn(4)]
    );
    assert!(check_zero_rate(&mut ctx, "Sales Order", &doc)?.is_empty());
    // incoming rate nol hanya diperingatkan bila dokumen memposting stok
    let mut no_stock = doc.clone();
    no_stock["update_stock"] = json!(0);
    assert_eq!(check_zero_rate(&mut ctx, "Sales Invoice", &no_stock)?, [warn(1)]);
    Ok(())
}

#[test]
fn warehouse_checks() -> Result<()> {
    setup!(ctx);
    let doc = |w: &str| {
        json!({"company": "_C", "items": [{"item_code": "_I", "warehouse": "W-A"},
        {"item_code": "_I", "target_warehouse": w}]})
    };
    validate_warehouse(&mut ctx, &doc("W-A"))?;
    assert_eq!(
        message(validate_warehouse(&mut ctx, &doc("W-Off"))),
        "Disabled Warehouse W-Off cannot be used for this transaction."
    );
    assert_eq!(
        message(validate_warehouse(&mut ctx, &doc("W-X"))),
        "Warehouse W-X does not belong to company _C"
    );
    assert_eq!(
        kind(validate_warehouse(&mut ctx, &doc("W-X"))),
        "InvalidWarehouseCompany"
    );
    assert_eq!(
        message(validate_warehouse(&mut ctx, &doc("W-G"))),
        "Group node warehouse is not allowed to select for transactions"
    );
    let packed = json!({"company": "_C", "items": [], "packed_items": [{"warehouse": "W-G"}]});
    assert!(validate_warehouse(&mut ctx, &packed).is_err());
    Ok(())
}

#[test]
fn closed_or_on_hold_references() -> Result<()> {
    setup!(ctx);
    let doc = json!({"items": [
        {"against_sales_order": "SO-1"}, {"against_sales_order": "SO-2"},
        {"against_sales_order": "SO-3", "skip": 0}, {"against_sales_order": "SO-1"}, {}]});
    let result =
        check_for_on_hold_or_closed_status(&mut ctx, &doc, "Sales Order", "against_sales_order", None);
    assert_eq!(
        message(check_for_on_hold_or_closed_status(
            &mut ctx,
            &doc,
            "Sales Order",
            "against_sales_order",
            None
        )),
        "<strong>Sales Order</strong> <strong>SO-1</strong> status is <strong>Closed</strong>.<br>\
         <strong>Sales Order</strong> <strong>SO-3</strong> status is <strong>On Hold</strong>."
    );
    assert_eq!(kind(result), "InvalidStatusError");

    let doc = json!({"items": [{"against_sales_order": "SO-1", "skip": 1}, {"against_sales_order": "SO-2"},
        {"against_sales_order": "SO-3", "skip": 1}]});
    check_for_on_hold_or_closed_status(&mut ctx, &doc, "Sales Order", "against_sales_order", Some("skip"))?;
    Ok(())
}

#[test]
fn stock_update_sign_and_item_warehouses() -> Result<()> {
    setup!(ctx);
    assert!(has_stock_update(&ctx, "Delivery Note", &json!({})));
    assert!(!has_stock_update(
        &ctx,
        "Sales Invoice",
        &json!({"update_stock": 0})
    ));
    assert!(has_stock_update(
        &ctx,
        "Sales Invoice",
        &json!({"update_stock": 1})
    ));
    assert!(!has_stock_update(
        &ctx,
        "POS Invoice",
        &json!({"update_stock": 1})
    ));

    assert_eq!(get_stock_qty_sign("Purchase Receipt", &json!({})), 1);
    assert_eq!(
        get_stock_qty_sign("Purchase Invoice", &json!({"update_stock": 1})),
        1
    );
    assert_eq!(
        get_stock_qty_sign("Purchase Invoice", &json!({"update_stock": 0})),
        -1
    );
    assert_eq!(get_stock_qty_sign("Delivery Note", &json!({})), -1);

    let doc = json!({"set_warehouse": "W-A",
        "items": [{"item_code": "_I", "warehouse": "W-B"},
            {"item_code": "_X", "rm_item_code": "_R", "s_warehouse": "W-C"}, {"warehouse": "W-E"}],
        "packed_items": [{"item_code": "_P", "target_warehouse": "W-D"}]});
    let pairs = |list: &[(&str, &str)]| -> BTreeSet<(String, String)> {
        list.iter()
            .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
            .collect()
    };
    assert_eq!(
        get_item_warehouses(&doc),
        pairs(&[
            ("_I", "W-A"),
            ("_I", "W-B"),
            ("_R", "W-A"),
            ("_R", "W-C"),
            ("_P", "W-A"),
            ("_P", "W-D")
        ])
    );
    Ok(())
}
