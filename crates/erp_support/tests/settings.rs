//! Settings tanpa logika: dapat disimpan dan dibaca kembali.

use erp_support::SupportSettings;
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, document, single, test_store};

#[test]
fn settings_save_and_load() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_support::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    let mut support_settings: SupportSettings = single::get_doc(&mut ctx)?;
    document::save(&mut ctx, &mut support_settings)?;
    single::get_doc::<SupportSettings>(&mut ctx)?;
    Ok(())
}
