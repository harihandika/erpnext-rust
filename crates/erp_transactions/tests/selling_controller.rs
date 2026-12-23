//! Bagian dasar `SellingController` (TRX-04-006): differential test komisi dan kontribusi tim sales terhadap
//! method Python asli (`golden/selling_commission.json`, dibuat `tools/golden/selling_commission.py`), serta
//! skenario batas diskon, harga jual, item ganda, gudang customer, customer diblokir, dan qty satuan stok.
//!
//! Skenario mengikuti `erpnext/selling/doctype/sales_order/test_sales_order.py` dan
//! `controllers/tests/test_selling_controller.py`. Sales Invoice, Sales Team, dan Selling Settings di sini DocType
//! uji kecil (DocType aslinya ada di crate modul).

use erp_transactions::selling_controller::{
    calculate_commission, calculate_contribution, ensure_customer_is_not_blocked, set_qty_as_per_stock_uom,
    validate, validate_for_duplicate_items, validate_item_type, validate_max_discount,
    validate_selling_price, validate_target_warehouse,
};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::num::Rounding;
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, single, test_store};

const DOCTYPES: &[&str] = &[
    r#"{"name": "Sales Invoice", "module": "Test", "autoname": "Prompt", "is_submittable": 1, "fields": [
        {"fieldname": "company", "fieldtype": "Data"}, {"fieldname": "customer", "fieldtype": "Data"},
        {"fieldname": "sales_partner", "fieldtype": "Data"},
        {"fieldname": "commission_rate", "fieldtype": "Float", "label": "Commission Rate"},
        {"fieldname": "amount_eligible_for_commission", "fieldtype": "Currency"},
        {"fieldname": "total_commission", "fieldtype": "Currency"},
        {"fieldname": "sales_team", "fieldtype": "Table", "options": "Sales Team"},
        {"fieldname": "items", "fieldtype": "Table", "options": "Sales Invoice Item"}]}"#,
    r#"{"name": "Sales Invoice Item", "module": "Test", "istable": 1, "fields": [
        {"fieldname": "item_code", "fieldtype": "Data"}, {"fieldname": "qty", "fieldtype": "Float"},
        {"fieldname": "stock_qty", "fieldtype": "Float"}, {"fieldname": "base_net_rate", "fieldtype": "Currency"},
        {"fieldname": "discount_amount", "fieldtype": "Currency"}]}"#,
    r#"{"name": "Sales Team", "module": "Test", "istable": 1, "fields": [
        {"fieldname": "sales_person", "fieldtype": "Data"},
        {"fieldname": "allocated_percentage", "fieldtype": "Float"},
        {"fieldname": "allocated_amount", "fieldtype": "Currency"},
        {"fieldname": "commission_rate", "fieldtype": "Percent"},
        {"fieldname": "incentives", "fieldtype": "Currency"}]}"#,
    r#"{"name": "Selling Settings", "module": "Test", "issingle": 1, "fields": [
        {"fieldname": "validate_selling_price", "fieldtype": "Check",
         "label": "Validate Selling Price for Item Against Purchase Rate or Valuation Rate"},
        {"fieldname": "editable_bundle_item_rates", "fieldtype": "Check"},
        {"fieldname": "allow_multiple_items", "fieldtype": "Check"}]}"#,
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
        $ctx.clock = || {
            NaiveDate::from_ymd_opt(2026, 12, 23)
                .and_then(|d| d.and_hms_opt(8, 0, 0))
                .unwrap_or_default()
        };
    };
}

fn message<T>(result: Result<T>) -> String {
    result.err().map(|e| e.to_string()).unwrap_or_default()
}

/// Nilai sama bila keduanya kosong (`None`/tidak ada) atau angka yang sama persis.
fn same(expected: Option<&Value>, actual: Option<&Value>) -> bool {
    let number = |v: Option<&Value>| v.and_then(Value::as_f64);
    number(expected) == number(actual)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[][..], Vec::as_slice)
}

fn check(ctx: &mut Ctx<'_>, case: &Value) -> Result<Vec<String>> {
    ctx.numbers.currency_precision = case["precision"].as_u64().and_then(|p| u32::try_from(p).ok());
    ctx.numbers.rounding =
        Rounding::from_setting(case["rounding"].as_str().unwrap_or("")).unwrap_or_default();
    let mut doc = case["doc"].clone();
    let previous = Some(&case["previous"]).filter(|p| !p.is_null());
    let result = calculate_commission(ctx, "Sales Invoice", &mut doc, previous)
        .and_then(|()| calculate_contribution(ctx, "Sales Invoice", &mut doc, previous));
    let expected = &case["result"];
    if let Some(error) = expected["error"].as_str() {
        let got = message(result);
        return Ok(if got == error {
            Vec::new()
        } else {
            vec![format!("error {error:?} != {got:?}")]
        });
    }
    result?;
    let mut errors = Vec::new();
    for key in [
        "commission_rate",
        "amount_eligible_for_commission",
        "total_commission",
    ] {
        if !same(expected.get(key), doc.get(key)) {
            errors.push(format!("{key}: {:?} != {:?}", expected.get(key), doc.get(key)));
        }
    }
    for (i, (e, a)) in list(&expected["sales_team"])
        .iter()
        .zip(list(&doc["sales_team"]))
        .enumerate()
    {
        for key in [
            "allocated_percentage",
            "allocated_amount",
            "commission_rate",
            "incentives",
        ] {
            if !same(e.get(key), a.get(key)) {
                errors.push(format!("tim {i}: {key}: {:?} != {:?}", e.get(key), a.get(key)));
            }
        }
    }
    Ok(errors)
}

#[test]
fn commission_and_contribution_match_python() -> Result<()> {
    let golden: Value = serde_json::from_str(include_str!("golden/selling_commission.json"))?;
    setup!(ctx);
    for (name, rate) in golden["partners"].as_object().into_iter().flatten() {
        insert(
            &mut ctx,
            "Sales Partner",
            json!({"name": name, "partner_name": name, "commission_rate": rate}),
        )?;
    }
    for (name, person) in golden["persons"].as_object().into_iter().flatten() {
        insert(
            &mut ctx,
            "Sales Person",
            json!({"name": name, "sales_person_name": name, "enabled": person[0], "commission_rate": person[1],
                "lft": 0, "rgt": 0, "is_group": 0}),
        )?;
    }
    let cases = list(&golden["cases"]);
    assert!(cases.len() >= 400);
    let mut failures = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        let errors = check(&mut ctx, case)?;
        if !errors.is_empty() {
            failures.push(format!("kasus {i}: {errors:?}"));
        }
        if failures.len() >= 10 {
            break;
        }
    }
    assert!(failures.is_empty(), "gagal: {failures:#?}");
    Ok(())
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    for (name, stock, sales, max_discount, last_purchase) in [
        ("_I", 1, 1, 10.0, 100.0),
        ("_S", 0, 1, 0.0, 0.0),
        ("_N", 1, 0, 0.0, 0.0),
    ] {
        insert(
            ctx,
            "Item",
            json!({"name": name, "item_code": name, "item_name": name, "stock_uom": "Nos",
                "is_stock_item": stock, "is_sales_item": sales, "max_discount": max_discount,
                "last_purchase_rate": last_purchase, "disabled": 0}),
        )?;
    }
    for (name, on_hold, release) in [
        ("_Ok", 0, Value::Null),
        ("_Hold", 1, Value::Null),
        ("_Until", 1, Value::from("2027-01-01")),
        ("_Past", 1, Value::from("2026-12-23")),
    ] {
        insert(
            ctx,
            "Customer",
            json!({"name": name, "customer_name": name, "on_hold": on_hold, "release_date": release,
                "disabled": 0}),
        )?;
    }
    Ok(())
}

#[test]
fn discount_price_and_stock_uom() -> Result<()> {
    setup!(ctx);
    fixtures(&mut ctx)?;
    let doc = |discount: f64, margin: f64, amount: f64| {
        json!({"items": [{"item_code": "_I", "discount_percentage": discount, "rate_with_margin": margin,
            "discount_amount": amount}, {"item_code": "_S", "discount_percentage": 90}]})
    };
    validate_max_discount(&mut ctx, "Sales Invoice", &doc(10.0, 200.0, 20.0))?;
    for over in [doc(10.5, 0.0, 0.0), doc(0.0, 200.0, 20.01)] {
        assert_eq!(
            message(validate_max_discount(&mut ctx, "Sales Invoice", &over)),
            "Maximum discount for Item _I is 10.0%"
        );
    }

    // harga jual hanya diperiksa bila diaktifkan
    let priced = |rate: f64, incoming: f64| {
        json!({"items": [{"idx": 1, "item_code": "_I", "item_name": "Barang", "conversion_factor": 2,
            "base_net_rate": rate, "incoming_rate": incoming}]})
    };
    validate_selling_price(&mut ctx, "Sales Invoice", &priced(1.0, 0.0))?;
    single::set_value(
        &mut ctx,
        "Selling Settings",
        &[("validate_selling_price", Value::from(1))],
    )?;
    validate_selling_price(&mut ctx, "Sales Invoice", &priced(200.0, 100.0))?;
    let low = message(validate_selling_price(
        &mut ctx,
        "Sales Invoice",
        &priced(199.0, 0.0),
    ));
    assert_eq!(
        low,
        "Row #1: Selling rate for item <strong>Barang</strong> is lower than its <strong>last purchase \
         rate</strong>.\n\t\t\t\t\tSelling <strong>net rate</strong> should be at least <strong>200.0</strong>.\
         <br><br>Alternatively,\n\t\t\t\t\tyou can disable '<strong>Validate Selling Price for Item Against \
         Purchase Rate or Valuation Rate</strong>' in Selling Settings to bypass\n\t\t\t\t\tthis validation."
    );
    let low = message(validate_selling_price(
        &mut ctx,
        "Sales Invoice",
        &priced(250.0, 130.0),
    ));
    assert!(low.contains("<strong>valuation rate</strong>") && low.contains("<strong>260.0</strong>"));
    // order memakai valuation_rate
    let order = json!({"items": [{"idx": 1, "item_code": "_I", "item_name": "Barang", "conversion_factor": 1,
        "base_net_rate": 120, "valuation_rate": 150, "incoming_rate": 0}]});
    assert!(validate_selling_price(&mut ctx, "Sales Order", &order).is_err());
    validate_selling_price(
        &mut ctx,
        "Sales Invoice",
        &json!({"is_return": 1, "items": order["items"]}),
    )?;

    let mut qty = json!({"items": [{"idx": 1, "item_code": "_I", "qty": 2.5, "conversion_factor": 12}]});
    set_qty_as_per_stock_uom(&mut ctx, "Sales Invoice", &mut qty)?;
    assert_eq!(qty["items"][0]["stock_qty"].as_f64(), Some(30.0));
    let mut missing = json!({"items": [{"idx": 3, "item_code": "_I", "qty": 1}]});
    assert_eq!(
        message(set_qty_as_per_stock_uom(&mut ctx, "Sales Invoice", &mut missing)),
        "Row 3: Conversion Factor is mandatory"
    );
    Ok(())
}

#[test]
fn duplicates_warehouses_customer_and_item_type() -> Result<()> {
    setup!(ctx);
    fixtures(&mut ctx)?;
    let line = |code: &str, warehouse: &str, order: &str| json!({"item_code": code, "description": "d", "warehouse": warehouse, "sales_order": order});
    let doc = |a: Value, b: Value| json!({"items": [a, b]});
    validate_for_duplicate_items(
        &mut ctx,
        "Sales Invoice",
        &doc(line("_I", "W1", "SO1"), line("_I", "W2", "SO1")),
    )?;
    // item non-stok: gudang tidak membedakan baris
    let same = doc(line("_S", "W1", "SO1"), line("_S", "W2", "SO1"));
    assert!(
        message(validate_for_duplicate_items(&mut ctx, "Sales Invoice", &same))
            .starts_with("Item <strong>_S</strong> entered multiple times.<br><br>Please enable ")
    );
    validate_for_duplicate_items(&mut ctx, "Purchase Invoice", &same)?;
    let debit = json!({"is_debit_note": 1, "items": same["items"]});
    validate_for_duplicate_items(&mut ctx, "Sales Invoice", &debit)?;
    single::set_value(
        &mut ctx,
        "Selling Settings",
        &[("allow_multiple_items", Value::from(1))],
    )?;
    validate_for_duplicate_items(&mut ctx, "Sales Invoice", &same)?;

    let target = json!({"items": [{"idx": 1, "warehouse": "W1", "target_warehouse": "W1"}]});
    assert_eq!(
        message(validate_target_warehouse("Delivery Note", &target)),
        "Row 1: Delivery Warehouse (<strong>W1</strong>) and Customer Warehouse (<strong>W1</strong>) can not \
         be same"
    );
    let moved = json!({"items": [{"idx": 1, "warehouse": "W1", "target_warehouse": "W2"}]});
    assert!(validate_target_warehouse("Delivery Note", &moved)?.is_some());
    let internal = json!({"is_internal_customer": 1, "items": moved["items"]});
    assert!(validate_target_warehouse("Delivery Note", &internal)?.is_none());

    for (customer, blocked) in [
        ("_Ok", false),
        ("_Hold", true),
        ("_Until", true),
        ("_Past", false),
    ] {
        let doc = json!({"customer": customer});
        let result = ensure_customer_is_not_blocked(&mut ctx, "Sales Invoice", &doc);
        assert_eq!(result.is_err(), blocked, "{customer}");
        ensure_customer_is_not_blocked(&mut ctx, "Quotation", &doc)?;
    }

    let mut not_for_sale = json!({"customer": "_Ok", "items": [{"item_code": "_N"}, {"item_code": "_I"}]});
    assert_eq!(
        message(validate_item_type(
            &mut ctx,
            &not_for_sale,
            "is_sales_item",
            "sales"
        )),
        "The item _N is not marked as sales item. You can enable it as sales item from its Item master."
    );
    assert!(validate(&mut ctx, "Sales Invoice", &mut not_for_sale).is_err());
    Ok(())
}
