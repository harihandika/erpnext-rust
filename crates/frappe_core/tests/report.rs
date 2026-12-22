//! Kerangka Script Report (FRM-08-001).

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::report::{self, Column, Report, ReportResult};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Error, Registry, Result, Row, test_store, users};

const SALE: &str = r#"{"name": "Sale", "module": "Test", "fields": [{"fieldname": "region", "fieldtype": "Data"}],
  "permissions": [{"role": "Seller", "read": 1, "report": 1, "export": 1}, {"role": "Reader", "read": 1}]}"#;
const REGION: &str = r#"{"name": "Region", "module": "Test", "autoname": "Prompt", "fields": []}"#;

fn sales(_: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let min = filters.get("min").and_then(Value::as_i64).unwrap_or(0);
    let rows = [("Barat", 10, 40), ("Timur", 30, 60), ("=HYPERLINK()", 1, 10)];
    Ok(ReportResult {
        columns: vec![
            Column::new("region", "Region", "Link").options("Region"),
            Column::new("qty", "Qty, pcs", "Int"),
            Column::new("share", "Share", "Percent"),
        ],
        result: rows
            .iter()
            .filter(|r| r.1 >= min)
            .filter_map(|(region, qty, share)| {
                json!({"region": region, "qty": qty, "share": share})
                    .as_object()
                    .cloned()
            })
            .collect(),
        ..ReportResult::default()
    })
}

#[test]
fn run_permissions_totals_and_csv() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?.load_json(&[SALE, REGION])?;
    reg.report(Report {
        name: "Sales",
        ref_doctype: "Sale",
        roles: &["Seller", "Reader"],
        add_total_row: true,
        execute: sales,
    });
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    for (user, role) in [("s@x.com", "Seller"), ("r@x.com", "Reader"), ("n@x.com", "Other")] {
        users::add_role(&mut ctx, role, true)?;
        users::add_user(&mut ctx, user, "U", &[role])?;
    }

    let filters = Row::new();
    let out = report::run(&mut ctx, "Sales", &filters)?;
    assert!(out.add_total_row);
    assert_eq!(out.result.len(), 4);
    let total = &out.result[3];
    assert_eq!(total["region"], "Total");
    assert_eq!(total["qty"], json!(41));
    assert_eq!(total["share"].to_string().get(..5), Some("36.66"));

    ctx.user = "s@x.com".into();
    let csv = report::export_csv(&mut ctx, "Sales", &filters)?;
    assert!(
        csv.starts_with("Region,\"Qty, pcs\",Share\r\nBarat,10,40\r\n"),
        "{csv}"
    );
    assert!(csv.contains("'=HYPERLINK(),1,10"));

    // User Permission pada kolom Link menyaring baris.
    ctx.user = "Administrator".into();
    let region = json!({"name": "Timur", "docstatus": 0, "idx": 0});
    ctx.store
        .insert("Region", region.as_object().cloned().unwrap_or_default())?;
    users::add_user_permission(&mut ctx, "Region", "Timur", "s@x.com", None, false)?;
    ctx.user = "s@x.com".into();
    let out = report::run(&mut ctx, "Sales", &filters)?;
    assert_eq!(out.result.len(), 2);
    assert_eq!(out.result[0]["region"], "Timur");

    ctx.user = "r@x.com".into();
    assert!(
        matches!(report::run(&mut ctx, "Sales", &filters), Err(Error::PermissionDenied(m))
        if m == "You don't have permission to get a report on: Sale")
    );
    ctx.user = "n@x.com".into();
    assert!(
        matches!(report::run(&mut ctx, "Sales", &filters), Err(Error::PermissionDenied(m))
        if m == "You don't have access to Report: Sales")
    );
    assert!(report::run(&mut ctx, "Tidak Ada", &filters).is_err());
    Ok(())
}
