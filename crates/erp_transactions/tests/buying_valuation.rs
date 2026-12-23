//! Differential test `buying_controller::update_valuation_rate` terhadap method asli `BuyingController` ERPNext
//! (TRX-04-003).
//!
//! `golden/buying_valuation.json` dibuat oleh `tools/golden/buying_valuation.py`: dokumen Purchase Receipt/Invoice
//! acak (item stok, non-stok, aset; barang ditolak; pajak On Net Total, Actual, On Previous Row, On Item Quantity;
//! tambah/kurang; tiga metode pembulatan). Buying Settings dan baris item di sini DocType uji kecil (DocType
//! aslinya ada di `erp_buying`).

use erp_transactions::buying_controller::update_valuation_rate;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::num::Rounding;
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, single, test_store};

const ITEM_FIELDS: &str = r#"[
    {"fieldname": "item_code", "fieldtype": "Data"}, {"fieldname": "from_warehouse", "fieldtype": "Data"},
    {"fieldname": "qty", "fieldtype": "Float"}, {"fieldname": "rejected_qty", "fieldtype": "Float"},
    {"fieldname": "stock_qty", "fieldtype": "Float"}, {"fieldname": "conversion_factor", "fieldtype": "Float"},
    {"fieldname": "base_net_amount", "fieldtype": "Currency"}, {"fieldname": "base_net_rate", "fieldtype": "Currency"},
    {"fieldname": "landed_cost_voucher_amount", "fieldtype": "Currency"},
    {"fieldname": "item_tax_amount", "fieldtype": "Currency"},
    {"fieldname": "amount_difference_with_purchase_invoice", "fieldtype": "Currency"},
    {"fieldname": "valuation_rate", "fieldtype": "Currency"}]"#;

const SETTINGS: &str = r#"{"name": "Buying Settings", "module": "Test", "issingle": 1, "fields": [
    {"fieldname": "set_valuation_rate_for_rejected_materials", "fieldtype": "Check"},
    {"fieldname": "bill_for_rejected_quantity_in_purchase_invoice", "fieldtype": "Check"}]}"#;

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    let children = ["Purchase Receipt Item", "Purchase Invoice Item"].map(|name| {
        format!(r#"{{"name": "{name}", "module": "Test", "istable": 1, "fields": {ITEM_FIELDS}}}"#)
    });
    reg.load_json(&[SETTINGS, &children[0], &children[1]])?;
    Ok(reg)
}

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

/// Nilai sama bila keduanya kosong (`None`/tidak ada) atau angka yang sama persis.
fn same(expected: Option<&Value>, actual: Option<&Value>) -> bool {
    let number = |v: Option<&Value>| v.and_then(Value::as_f64);
    number(expected) == number(actual)
}

fn check(ctx: &mut Ctx<'_>, case: &Value) -> Result<Vec<String>> {
    ctx.numbers.currency_precision = case["precision"].as_u64().and_then(|p| u32::try_from(p).ok());
    ctx.numbers.rounding =
        Rounding::from_setting(case["rounding"].as_str().unwrap_or("")).unwrap_or_default();
    let settings = &case["settings"];
    single::set_value(
        ctx,
        "Buying Settings",
        &[
            (
                "set_valuation_rate_for_rejected_materials",
                settings["set_valuation_rate_for_rejected_materials"].clone(),
            ),
            (
                "bill_for_rejected_quantity_in_purchase_invoice",
                settings["bill_for_rejected_quantity_in_purchase_invoice"].clone(),
            ),
        ],
    )?;
    let mut doc = case["doc"].clone();
    update_valuation_rate(ctx, case["doctype"].as_str().unwrap_or(""), &mut doc)?;
    let expected = case["result"].as_array().map_or(&[][..], Vec::as_slice);
    let actual = doc["items"].as_array().map_or(&[][..], Vec::as_slice);
    if expected.len() != actual.len() {
        return Ok(vec![format!(
            "jumlah baris {} != {}",
            expected.len(),
            actual.len()
        )]);
    }
    let mut errors = Vec::new();
    for (i, (e, a)) in expected.iter().zip(actual).enumerate() {
        for key in [
            "item_tax_amount",
            "valuation_rate",
            "conversion_factor",
            "base_net_amount",
        ] {
            if !same(e.get(key), a.get(key)) {
                errors.push(format!("baris {i}: {key}: {:?} != {:?}", e.get(key), a.get(key)));
            }
        }
    }
    Ok(errors)
}

#[test]
fn update_valuation_rate_matches_python() -> Result<()> {
    let golden: Value = serde_json::from_str(include_str!("golden/buying_valuation.json"))?;
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    for (name, stock, asset) in [("S1", 1, 0), ("S2", 1, 0), ("N1", 0, 0), ("A1", 0, 1)] {
        ctx.store.insert(
            "Item",
            row(
                json!({"name": name, "item_code": name, "item_name": name, "stock_uom": "Nos",
                "is_stock_item": stock, "is_fixed_asset": asset, "disabled": 0, "docstatus": 0}),
            ),
        )?;
    }
    let cases = golden["cases"].as_array().map_or(&[][..], Vec::as_slice);
    assert!(cases.len() >= 500);
    let mut failures = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        let errors = check(&mut ctx, case)?;
        if !errors.is_empty() {
            failures.push(format!("kasus {i} ({}): {errors:?}", case["doctype"]));
        }
        if failures.len() >= 10 {
            break;
        }
    }
    assert!(failures.is_empty(), "gagal: {failures:#?}");
    Ok(())
}
