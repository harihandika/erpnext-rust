//! Validasi POS Profile dan Pricing Rule saat simpan.

use erp_accounts_core::{PosProfile, PricingRule};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    Ok(reg)
}

fn message<T>(result: Result<T>) -> String {
    result.err().map(|e| e.to_string()).unwrap_or_default()
}

#[test]
fn pricing_rule_keeps_only_selected_fields() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    let rule = |extra: Value| -> Result<PricingRule> {
        let mut doc = json!({"title": "Diskon", "apply_on": "Item Group",
            "price_or_product_discount": "Price", "rate_or_discount": "Discount Percentage",
            "discount_percentage": 10, "rate": 5000, "selling": 1, "naming_series": "PRLE-.####", "currency": "IDR",
            "item_groups": [{"item_group": "Jasa"}]});
        for (key, value) in extra.as_object().into_iter().flatten() {
            doc[key] = value.clone();
        }
        Ok(serde_json::from_value(doc)?)
    };
    let mut saved = rule(json!({"customer": "Budi", "items": [{"item_code": "A"}], "priority": "2"}))?;
    document::insert(&mut ctx, &mut saved)?;
    let value = serde_json::to_value(&saved)?;
    assert!(value["customer"].is_null());
    assert!(saved.items.is_empty());
    assert!(saved.rate.is_zero());
    assert!(saved.has_priority);

    let mut selling = rule(json!({"selling": 0, "buying": 0}))?;
    assert!(message(document::insert(&mut ctx, &mut selling)).contains("Selling or Buying"));
    let mut range = rule(json!({"min_qty": 5, "max_qty": 2}))?;
    assert!(message(document::insert(&mut ctx, &mut range)).contains("Min Qty"));
    Ok(())
}

#[test]
fn pos_profile_needs_one_default_payment_with_account() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    ctx.flags.ignore_mandatory = true;
    let profile = |payments: Value| -> Result<PosProfile> {
        let mut doc: PosProfile = serde_json::from_value(json!({"company": "_C", "payments": payments}))?;
        doc.base.name = "Kasir".into();
        Ok(doc)
    };
    let mut none = profile(json!([{"mode_of_payment": "Tunai", "default": 0}]))?;
    assert!(message(document::insert(&mut ctx, &mut none)).contains("default mode of payment"));
    let mut no_account = profile(json!([{"mode_of_payment": "Tunai", "default": 1}]))?;
    assert!(message(document::insert(&mut ctx, &mut no_account)).contains("Cash or Bank account"));
    let account: Row = serde_json::from_value(json!({"name": "M1", "parent": "Tunai",
        "parenttype": "Mode of Payment", "parentfield": "accounts", "idx": 1, "company": "_C",
        "default_account": "Kas - C", "docstatus": 0}))?;
    ctx.store.insert("Mode of Payment Account", account)?;
    let mut valid = profile(json!([{"mode_of_payment": "Tunai", "default": 1}]))?;
    document::insert(&mut ctx, &mut valid)?;
    Ok(())
}
