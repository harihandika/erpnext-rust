//! Downtime Entry: durasi dan tumpang tindih per workstation.

use erp_manufacturing::DowntimeEntry;
use frappe_core::meta::serde_json::{self, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, document, test_store};

#[test]
fn duration_and_overlap() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_manufacturing::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    let entry = |station: &str, from: &str, to: &str| -> Result<DowntimeEntry> {
        Ok(serde_json::from_value(
            json!({"workstation": station, "operator": "E1", "stop_reason": "Other",
            "naming_series": "DT-", "from_time": format!("2026-12-22T{from}"),
            "to_time": format!("2026-12-22T{to}")}),
        )?)
    };
    let mut first = entry("W1", "08:00:00", "09:30:00")?;
    document::insert(&mut ctx, &mut first)?;
    assert_eq!(first.downtime.to_string().parse::<f64>().ok(), Some(90.0));
    document::save(&mut ctx, &mut first)?;
    // bersambung dan workstation lain boleh
    document::insert(&mut ctx, &mut entry("W1", "09:30:00", "10:00:00")?)?;
    document::insert(&mut ctx, &mut entry("W2", "08:00:00", "09:00:00")?)?;
    for (from, to, expected) in [
        ("09:00:00", "09:15:00", "overlaps with"),
        ("11:00:00", "11:00:00", "must be after"),
    ] {
        let error = document::insert(&mut ctx, &mut entry("W1", from, to)?).expect_err(expected);
        assert!(error.to_string().contains(expected), "{error}");
    }
    Ok(())
}
