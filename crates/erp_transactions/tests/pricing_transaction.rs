//! Pricing Rule tingkat transaksi (TRX-04-023): differential test terhadap `apply_pricing_rule_on_transaction`
//! Python (`golden/pricing_transaction.json`, dibuat `tools/golden/pricing_transaction.py`), ditambah barang
//! gratis, `validate`, dan kupon. DocType transaksi di sini DocType uji kecil.

use erp_transactions::accounts_controller;
use erp_transactions::pricing_transaction::{
    apply_pricing_rule_on_transaction, update_coupon_code_count, validate_coupon_code,
};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_party::register(&mut reg)?;
    let parent = r#"{"name": "Sales Invoice", "module": "Test", "autoname": "Prompt", "is_submittable": 1,
        "fields": [
        {"fieldname": "company", "fieldtype": "Data"}, {"fieldname": "customer", "fieldtype": "Data"},
        {"fieldname": "transaction_date", "fieldtype": "Date"},
        {"fieldname": "pricing_rules", "fieldtype": "Data"},
        {"fieldname": "items", "fieldtype": "Table", "options": "Sales Invoice Item"}]}"#;
    let child = r#"{"name": "Sales Invoice Item", "module": "Test", "istable": 1, "fields": [
        {"fieldname": "item_code", "fieldtype": "Data"}, {"fieldname": "qty", "fieldtype": "Float"},
        {"fieldname": "rate", "fieldtype": "Currency"}]}"#;
    reg.load_json(&[parent, child])?;
    Ok(reg)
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

fn insert(ctx: &mut Ctx<'_>, doctype: &str, v: Value) -> Result<()> {
    let mut row: Row = v.as_object().cloned().unwrap_or_default();
    row.entry("docstatus").or_insert(Value::from(0));
    ctx.store.insert(doctype, row)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[][..], Vec::as_slice)
}

fn number(v: &Value) -> f64 {
    v.as_f64()
        .unwrap_or_else(|| v.as_str().and_then(|s| s.parse().ok()).unwrap_or_default())
}

fn word(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

#[test]
fn matches_python() -> Result<()> {
    let golden: Value = serde_json::from_str(include_str!("golden/pricing_transaction.json"))?;
    let mut failures = Vec::new();
    for (w, world) in list(&golden["worlds"]).iter().enumerate() {
        setup!(ctx);
        for rule in list(&world["rules"]) {
            insert(&mut ctx, "Pricing Rule", rule.clone())?;
        }
        for (code, rule) in world["coupons"].as_object().into_iter().flatten() {
            insert(
                &mut ctx,
                "Coupon Code",
                json!({"name": code, "coupon_code": code, "pricing_rule": rule}),
            )?;
        }
        for (c, case) in list(&world["cases"]).iter().enumerate() {
            let mut doc = case["doc"].clone();
            let previous = (!case["previous"].is_null()).then(|| case["previous"].clone());
            let messages = apply_pricing_rule_on_transaction(
                &mut ctx,
                "Sales Invoice",
                "IDR",
                &mut doc,
                previous.as_ref(),
            )?;
            let expected = &case["expected"];
            let mut wrong = Vec::new();
            for field in ["additional_discount_percentage", "discount_amount", "grand_total"] {
                if (number(&doc[field]) - number(&expected[field])).abs() > 1e-9 {
                    wrong.push(format!("{field}: {} != {}", doc[field], expected[field]));
                }
            }
            if doc["apply_discount_on"] != expected["apply_discount_on"] {
                wrong.push(format!("apply_discount_on: {}", doc["apply_discount_on"]));
            }
            let rows: Vec<Value> = list(&doc["pricing_rules"])
                .iter()
                .map(|r| json!([word(&r["pricing_rule"]), word(&r["item_code"])]))
                .collect();
            if rows != list(&expected["pricing_rules"]) {
                wrong.push(format!(
                    "pricing_rules: {rows:?} != {}",
                    expected["pricing_rules"]
                ));
            }
            if json!(messages) != expected["messages"] {
                wrong.push(format!("messages: {messages:?} != {}", expected["messages"]));
            }
            if !wrong.is_empty() {
                failures.push(format!("dunia {w} kasus {c}: {}", wrong.join("; ")));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} kasus beda:\n{}",
        failures.len(),
        failures.iter().take(10).cloned().collect::<Vec<_>>().join("\n")
    );
    Ok(())
}

fn invoice(qty: f64) -> Value {
    json!({"company": "_C", "transaction_date": "2026-12-23", "currency": "IDR", "conversion_rate": 1.0,
        "apply_discount_on": "Grand Total", "items": [{"item_code": "I1", "qty": qty, "rate": 100.0}],
        "total_qty": qty, "total": qty * 100.0, "grand_total": qty * 100.0})
}

#[test]
fn free_item_and_validate() -> Result<()> {
    setup!(ctx);
    insert(
        &mut ctx,
        "Company",
        json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR"}),
    )?;
    insert(
        &mut ctx,
        "UOM",
        json!({"name": "Nos", "uom_name": "Nos", "enabled": 1}),
    )?;
    insert(
        &mut ctx,
        "Fiscal Year",
        json!({"name": "2026", "year": "2026", "disabled": 0, "year_start_date": "2026-01-01",
            "year_end_date": "2026-12-31"}),
    )?;
    insert(
        &mut ctx,
        "Item Group",
        json!({"name": "G", "item_group_name": "G", "is_group": 0, "lft": 1, "rgt": 2}),
    )?;
    for name in ["I1", "F1"] {
        insert(
            &mut ctx,
            "Item",
            json!({"name": name, "item_code": name, "item_name": name, "item_group": "G",
                "stock_uom": "Nos", "disabled": 0}),
        )?;
    }
    insert(
        &mut ctx,
        "Pricing Rule",
        json!({"name": "GRATIS", "apply_on": "Transaction", "price_or_product_discount": "Product",
            "disable": 0, "selling": 1, "free_item": "F1", "free_qty": 2.0, "min_qty": 3.0}),
    )?;

    let mut doc = invoice(4.0);
    apply_pricing_rule_on_transaction(&mut ctx, "Sales Invoice", "IDR", &mut doc, None)?;
    let items = list(&doc["items"]);
    assert_eq!(items.len(), 2, "{doc}");
    assert_eq!(word(&items[1]["item_code"]), "F1");
    assert_eq!(word(&items[1]["pricing_rules"]), "GRATIS");
    assert!((number(&items[1]["qty"]) - 2.0).abs() < 1e-9);
    // diterapkan lagi: baris gratis diperbarui, tidak bertambah
    apply_pricing_rule_on_transaction(&mut ctx, "Sales Invoice", "IDR", &mut doc, None)?;
    assert_eq!(list(&doc["items"]).len(), 2);
    // syarat qty tidak lagi terpenuhi: barang gratis dibuang
    doc["total_qty"] = json!(1.0);
    apply_pricing_rule_on_transaction(&mut ctx, "Sales Invoice", "IDR", &mut doc, None)?;
    assert_eq!(list(&doc["items"]).len(), 1, "{doc}");

    // `validate` menerapkan aturan, kecuali `ignore_pricing_rule`
    let mut doc = invoice(4.0);
    // `validate_party_accounts`: akun pendapatan tidak boleh sama dengan akun pihak
    doc["debit_to"] = json!("Piutang");
    doc["items"][0]["income_account"] = json!("Pendapatan");
    doc["ignore_pricing_rule"] = json!(1);
    accounts_controller::validate(&mut ctx, "Sales Invoice", &mut doc, "IDR")?;
    assert_eq!(list(&doc["items"]).len(), 1);
    doc["ignore_pricing_rule"] = json!(0);
    accounts_controller::validate(&mut ctx, "Sales Invoice", &mut doc, "IDR")?;
    assert_eq!(list(&doc["items"]).len(), 2);
    Ok(())
}

#[test]
fn coupons() -> Result<()> {
    setup!(ctx);
    for (name, extra) in [
        ("BARU", json!({"maximum_use": 1})),
        ("NANTI", json!({"valid_from": "2027-01-01"})),
        ("LEWAT", json!({"valid_upto": "2026-01-01"})),
        ("HADIAH", json!({"coupon_type": "Gift Card", "customer": "C1"})),
    ] {
        let mut row = json!({"name": name, "coupon_name": name, "coupon_code": name, "used": 0,
            "coupon_type": "Promotional"});
        if let (Some(row), Some(extra)) = (row.as_object_mut(), extra.as_object()) {
            row.extend(extra.clone());
        }
        insert(&mut ctx, "Coupon Code", row)?;
    }
    validate_coupon_code(&mut ctx, "BARU", None)?;
    validate_coupon_code(&mut ctx, "HADIAH", Some("C1"))?;
    for name in ["NANTI", "LEWAT", "HADIAH", "TIDAK ADA"] {
        assert!(
            validate_coupon_code(&mut ctx, name, Some("C2")).is_err(),
            "{name}"
        );
    }

    update_coupon_code_count(&mut ctx, "BARU", "used")?;
    assert!(validate_coupon_code(&mut ctx, "BARU", None).is_err());
    assert!(update_coupon_code_count(&mut ctx, "BARU", "used").is_err());
    update_coupon_code_count(&mut ctx, "BARU", "cancelled")?;
    validate_coupon_code(&mut ctx, "BARU", None)?;
    // tidak pernah negatif
    update_coupon_code_count(&mut ctx, "BARU", "cancelled")?;
    update_coupon_code_count(&mut ctx, "BARU", "used")?;
    assert!(update_coupon_code_count(&mut ctx, "BARU", "used").is_err());
    Ok(())
}
