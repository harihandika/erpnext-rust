//! Manufacturing Settings.

use erp_manufacturing::ManufacturingSettings;
use frappe_core::meta::serde_json::{self, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, document, single, test_store};

#[test]
fn cannot_disable_operations_while_boms_use_them() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_manufacturing::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;

    let mut settings: ManufacturingSettings = single::get_doc(&mut ctx)?;
    settings.enable_operations_and_job_cards = true;
    settings.capacity_planning_for_days = 0;
    settings.backflush_raw_materials_based_on = Some("Material Transferred for Manufacture".into());
    settings.validate_components_quantities_per_bom = true;
    document::save(&mut ctx, &mut settings)?;
    assert_eq!(settings.capacity_planning_for_days, 30);
    assert!(!settings.validate_components_quantities_per_bom);

    ctx.store.insert(
        "BOM",
        serde_json::from_value(json!({"name": "B1", "with_operations": 1, "docstatus": 0}))?,
    )?;
    settings.enable_operations_and_job_cards = false;
    let error = document::save(&mut ctx, &mut settings).expect_err("ada BOM");
    assert!(error.to_string().contains("BOMs with operations"), "{error}");
    Ok(())
}
