//! Differential test `pricing_rule` terhadap fungsi Python asli (TRX-04-023), ditambah skenario untuk bagian yang
//! tidak dicakup golden: aturan kumulatif, `condition`, aturan Rate yang dicabut, dan saran bernilai uang.
//!
//! `golden/pricing_rule.json` dibuat oleh `tools/golden/pricing_rule.py`. DocType transaksi di sini DocType uji
//! kecil (DocType aslinya ada di crate modul).

use erp_transactions::pricing_rule::{Options, apply_pricing_rule, get_pricing_rule_for_item};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store};

const RULE_TABLES: [(&str, &str, &str); 3] = [
    ("Pricing Rule Item Code", "items", "item_code"),
    ("Pricing Rule Item Group", "item_groups", "item_group"),
    ("Pricing Rule Brand", "brands", "brand"),
];

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_party::register(&mut reg)?;
    for name in [
        "Sales Order",
        "Sales Invoice",
        "Purchase Order",
        "Purchase Invoice",
    ] {
        let parent = format!(
            r#"{{"name": "{name}", "module": "Test", "autoname": "Prompt", "is_submittable": 1, "fields": [
            {{"fieldname": "company", "fieldtype": "Data"}}, {{"fieldname": "customer", "fieldtype": "Data"}},
            {{"fieldname": "transaction_date", "fieldtype": "Date"}},
            {{"fieldname": "items", "fieldtype": "Table", "options": "{name} Item"}}]}}"#
        );
        let child = format!(
            r#"{{"name": "{name} Item", "module": "Test", "istable": 1, "fields": [
            {{"fieldname": "item_code", "fieldtype": "Data"}}, {{"fieldname": "warehouse", "fieldtype": "Data"}},
            {{"fieldname": "stock_qty", "fieldtype": "Float"}}, {{"fieldname": "amount", "fieldtype": "Currency"}}]}}"#
        );
        reg.load_json(&[&parent, &child])?;
    }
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

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[][..], Vec::as_slice)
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

fn masters(ctx: &mut Ctx<'_>, golden: &Value) -> Result<()> {
    for (doctype, nodes) in golden["trees"].as_object().into_iter().flatten() {
        let name_field = match doctype.as_str() {
            "Item Group" => "item_group_name",
            "Warehouse" => "warehouse_name",
            "Customer Group" => "customer_group_name",
            "Territory" => "territory_name",
            _ => "supplier_group_name",
        };
        let parent_field = format!("parent_{}", doctype.replace(' ', "_").to_lowercase());
        for (name, node) in nodes.as_object().into_iter().flatten() {
            let mut v = json!({"name": name, "lft": node[0], "rgt": node[1], "is_group": node[2]});
            v[name_field] = Value::from(name.as_str());
            v[parent_field.as_str()] = node[3].clone();
            insert(ctx, doctype, v)?;
        }
    }
    for (code, item) in golden["items"].as_object().into_iter().flatten() {
        insert(
            ctx,
            "Item",
            json!({"name": code, "item_code": code, "item_name": code, "description": format!("Item {code}"),
                "stock_uom": "Nos", "variant_of": item["variant_of"], "item_group": item["item_group"],
                "brand": item["brand"], "is_stock_item": 1, "has_variants": 0, "disabled": 0}),
        )?;
        for (i, (uom, factor)) in item["uoms"].as_object().into_iter().flatten().enumerate() {
            insert(
                ctx,
                "UOM Conversion Detail",
                json!({"name": format!("{code}-{uom}"), "parent": code, "parenttype": "Item", "parentfield": "uoms",
                    "idx": i + 1, "uom": uom, "conversion_factor": factor}),
            )?;
        }
    }
    for (name, v) in golden["customers"].as_object().into_iter().flatten() {
        let v = json!({"name": name, "customer_name": name, "customer_group": v[0], "territory": v[1], "disabled": 0});
        insert(ctx, "Customer", v)?;
    }
    for (name, group) in golden["suppliers"].as_object().into_iter().flatten() {
        let v = json!({"name": name, "supplier_name": name, "supplier_group": group, "disabled": 0});
        insert(ctx, "Supplier", v)?;
    }
    for parenttype in [
        "Sales Order",
        "Sales Invoice",
        "Purchase Order",
        "Purchase Invoice",
    ] {
        insert(ctx, &format!("{parenttype} Item"), json!({"name": "exists-row"}))?;
    }
    Ok(())
}

fn insert_rule(ctx: &mut Ctx<'_>, rule: &Value) -> Result<()> {
    let mut parent = rule.clone();
    let name = rule["name"].as_str().unwrap_or("").to_string();
    for (child, table, field) in RULE_TABLES {
        for (i, r) in list(&rule[table]).iter().enumerate() {
            let mut v = json!({"name": format!("{name}-{table}-{i}"), "parent": name, "parenttype": "Pricing Rule",
                "parentfield": table, "idx": i + 1, "uom": r["uom"]});
            v[field] = r[field].clone();
            insert(ctx, child, v)?;
        }
        if let Some(map) = parent.as_object_mut() {
            map.remove(table);
        }
    }
    insert(ctx, "Pricing Rule", parent)
}

fn clear_rules(ctx: &mut Ctx<'_>) -> Result<()> {
    for doctype in [
        "Pricing Rule",
        "Pricing Rule Item Code",
        "Pricing Rule Item Group",
        "Pricing Rule Brand",
        "Coupon Code",
    ] {
        ctx.store.delete(doctype, &[])?;
    }
    Ok(())
}

/// Nilai sama: `null` setara dengan tidak ada, angka dibandingkan sebagai `f64`, daftar nama item tanpa urutan.
fn same(expected: &Value, actual: &Value) -> bool {
    match (expected, actual) {
        (Value::Number(e), Value::Number(a)) => e.as_f64() == a.as_f64(),
        (Value::Array(e), Value::Array(a)) => e.len() == a.len() && e.iter().zip(a).all(|(e, a)| same(e, a)),
        (Value::Object(e), Value::Object(a)) => e.keys().chain(a.keys()).all(|k| {
            let (e, a) = (e.get(k).unwrap_or(&Value::Null), a.get(k).unwrap_or(&Value::Null));
            match k.as_str() {
                "apply_rule_on_other_items" => names(e, true) == names(a, true),
                "applied_on_items" => names(e, false) == names(a, false),
                _ => same(e, a),
            }
        }),
        _ => expected == actual,
    }
}

fn names(v: &Value, is_json: bool) -> Vec<String> {
    let text = v.as_str().unwrap_or("");
    let mut out: Vec<String> = if is_json {
        serde_json::from_str(text).unwrap_or_default()
    } else {
        text.split(',').map(str::to_string).collect()
    };
    out.sort();
    out
}

#[test]
fn pricing_rules_match_python() -> Result<()> {
    let golden: Value = serde_json::from_str(include_str!("golden/pricing_rule.json"))?;
    setup!(ctx);
    masters(&mut ctx, &golden)?;
    let worlds = list(&golden["worlds"]);
    assert!(worlds.len() >= 150);
    let mut failures = Vec::new();
    for (w, world) in worlds.iter().enumerate() {
        clear_rules(&mut ctx)?;
        for rule in list(&world["rules"]) {
            insert_rule(&mut ctx, rule)?;
        }
        for (code, rule) in world["coupons"].as_object().into_iter().flatten() {
            insert(
                &mut ctx,
                "Coupon Code",
                json!({"name": code, "coupon_name": code, "coupon_code": code, "pricing_rule": rule, "used": 0}),
            )?;
        }
        for (q, query) in list(&world["queries"]).iter().enumerate() {
            let doc = Some(&query["doc"]).filter(|d| !d.is_null());
            let result = get_pricing_rule_for_item(&mut ctx, &query["args"], doc, Options::default());
            let expected = &query["result"];
            let ok = match (&result, expected["error"].as_str()) {
                (Ok((details, messages)), None) => {
                    same(&expected["details"], details)
                        && same(&expected["messages"], &Value::from(messages.clone()))
                }
                (Err(e), Some(error)) => e.to_string() == error,
                _ => false,
            };
            if !ok {
                let got = result.map_or_else(|e| e.to_string(), |(d, m)| format!("{d} {m:?}"));
                failures.push(format!(
                    "dunia {w} kueri {q}\n  aturan: {}\n  args: {}\n  harap: {expected}\n  dapat: {got}",
                    world["rules"], query["args"]
                ));
            }
            if failures.len() >= 5 {
                break;
            }
        }
        if failures.len() >= 5 {
            break;
        }
    }
    assert!(failures.is_empty(), "gagal:\n{}", failures.join("\n"));
    Ok(())
}

/// Pricing Rule uji dengan semua kolom angka terisi.
fn rule(name: &str, extra: Value) -> Value {
    let mut v = json!({"name": name, "title": name, "apply_on": "Item Code", "selling": 1, "buying": 0, "disable": 0,
        "price_or_product_discount": "Price", "rate_or_discount": "Discount Percentage", "currency": "IDR",
        "discount_percentage": 10, "discount_amount": 0, "rate": 0, "min_qty": 0, "max_qty": 0, "min_amt": 0,
        "max_amt": 0, "threshold_percentage": 0, "is_cumulative": 0, "mixed_conditions": 0, "coupon_code_based": 0,
        "apply_multiple_pricing_rules": 0, "items": [{"item_code": "I1", "uom": null}]});
    if let (Some(v), Some(extra)) = (v.as_object_mut(), extra.as_object()) {
        v.extend(extra.clone());
    }
    v
}

fn line(extra: Value) -> Value {
    let mut v = json!({"doctype": "Sales Order Item", "parenttype": "Sales Order", "name": "row-1",
        "child_docname": "row-1", "idx": 1, "transaction_type": "selling", "item_code": "I1", "qty": 1,
        "stock_qty": 1, "conversion_factor": 1, "uom": "Nos", "price_list_rate": 100, "company": "_C",
        "customer": "C1", "currency": "IDR", "transaction_date": "2026-12-23"});
    if let (Some(v), Some(extra)) = (v.as_object_mut(), extra.as_object()) {
        v.extend(extra.clone());
    }
    v
}

fn details(ctx: &mut Ctx<'_>, args: &Value, doc: Option<&Value>) -> Result<(Value, Vec<String>)> {
    get_pricing_rule_for_item(ctx, args, doc, Options::default())
}

#[test]
fn cumulative_condition_removed_rate_and_amount_suggestion() -> Result<()> {
    let golden: Value = serde_json::from_str(include_str!("golden/pricing_rule.json"))?;
    setup!(ctx);
    masters(&mut ctx, &golden)?;

    // kumulatif: qty transaksi tersubmit dalam masa berlaku ikut dihitung
    let cumulative = rule(
        "PR-CUM",
        json!({"is_cumulative": 1, "min_qty": 10, "valid_from": "2026-01-01", "valid_upto": "2026-12-31"}),
    );
    insert_rule(&mut ctx, &cumulative)?;
    assert!(
        details(&mut ctx, &line(json!({})), None)?
            .0
            .get("has_pricing_rule")
            .is_none()
    );
    for (name, docstatus, date, qty) in [
        ("SO-1", 1, "2026-05-01", 9.0),
        ("SO-2", 0, "2026-05-01", 50.0),
        ("SO-3", 1, "2025-05-01", 50.0),
    ] {
        insert(
            &mut ctx,
            "Sales Order",
            json!({"name": name, "docstatus": docstatus, "company": "_C", "customer": "C1",
                "transaction_date": date}),
        )?;
        insert(
            &mut ctx,
            "Sales Order Item",
            json!({"name": format!("{name}-1"), "parent": name, "parenttype": "Sales Order", "parentfield": "items",
                "idx": 1, "docstatus": docstatus, "item_code": "I1", "stock_qty": qty, "amount": qty * 100.0}),
        )?;
    }
    let (out, _) = details(&mut ctx, &line(json!({})), None)?;
    assert_eq!(out["discount_amount"].as_f64(), Some(10.0));

    // condition: tanpa dokumen diterapkan; dengan dokumen hanya bila syaratnya benar
    clear_rules(&mut ctx)?;
    insert_rule(
        &mut ctx,
        &rule("PR-COND", json!({"condition": "grand_total > 50"})),
    )?;
    let (out, _) = details(&mut ctx, &line(json!({})), None)?;
    assert_eq!(out["discount_percentage"].as_f64(), Some(10.0));
    for (doc, applied) in [
        (
            json!({"doctype": "Sales Order", "grand_total": 100, "items": []}),
            true,
        ),
        (
            json!({"doctype": "Sales Order", "grand_total": 10, "items": []}),
            false,
        ),
        // Syarat yang gagal dievaluasi dilewati.
        (json!({"doctype": "Sales Order", "items": []}), false),
    ] {
        let (out, _) = details(&mut ctx, &line(json!({})), Some(&doc))?;
        assert_eq!(
            out["discount_percentage"].as_f64() == Some(10.0),
            applied,
            "{doc} {out}"
        );
    }

    // aturan Rate yang tidak lagi berlaku: harga Price List diambil lagi
    clear_rules(&mut ctx)?;
    insert_rule(
        &mut ctx,
        &rule(
            "PR-RATE",
            json!({"rate_or_discount": "Rate", "rate": 80, "min_qty": 5}),
        ),
    )?;
    let applied = line(json!({"qty": 1, "price_list_rate": 80, "pricing_rules": "[\n \"PR-RATE\"\n]"}));
    let (out, messages) = get_pricing_rule_for_item(
        &mut ctx,
        &applied,
        None,
        Options {
            for_validate: true,
            previous: None,
        },
    )?;
    assert_eq!(out["pricing_rule_removed"], Value::from(true));
    assert_eq!(out["pricing_rules"], Value::from(""));
    assert_eq!(out["price_list_rate"].as_f64(), Some(80.0));
    assert_eq!(
        messages,
        ["Row 1: Pricing Rule PR-RATE no longer applies to item <strong>I1</strong> and has been removed"]
    );

    // saran bernilai uang
    clear_rules(&mut ctx)?;
    insert_rule(
        &mut ctx,
        &rule("PR-AMT", json!({"min_amt": 1000, "threshold_percentage": 20})),
    )?;
    let (out, messages) = details(&mut ctx, &line(json!({"qty": 9, "stock_qty": 9})), None)?;
    assert_eq!(out["pricing_rules"], Value::from("[]"));
    assert_eq!(messages.len(), 1);
    assert!(
        messages[0].starts_with("If you sale ") && messages[0].contains("1,000"),
        "{messages:?}"
    );

    // apply_pricing_rule: satu hasil per baris; Material Request tanpa hasil
    let args = json!({"doctype": "Sales Order", "transaction_date": "2026-12-23", "company": "_C",
        "customer": "C1", "currency": "IDR",
        "items": [{"doctype": "Sales Order Item", "item_code": "I1", "qty": 20, "stock_qty": 20,
            "price_list_rate": 100}, {"doctype": "Sales Order Item", "item_code": "I2", "qty": 1,
            "price_list_rate": 100}]});
    let out = apply_pricing_rule(&mut ctx, &args, None)?;
    assert_eq!(out.len(), 2);
    assert_eq!(out[0]["discount_amount"].as_f64(), Some(10.0));
    assert!(out[1].get("has_pricing_rule").is_none());
    let request = json!({"doctype": "Material Request", "items": [{"item_code": "I1"}]});
    assert!(apply_pricing_rule(&mut ctx, &request, None)?.is_empty());
    Ok(())
}
