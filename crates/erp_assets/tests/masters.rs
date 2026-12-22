//! Asset Shift Factor.

use erp_assets::*;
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
    erp_assets::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    let shift = |name: &str, factor: f64, default: i32| json!({"shift_name": name, "shift_factor": factor, "default": default});
    assert!(error::<AssetShiftFactor>(&mut ctx, shift("Nol", 0.0, 0)).contains("greater than zero"));
    insert::<AssetShiftFactor>(&mut ctx, shift("Pagi", 1.0, 1))?;
    assert!(error::<AssetShiftFactor>(&mut ctx, shift("Malam", 1.5, 1)).contains("Pagi is set as default"));
    Ok(())
}
