//! Shipment, Delivery Trip, reorder otomatis, dan Company Restriction. Satu tes agar hanya satu skema besar yang
//! dibuat di PostgreSQL.

use erp_stock::{DeliveryTrip, MaterialRequest, Shipment};
use frappe_core::meta::chrono::{NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{
    CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, single, store, test_store,
};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_party::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_stock::register(&mut reg)?;
    Ok(reg)
}

fn clock() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 12, 22)
        .and_then(|d| d.and_hms_opt(8, 0, 0))
        .expect("jam")
}

fn insert(ctx: &mut Ctx<'_>, doctype: &str, value: Value) -> Result<()> {
    let row: Row = serde_json::from_value(value)?;
    ctx.store.insert(doctype, row)
}

fn value_of(ctx: &mut Ctx<'_>, doctype: &str, name: &str, field: &str) -> Result<Value> {
    Ok(store::get(ctx.store, doctype, name)?
        .and_then(|r| r.get(field).cloned())
        .unwrap_or(Value::Null))
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    insert(
        ctx,
        "Company",
        json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR", "docstatus": 0}),
    )?;
    insert(
        ctx,
        "Fiscal Year",
        json!({"name": "2026", "year_start_date": "2026-01-01", "year_end_date": "2026-12-31",
            "disabled": 0, "docstatus": 0}),
    )?;
    insert(
        ctx,
        "Warehouse",
        json!({"name": "Gudang - C", "company": "_C", "is_group": 0, "disabled": 0, "docstatus": 0}),
    )?;
    for (name, restricted) in [("A", 0), ("R", 1)] {
        insert(
            ctx,
            "Item",
            json!({"name": name, "item_code": name, "item_name": name, "is_stock_item": 1, "stock_uom": "Nos",
                "restrict_to_companies": restricted, "disabled": 0, "docstatus": 0}),
        )?;
    }
    insert(
        ctx,
        "Company Restriction",
        json!({"name": "CR-1", "parent": "R", "parenttype": "Item", "parentfield": "allowed_companies",
            "company": "_D", "idx": 1, "docstatus": 0}),
    )?;
    for (address, kind, party) in [("A-1", "Company", "_C"), ("A-2", "Customer", "Toko")] {
        insert(
            ctx,
            "Address",
            json!({"name": address, "address_line1": "Jalan 1", "city": "Solo", "docstatus": 0}),
        )?;
        insert(
            ctx,
            "Dynamic Link",
            json!({"name": format!("DL-{address}"), "parent": address, "parenttype": "Address",
                "parentfield": "links", "link_doctype": kind, "link_name": party, "idx": 1, "docstatus": 0}),
        )?;
    }
    insert(
        ctx,
        "Driver",
        json!({"name": "DRV-1", "full_name": "Sopir", "status": "Active", "docstatus": 0}),
    )?;
    insert(
        ctx,
        "Delivery Note",
        json!({"name": "DN-1", "company": "_C", "base_grand_total": 150, "docstatus": 1}),
    )?;
    insert(
        ctx,
        "Delivery Note",
        json!({"name": "DN-2", "company": "_C", "docstatus": 0}),
    )?;
    Ok(())
}

fn shipment(ctx: &mut Ctx<'_>) -> Result<()> {
    let mut doc: Shipment = serde_json::from_value(json!({
        "pickup_from_type": "Company", "pickup_company": "_C", "pickup_address_name": "A-1",
        "delivery_to_type": "Customer", "delivery_customer": "Toko", "delivery_address_name": "A-2",
        "pickup_date": "2026-12-23", "pickup_from": "09:00:00", "pickup_to": "10:00:00",
        "description_of_content": "Barang",
        "shipment_parcel": [{"weight": 2, "count": 3}],
        "shipment_delivery_note": [{"delivery_note": "DN-1"}],
    }))?;
    document::insert(ctx, &mut doc)?;
    assert_eq!(doc.value_of_goods.normalize(), Decimal::from(150));
    assert_eq!(doc.total_weight.normalize(), Decimal::from(6));
    assert_eq!(doc.pickup.as_deref(), Some("_C"));
    document::submit(ctx, &mut doc)?;
    assert_eq!(doc.status.as_deref(), Some("Submitted"));

    let mut wrong = doc.clone();
    wrong.base.name = String::new();
    wrong.base.docstatus = frappe_core::meta::DocStatus::Draft;
    wrong.delivery_customer = Some("Lain".to_string());
    let error = document::insert(ctx, &mut wrong).expect_err("alamat bukan milik party");
    assert!(error.to_string().contains("is not linked to Customer"), "{error}");
    Ok(())
}

fn delivery_trip(ctx: &mut Ctx<'_>) -> Result<()> {
    let mut trip: DeliveryTrip = serde_json::from_value(json!({
        "naming_series": "MAT-DT-.YYYY.-", "company": "_C", "driver": "DRV-1", "vehicle": "B-1",
        "departure_time": "2026-12-23 09:00:00",
        "delivery_stops": [{"address": "A-2", "delivery_note": "DN-2"}],
    }))?;
    document::insert(ctx, &mut trip)?;
    let name = Value::from(trip.base.name.as_str());
    assert_eq!(value_of(ctx, "Delivery Note", "DN-2", "delivery_trip")?, name);
    assert_eq!(value_of(ctx, "Delivery Note", "DN-2", "lr_no")?, name);
    assert_eq!(
        trip.delivery_stops[0].customer_address.as_deref(),
        Some("Jalan 1<br>Solo")
    );
    let mut draft: DeliveryTrip = document::get(ctx, &trip.base.name)?;
    let error = document::submit(ctx, &mut draft).expect_err("DN masih draf");
    assert!(
        error.to_string().contains("still in draft state: DN-2"),
        "{error}"
    );

    store::set_value(
        ctx.store,
        "Delivery Note",
        "DN-2",
        &[("docstatus", Value::from(1))],
    )?;
    let mut trip: DeliveryTrip = document::get(ctx, &trip.base.name)?;
    document::submit(ctx, &mut trip)?;
    assert_eq!(trip.status.as_deref(), Some("Scheduled"));
    document::cancel(ctx, &mut trip)?;
    assert_eq!(
        value_of(ctx, "Delivery Note", "DN-2", "delivery_trip")?,
        Value::Null
    );
    Ok(())
}

fn reorder_and_restriction(ctx: &mut Ctx<'_>) -> Result<()> {
    insert(
        ctx,
        "Item Reorder",
        json!({"name": "IR-1", "parent": "A", "parenttype": "Item", "parentfield": "reorder_levels",
            "warehouse": "Gudang - C", "material_request_type": "Purchase",
            "warehouse_reorder_level": 10, "warehouse_reorder_qty": 5, "idx": 1, "docstatus": 0}),
    )?;
    insert(
        ctx,
        "Bin",
        json!({"name": "BIN-1", "item_code": "A", "warehouse": "Gudang - C", "projected_qty": 2,
            "docstatus": 0}),
    )?;
    assert!(erp_stock::reorder::run(ctx)?.created.is_empty());
    single::set_value(ctx, "Stock Settings", &[("auto_indent", Value::from(1))])?;
    let out = erp_stock::reorder::run(ctx)?;
    assert_eq!(out.errors, Vec::<String>::new());
    assert_eq!(out.created.len(), 1);
    let request: MaterialRequest = document::get(ctx, &out.created[0])?;
    // 2 + 5 masih di bawah level 10, jadi selisihnya ditambahkan
    assert_eq!(request.items[0].qty.normalize(), Decimal::from(13));

    let mut blocked: MaterialRequest = serde_json::from_value(json!({
        "company": "_C", "transaction_date": "2026-12-22", "schedule_date": "2026-12-23",
        "material_request_type": "Purchase",
        "items": [{"item_code": "R", "qty": 1, "uom": "Nos", "stock_uom": "Nos", "conversion_factor": 1,
            "warehouse": "Gudang - C", "schedule_date": "2026-12-23"}],
    }))?;
    let error = document::insert(ctx, &mut blocked).expect_err("item dibatasi");
    assert!(
        error.to_string().contains("cannot be used with Company"),
        "{error}"
    );
    Ok(())
}

#[test]
fn logistics_documents() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    ctx.flags.ignore_links = true;
    fixtures(&mut ctx)?;
    shipment(&mut ctx)?;
    delivery_trip(&mut ctx)?;
    reorder_and_restriction(&mut ctx)
}
