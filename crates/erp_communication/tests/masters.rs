//! Communication Medium.

use erp_communication::*;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Controller, Ctx, Registry, Result, builtin, document, test_store};

fn insert<T: Controller>(ctx: &mut Ctx<'_>, v: Value) -> Result<T> {
    let mut d: T = serde_json::from_value(v)?;
    document::insert(ctx, &mut d)?;
    Ok(d)
}

fn error<T: Controller>(ctx: &mut Ctx<'_>, v: Value) -> String {
    match insert::<T>(ctx, v) {
        Err(e) => e.to_string(),
        Ok(_) => String::from("tidak ada galat"),
    }
}

#[test]
fn master_rules() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_communication::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    let medium = |name: &str, from: &str, to: &str| {
        json!({"name": name, "communication_medium_type": "Voice", "timeslots": [
            {"day_of_week": "Monday", "from_time": from, "to_time": to, "employee_group": "G"}]})
    };
    insert::<CommunicationMedium>(&mut ctx, medium("A", "9:00", "17:00:00"))?;
    assert!(
        error::<CommunicationMedium>(&mut ctx, medium("B", "22:00:00", "02:00:00"))
            .contains("To Time must be later")
    );
    Ok(())
}
