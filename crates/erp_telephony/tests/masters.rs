//! Incoming Call Settings.

use erp_telephony::*;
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
    erp_telephony::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    let settings = |name: &str, rows: &[(&str, &str)]| {
        json!({"name": name, "call_handling_schedule": rows.iter()
            .map(|(from, to)| json!({"day_of_week": "Monday", "from_time": from, "to_time": to, "agent_group": "G"}))
            .collect::<Vec<_>>()})
    };
    insert::<IncomingCallSettings>(&mut ctx, settings("A", &[("13:00", "17:00"), ("09:00", "13:00")]))?;
    assert!(
        error::<IncomingCallSettings>(&mut ctx, settings("B", &[("22:00", "02:00")]))
            .contains("ahead of From")
    );
    assert!(
        error::<IncomingCallSettings>(&mut ctx, settings("C", &[("09:00", "14:00"), ("13:00", "17:00")]))
            .contains("overlapping time slots for Monday")
    );
    Ok(())
}
