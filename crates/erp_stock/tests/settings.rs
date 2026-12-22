//! Stock Reposting Settings dan Item Variant Settings.

use erp_stock::{ItemVariantSettings, StockRepostingSettings};
use frappe_core::meta::serde_json::json;
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, document, single, test_store};

#[test]
fn reposting_window_and_variant_fields() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_stock::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;

    let mut settings: StockRepostingSettings = single::get_doc(&mut ctx)?;
    settings.limit_reposting_timeslot = true;
    settings.item_based_reposting = false;
    settings.enable_parallel_reposting = true;
    settings.start_time = "22:00:00".parse().ok();
    settings.end_time = "02:00:00".parse().ok();
    document::save(&mut ctx, &mut settings)?;
    assert_eq!(settings.end_time, "08:00:00".parse().ok());
    assert!(!settings.enable_parallel_reposting);

    let mut variant: ItemVariantSettings = single::get_doc(&mut ctx)?;
    variant.fields = vec![frappe_core::meta::serde_json::from_value(
        json!({"field_name": "barcodes"}),
    )?];
    let error = document::save(&mut ctx, &mut variant).expect_err("ditolak");
    assert!(error.to_string().contains("barcodes"), "{error}");
    Ok(())
}
