//! Job terjadwal Accounts.

use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_accounts::register(&mut reg)?;
    Ok(reg)
}

#[test]
fn next_fiscal_year_is_created_before_the_current_one_ends() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = || {
        NaiveDate::from_ymd_opt(2026, 12, 29)
            .and_then(|d| d.and_hms_opt(8, 0, 0))
            .unwrap_or_default()
    };
    ctx.flags.ignore_links = true;
    let year = json!({"name": "2026", "year": "2026", "year_start_date": "2026-01-01",
        "year_end_date": "2026-12-31", "disabled": 0, "is_short_year": 0, "docstatus": 0});
    ctx.store.insert("Fiscal Year", serde_json::from_value(year)?)?;

    erp_accounts::jobs::auto_create_fiscal_year(&mut ctx)?;
    erp_accounts::jobs::auto_create_fiscal_year(&mut ctx)?;
    let years = ctx.store.find("Fiscal Year", &[])?;
    let mut names: Vec<&str> = years
        .iter()
        .filter_map(|y| y.get("name").and_then(serde_json::Value::as_str))
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["2026", "2027"]);
    // tanpa Company berrevaluasi otomatis job tidak melakukan apa pun
    erp_accounts::jobs::revaluation_daily(&mut ctx)?;
    Ok(())
}
