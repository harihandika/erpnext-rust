//! Buying Settings.

use erp_buying::BuyingSettings;
use frappe_core::{
    CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, defaults, document, single, test_store,
};

#[test]
fn settings_set_defaults_and_clear_dependent_flags() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_buying::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;

    let mut settings: BuyingSettings = single::get_doc(&mut ctx)?;
    settings.supp_master_name = Some("Supplier Name".into());
    settings.maintain_same_rate = true;
    settings.set_landed_cost_based_on_purchase_invoice_rate = true;
    settings.bill_for_rejected_quantity_in_purchase_invoice = false;
    settings.set_valuation_rate_for_rejected_materials = true;
    document::save(&mut ctx, &mut settings)?;

    let saved: BuyingSettings = single::get_doc(&mut ctx)?;
    assert!(!saved.set_landed_cost_based_on_purchase_invoice_rate);
    assert!(!saved.set_valuation_rate_for_rejected_materials);
    assert_eq!(
        defaults::get_default(&mut ctx, "supp_master_name", "__default")?.as_deref(),
        Some("Supplier Name")
    );
    Ok(())
}
