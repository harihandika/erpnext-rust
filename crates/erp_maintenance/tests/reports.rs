//! Laporan Maintenance Schedules (MNT-07-001). Berjalan di memori dan PostgreSQL.

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::report;
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store};

fn put(ctx: &mut Ctx<'_>, doctype: &str, name: &str, value: Value) -> Result<()> {
    let mut row = value.as_object().cloned().unwrap_or_default();
    row.insert("name".into(), name.into());
    for (key, default) in [
        ("creation", json!("2026-01-01 00:00:00")),
        ("modified", json!("2026-01-01 00:00:00")),
        ("docstatus", json!(0)),
        ("idx", json!(0)),
    ] {
        row.entry(key).or_insert(default);
    }
    ctx.store.insert(doctype, row)
}

#[test]
fn submitted_schedules_sorted_by_date() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_maintenance::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    for (name, docstatus) in [("MS-1", 1), ("MS-2", 0)] {
        put(
            &mut ctx,
            "Maintenance Schedule",
            name,
            json!({"docstatus": docstatus, "customer": "C1", "company": "PT"}),
        )?;
    }
    let child = |parent: &str, field: &str, mut value: Value| {
        value["parent"] = json!(parent);
        value["parenttype"] = json!("Maintenance Schedule");
        value["parentfield"] = json!(field);
        value
    };
    put(
        &mut ctx,
        "Maintenance Schedule Item",
        "MSI-1",
        child("MS-1", "items", json!({"item_code": "AC", "sales_order": "SO-1"})),
    )?;
    for (name, parent, date) in [
        ("D1", "MS-1", "2026-03-01"),
        ("D2", "MS-1", "2026-02-01"),
        ("D3", "MS-2", "2026-01-01"),
    ] {
        put(
            &mut ctx,
            "Maintenance Schedule Detail",
            name,
            child(
                parent,
                "schedules",
                json!({"item_code": "AC", "scheduled_date": date}),
            ),
        )?;
    }
    let out = report::run(&mut ctx, "Maintenance Schedules", &Row::new())?;
    let dates: Vec<&str> = out
        .result
        .iter()
        .filter_map(|r| r.get("schedule_date").and_then(Value::as_str))
        .collect();
    assert_eq!(dates, ["2026-02-01", "2026-03-01"]);
    assert_eq!(
        out.result.first().and_then(|r| r.get("sales_order")),
        Some(&json!("SO-1"))
    );
    Ok(())
}
