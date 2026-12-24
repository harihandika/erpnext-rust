//! Packing Slip: paket dari Delivery Note draf, `packed_qty`, nomor paket, dan berat.

use erp_stock::PackingSlip;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_stock::register(&mut reg)?;
    Ok(reg)
}

fn insert(ctx: &mut Ctx<'_>, doctype: &str, value: Value) -> Result<()> {
    let row: Row = serde_json::from_value(value)?;
    ctx.store.insert(doctype, row)
}

fn slip(from: i64, qty: i64) -> Result<PackingSlip> {
    Ok(serde_json::from_value(
        json!({"delivery_note": "DN-1", "naming_series": "MAT-PAC-.YYYY.-", "from_case_no": from,
        "items": [{"item_code": "A", "qty": qty, "dn_detail": "DN-1-1"}]}),
    )?)
}

#[test]
fn packing_slips_fill_delivery_note_rows() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    insert(
        &mut ctx,
        "Item",
        json!({"name": "A", "item_code": "A", "is_stock_item": 1, "stock_uom": "Nos",
            "weight_per_unit": 2, "weight_uom": "Kg", "docstatus": 0}),
    )?;
    insert(&mut ctx, "Delivery Note", json!({"name": "DN-1", "docstatus": 0}))?;
    insert(
        &mut ctx,
        "Delivery Note Item",
        json!({"name": "DN-1-1", "parent": "DN-1", "parenttype": "Delivery Note", "parentfield": "items",
            "item_code": "A", "qty": 10, "conversion_factor": 1, "packed_qty": 0, "docstatus": 0}),
    )?;
    let mut first = slip(1, 6)?;
    document::insert(&mut ctx, &mut first)?;
    assert_eq!(first.to_case_no, 1);
    assert_eq!(first.net_weight_pkg.normalize(), Decimal::from(12));
    assert_eq!(first.gross_weight_pkg.normalize(), Decimal::from(12));
    document::submit(&mut ctx, &mut first)?;

    let packed = |ctx: &mut Ctx<'_>| -> Result<Decimal> {
        let row = ctx
            .store
            .find("Delivery Note Item", &[("name", Value::from("DN-1-1"))])?;
        Ok(row[0]
            .get("packed_qty")
            .map_or(Decimal::ZERO, frappe_core::num::flt)
            .normalize())
    };
    assert_eq!(packed(&mut ctx)?, Decimal::from(6));

    // nomor paket 1 sudah dipakai, dan sisa hanya 4
    let mut overlap = slip(1, 4)?;
    overlap.to_case_no = 2; // tanpa to_case_no, Python tidak mengecek tumpang tindih
    let error = document::insert(&mut ctx, &mut overlap).expect_err("nomor paket");
    assert!(error.to_string().contains("Try from Package No 2"), "{error}");
    let mut too_many = slip(2, 5)?;
    let error = document::insert(&mut ctx, &mut too_many).expect_err("qty lebih");
    assert!(error.to_string().contains("cannot be greater than 4"), "{error}");

    document::cancel(&mut ctx, &mut first)?;
    assert_eq!(packed(&mut ctx)?, Decimal::ZERO);

    // mapper: semua qty belum dipak, mulai dari nomor paket 1
    let draft = erp_stock::mappers::make_packing_slip(&mut ctx, "DN-1")?;
    assert_eq!(draft["delivery_note"], Value::from("DN-1"));
    assert_eq!(draft["from_case_no"], Value::from(1));
    let row = &draft["items"][0];
    assert_eq!(row["dn_detail"], Value::from("DN-1-1"));
    assert_eq!(frappe_core::num::flt(&row["qty"]).normalize(), Decimal::from(10));
    Ok(())
}
