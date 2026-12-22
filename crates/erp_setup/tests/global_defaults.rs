//! Global Defaults: default global dan mata uang diaktifkan.

use erp_setup::GlobalDefaults;
use frappe_core::meta::serde_json::{self, json};
use frappe_core::resource::{create_doc, read_doc};
use frappe_core::{
    CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, defaults, document, single, test_store,
};

#[test]
fn defaults_and_currency_enabled() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    create_doc(
        &mut ctx,
        "Currency",
        serde_json::from_value(json!({"currency_name": "IDR", "enabled": 0}))?,
    )?;

    let mut settings: GlobalDefaults = single::get_doc(&mut ctx)?;
    settings.default_currency = Some("IDR".into());
    settings.default_company = Some("_C".into());
    document::save(&mut ctx, &mut settings)?;
    for (key, value) in [("currency", "IDR"), ("company", "_C")] {
        assert_eq!(
            defaults::get_default(&mut ctx, key, "__default")?.as_deref(),
            Some(value)
        );
    }
    let currency = read_doc(&mut ctx, "Currency", "IDR")?;
    assert_eq!(currency.get("enabled").and_then(|v| v.as_i64()), Some(1));
    Ok(())
}
