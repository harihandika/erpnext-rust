//! Fungsi whitelist Maintenance terdaftar di `/api/method`.

use frappe_core::{CORE_DOCTYPE_JSON, Registry, Result, builtin};

#[test]
fn methods_are_whitelisted() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_support::register(&mut reg)?;
    erp_maintenance::register(&mut reg)?;
    let base = "erpnext.maintenance.doctype.maintenance_schedule.maintenance_schedule";
    for name in [
        "get_serial_nos_from_schedule",
        "get_serial_no_query",
        "make_maintenance_visit",
    ] {
        assert!(reg.method(&format!("{base}.{name}")).is_some(), "{name}");
    }
    let claim = "erpnext.support.doctype.warranty_claim.warranty_claim.make_maintenance_visit";
    assert!(reg.method(claim).is_some());
    Ok(())
}
