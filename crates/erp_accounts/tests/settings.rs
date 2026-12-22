//! Settings tanpa logika: dapat disimpan dan dibaca kembali.

use erp_accounts::{LedgerHealthMonitor, PeggedCurrencies, SubscriptionSettings};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, document, single, test_store};

#[test]
fn settings_save_and_load() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_accounts::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    let mut ledger_health_monitor: LedgerHealthMonitor = single::get_doc(&mut ctx)?;
    document::save(&mut ctx, &mut ledger_health_monitor)?;
    single::get_doc::<LedgerHealthMonitor>(&mut ctx)?;
    let mut pegged_currencies: PeggedCurrencies = single::get_doc(&mut ctx)?;
    document::save(&mut ctx, &mut pegged_currencies)?;
    single::get_doc::<PeggedCurrencies>(&mut ctx)?;
    let mut subscription_settings: SubscriptionSettings = single::get_doc(&mut ctx)?;
    document::save(&mut ctx, &mut subscription_settings)?;
    single::get_doc::<SubscriptionSettings>(&mut ctx)?;
    Ok(())
}
