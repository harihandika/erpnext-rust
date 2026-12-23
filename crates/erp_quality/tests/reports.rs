//! Laporan Review (QMS-07-001). Berjalan di memori dan PostgreSQL.

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::report;
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, test_store};

#[test]
fn review_lists_actions_from_reviews() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_quality::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    for (name, review) in [("QA-1", "REV-1"), ("QA-2", "")] {
        let row = json!({"name": name, "review": review, "status": "Open", "date": "2026-01-05",
            "corrective_preventive": "Corrective", "docstatus": 0, "idx": 0,
            "creation": "2026-01-01 00:00:00", "modified": "2026-01-01 00:00:00"});
        ctx.store
            .insert("Quality Action", row.as_object().cloned().unwrap_or_default())?;
    }
    let out = report::run(&mut ctx, "Review", &Row::new())?;
    assert_eq!(out.result.len(), 1);
    assert_eq!(
        out.result
            .first()
            .and_then(|r| r.get("name"))
            .and_then(Value::as_str),
        Some("QA-1")
    );
    Ok(())
}
