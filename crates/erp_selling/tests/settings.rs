//! Selling Settings dan Party Specific Item.

use erp_selling::{PartySpecificItem, SellingSettings};
use frappe_core::meta::serde_json::{self, json};
use frappe_core::{
    CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, defaults, document, single, test_store,
};

#[test]
fn settings_set_defaults_and_item_filter_is_unique() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_selling::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;

    let mut settings: SellingSettings = single::get_doc(&mut ctx)?;
    settings.cust_master_name = Some("Customer Name".into());
    settings.maintain_same_sales_rate = true;
    document::save(&mut ctx, &mut settings)?;
    for (key, value) in [
        ("cust_master_name", "Customer Name"),
        ("maintain_same_sales_rate", "1"),
    ] {
        assert_eq!(
            defaults::get_default(&mut ctx, key, "__default")?.as_deref(),
            Some(value)
        );
    }

    let filter =
        json!({"party_type": "Customer", "party": "A", "restrict_based_on": "Item", "based_on_value": "X"});
    let mut first: PartySpecificItem = serde_json::from_value(filter.clone())?;
    document::insert(&mut ctx, &mut first)?;
    document::save(&mut ctx, &mut first)?;
    let mut second: PartySpecificItem = serde_json::from_value(filter)?;
    let error = document::insert(&mut ctx, &mut second).expect_err("ganda");
    assert!(error.to_string().contains("already been applied"), "{error}");
    Ok(())
}
