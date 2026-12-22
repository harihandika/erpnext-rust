//! `status_map` terhadap Python asli, serta `update_qty` ujung ke ujung pada DocType uji (TRX-04-010).

use erp_transactions::status_updater::{UpdateRule, check_overflow, get_status, update_qty};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, store, test_store};

#[test]
fn status_map_matches_python() {
    let cases: Vec<(String, Row, Vec<String>, String)> =
        serde_json::from_str(include_str!("golden/status_map.json")).unwrap_or_default();
    assert!(cases.len() > 1000);
    let today = NaiveDate::from_ymd_opt(2026, 12, 22).unwrap_or_default();
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|(doctype, doc, methods, expected)| {
            let got = get_status(doctype, doc, today, &|m| methods.iter().any(|x| x == m));
            (got != *expected).then(|| format!("{doctype} {doc:?} {methods:?}: {got} != {expected}"))
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{}: {:?}",
        failures.len(),
        &failures[..failures.len().min(5)]
    );
}

const DOCTYPES: &[&str] = &[
    r#"{"name": "Sales Order", "module": "Test", "autoname": "Prompt", "is_submittable": 1, "fields": [
        {"fieldname": "status", "fieldtype": "Data"}, {"fieldname": "per_delivered", "fieldtype": "Percent"},
        {"fieldname": "per_billed", "fieldtype": "Percent"},
        {"fieldname": "delivery_status", "fieldtype": "Data"}]}"#,
    r#"{"name": "Sales Order Item", "module": "Test", "istable": 1, "fields": [
        {"fieldname": "qty", "fieldtype": "Float"}, {"fieldname": "delivered_qty", "fieldtype": "Float"},
        {"fieldname": "closed", "fieldtype": "Check"}]}"#,
    r#"{"name": "Delivery Note Item", "module": "Test", "istable": 1, "fields": [
        {"fieldname": "qty", "fieldtype": "Float"}, {"fieldname": "so_detail", "fieldtype": "Data"},
        {"fieldname": "against_sales_order", "fieldtype": "Data"}]}"#,
];

const RULE: UpdateRule<'static> = UpdateRule {
    source_dt: "Delivery Note Item",
    join_field: "so_detail",
    source_field: "qty",
    target_dt: "Sales Order Item",
    target_field: "delivered_qty",
    target_parent_dt: "Sales Order",
    target_parent_field: "per_delivered",
    target_ref_field: "qty",
    percent_join_field: "against_sales_order",
    second_source: None,
    status_field: Some(("delivery_status", "Delivered")),
    include: None,
};

fn row(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn order(ctx: &mut Ctx<'_>) -> Result<(String, String, String)> {
    let so = store::get(ctx.store, "Sales Order", "SO-1")?.unwrap_or_default();
    let text = |k: &str| {
        so.get(k)
            .map_or_else(String::new, |v| v.to_string().replace('"', ""))
    };
    Ok((text("per_delivered"), text("delivery_status"), text("status")))
}

#[test]
fn delivery_updates_order_progress_and_status() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?.load_json(DOCTYPES)?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.store.insert(
        "Sales Order",
        row(
            json!({"name": "SO-1", "docstatus": 1, "idx": 0, "status": "To Deliver and Bill",
            "per_delivered": 0, "per_billed": 0}),
        ),
    )?;
    for (name, qty) in [("a", 10), ("b", 30)] {
        ctx.store.insert(
            "Sales Order Item",
            row(
                json!({"name": name, "parent": "SO-1", "parenttype": "Sales Order", "parentfield": "items",
                "idx": 1, "docstatus": 1, "qty": qty, "delivered_qty": 0}),
            ),
        )?;
    }
    let deliver = |ctx: &mut Ctx<'_>, note: &str, detail: &str, qty: i64| -> Result<Vec<Row>> {
        let item = row(
            json!({"name": format!("{note}-{detail}"), "parent": note, "idx": 1, "docstatus": 1,
            "parenttype": "Delivery Note", "parentfield": "items", "qty": qty, "so_detail": detail,
            "against_sales_order": "SO-1"}),
        );
        ctx.store.insert("Delivery Note Item", item.clone())?;
        update_qty(ctx, note, true, std::slice::from_ref(&item), &[RULE], &|_| false)?;
        Ok(vec![item])
    };

    let first = deliver(&mut ctx, "DN-1", "a", 10)?;
    assert_eq!(
        order(&mut ctx)?,
        (
            "25".into(),
            "Partly Delivered".into(),
            "To Deliver and Bill".into()
        )
    );
    deliver(&mut ctx, "DN-2", "b", 30)?;
    assert_eq!(
        order(&mut ctx)?,
        ("100".into(), "Fully Delivered".into(), "To Bill".into())
    );
    // Cancel DN-1: barisnya tidak dihitung lagi.
    update_qty(&mut ctx, "DN-1", false, &first, &[RULE], &|_| false)?;
    assert_eq!(
        order(&mut ctx)?,
        (
            "75".into(),
            "Partly Delivered".into(),
            "To Deliver and Bill".into()
        )
    );
    // Baris yang ditutup keluar dari pembagi.
    store::set_value(ctx.store, "Sales Order Item", "a", &[("closed", json!(1))])?;
    update_qty(&mut ctx, "DN-1", false, &first, &[RULE], &|_| false)?;
    assert_eq!(order(&mut ctx)?.0, "100");

    assert!(check_overflow(105.0, 100.0, 5.0, "Qty", "X").is_ok());
    assert!(check_overflow(106.0, 100.0, 5.0, "Qty", "X").is_err());
    assert!(check_overflow(6.0, 0.0, 0.0, "Qty", "X").is_ok());
    Ok(())
}
