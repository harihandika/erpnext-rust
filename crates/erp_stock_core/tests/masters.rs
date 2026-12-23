//! SET STK-02: master stok.

use erp_stock_core::{
    CustomsTariffNumber, ItemAlternative, ItemAttribute, ItemLeadTime, ItemManufacturer, ItemPrice,
    Manufacturer, PriceList, QualityInspectionParameter, QualityInspectionParameterGroup,
    QualityInspectionTemplate, ShipmentParcelTemplate, StockEntryType, UomCategory, WarehouseType,
};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, document, store, test_store};
use std::sync::{Mutex, PoisonError};

/// Tes dijalankan bergantian: skema PostgreSQL yang dibuat paralel menghabiskan lock server.
static SCHEMA: Mutex<()> = Mutex::new(());

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    Ok(reg)
}

fn insert<T: frappe_core::Controller>(ctx: &mut Ctx<'_>, v: Value) -> Result<T> {
    let mut d: T = serde_json::from_value(v)?;
    document::insert(ctx, &mut d)?;
    Ok(d)
}

fn message<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(e) => e.to_string(),
        Ok(v) => panic!("expected error, got {v:?}"),
    }
}

fn item(ctx: &mut Ctx<'_>, code: &str, extra: Value) -> Result<()> {
    let mut row: Row = serde_json::from_value(json!({"name": code, "item_code": code, "item_name": code,
        "is_stock_item": 1, "docstatus": 0}))?;
    if let Value::Object(extra) = extra {
        row.extend(extra);
    }
    ctx.store.insert("Item", row)
}

macro_rules! setup {
    ($ctx:ident) => {
        let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
        let reg = registry()?;
        let mut store = test_store(&reg)?;
        let mut $ctx = Ctx::new(&mut *store, &reg, "Administrator");
        $ctx.flags.ignore_links = true; // Currency, Supplier, UOM, dsb. tidak diperlukan
    };
}

#[test]
fn price_list_and_item_price() -> Result<()> {
    setup!(ctx);
    item(&mut ctx, "A", json!({}))?;
    item(&mut ctx, "T", json!({"has_variants": 1}))?;
    for code in ["A", "T"] {
        let uom = json!({"name": format!("u-{code}"), "parent": code, "parenttype": "Item", "uom": "Nos",
            "parentfield": "uoms", "conversion_factor": 1});
        ctx.store
            .insert("UOM Conversion Detail", serde_json::from_value(uom)?)?;
    }
    let list = |name: &str| json!({"price_list_name": name, "currency": "IDR", "selling": 1, "enabled": 1});
    let none = insert::<PriceList>(&mut ctx, json!({"price_list_name": "X", "currency": "IDR"}));
    assert_eq!(
        message(none),
        "Price List must be applicable for Buying or Selling"
    );
    let mut retail: PriceList = insert(&mut ctx, list("Ritel"))?;

    let price = |item: &str| json!({"item_code": item, "price_list": "Ritel", "price_list_rate": 100, "supplier": "S", "uom": "Nos"});
    let p: ItemPrice = insert(&mut ctx, price("A"))?;
    assert_eq!(
        (
            p.currency.as_deref(),
            p.selling,
            p.supplier.as_deref(),
            p.item_name.as_deref()
        ),
        (Some("IDR"), true, None, Some("A"))
    );
    assert!(
        message(insert::<ItemPrice>(&mut ctx, price("A"))).starts_with("Item Price appears multiple times")
    );
    assert_eq!(
        message(insert::<ItemPrice>(&mut ctx, price("Z"))),
        "Item Z not found."
    );
    assert!(message(insert::<ItemPrice>(&mut ctx, price("T"))).contains("template item T"));

    retail.currency = Some("USD".into());
    assert!(message(document::save(&mut ctx, &mut retail)).contains("because it has 1 Item Prices in IDR"));
    let mut retail: PriceList = document::get(&mut ctx, "Ritel")?;
    retail.buying = true;
    document::save(&mut ctx, &mut retail)?;
    assert!(document::get::<ItemPrice>(&mut ctx, &p.base.name)?.buying);
    Ok(())
}

#[test]
fn item_masters() -> Result<()> {
    setup!(ctx);
    item(&mut ctx, "A", json!({"allow_alternative_item": 1}))?;
    item(&mut ctx, "B", json!({"allow_alternative_item": 1}))?;
    let alternative = |a: &str, b: &str| json!({"item_code": a, "alternative_item_code": b, "two_way": 1});
    insert::<ItemAlternative>(&mut ctx, alternative("A", "B"))?;
    let twice = insert::<ItemAlternative>(&mut ctx, alternative("A", "B"));
    assert_eq!(message(twice), "Record already exists for the item A");
    let same = insert::<ItemAlternative>(&mut ctx, alternative("A", "A"));
    assert_eq!(message(same), "Alternative item must not be same as item code");

    let attribute =
        |name: &str, values: Value| json!({"attribute_name": name, "item_attribute_values": values});
    let value = |v: &str, a: &str| json!({"attribute_value": v, "abbr": a});
    let bad = insert::<ItemAttribute>(
        &mut ctx,
        attribute("Warna", json!([value("Merah", "M"), value("merah", "X")])),
    );
    assert_eq!(message(bad), "Attribute value: merah must appear only once");
    insert::<ItemAttribute>(&mut ctx, attribute("Ukuran", json!([value("S", "S")])))?;
    let numeric = json!({"attribute_name": "Panjang", "numeric_values": 1, "from_range": 5, "to_range": 1, "increment": 1});
    assert_eq!(
        message(insert::<ItemAttribute>(&mut ctx, numeric)),
        "From Range has to be less than To Range"
    );

    let maker = |part: &str| json!({"item_code": "A", "manufacturer": "M", "manufacturer_part_no": part, "is_default": 1});
    let first: ItemManufacturer = insert(&mut ctx, maker("P1"))?;
    let second: ItemManufacturer = insert(&mut ctx, maker("P2"))?;
    assert!(!document::get::<ItemManufacturer>(&mut ctx, &first.base.name)?.is_default);
    let row = store::get(ctx.store, "Item", "A")?.unwrap_or_default();
    assert_eq!(row.get("default_manufacturer_part_no"), Some(&json!("P2")));
    document::delete::<ItemManufacturer>(&mut ctx, &second.base.name)?;
    let row = store::get(ctx.store, "Item", "A")?.unwrap_or_default();
    assert!(row.get("default_manufacturer_part_no").is_none_or(Value::is_null));

    let lead: ItemLeadTime = insert(
        &mut ctx,
        json!({"item_code": "A", "shift_time_in_hours": 8, "no_of_workstations": 2, "no_of_shift": 1,
            "manufacturing_time_in_mins": 30, "daily_yield": 90}),
    )?;
    assert_eq!((lead.no_of_units_produced, lead.capacity_per_day), (32, 29));
    Ok(())
}

#[test]
fn other_stock_masters() -> Result<()> {
    setup!(ctx);
    insert::<CustomsTariffNumber>(&mut ctx, json!({"tariff_number": "0101"}))?;
    insert::<Manufacturer>(&mut ctx, json!({"short_name": "M"}))?;
    insert::<QualityInspectionParameterGroup>(&mut ctx, json!({"group_name": "Fisik"}))?;
    insert::<QualityInspectionParameter>(&mut ctx, json!({"parameter": "Berat"}))?;
    insert::<UomCategory>(&mut ctx, json!({"category_name": "Massa"}))?;

    let template = |rows: Value| json!({"quality_inspection_template_name": "T", "item_quality_inspection_parameter": rows});
    let numeric = |min: i64, max: i64| json!({"specification": "Berat", "numeric": 1, "min_value": min, "max_value": max});
    assert!(
        message(insert::<QualityInspectionTemplate>(
            &mut ctx,
            template(json!([numeric(5, 1)]))
        ))
        .contains("Minimum Value cannot be greater")
    );
    let twice =
        insert::<QualityInspectionTemplate>(&mut ctx, template(json!([numeric(1, 2), numeric(1, 2)])));
    assert!(message(twice).contains("added more than once"));
    insert::<QualityInspectionTemplate>(&mut ctx, template(json!([numeric(1, 2)])))?;

    let parcel = |weight: i64| json!({"parcel_template_name": "K", "length": 1, "width": 1, "height": 1, "weight": weight});
    assert_eq!(
        message(insert::<ShipmentParcelTemplate>(&mut ctx, parcel(0))),
        "Weight (kg) must be greater than 0"
    );
    insert::<ShipmentParcelTemplate>(&mut ctx, parcel(1))?;

    let kind: StockEntryType = insert(
        &mut ctx,
        json!({"name": "Material Receipt", "purpose": "Material Receipt", "is_standard": 1, "add_to_transit": 0}),
    )?;
    let gone: Result<()> = document::delete::<StockEntryType>(&mut ctx, &kind.base.name);
    assert!(message(gone).contains("cannot be deleted"));
    let bad = insert::<StockEntryType>(
        &mut ctx,
        json!({"name": "Lain", "purpose": "Repack", "is_standard": 1}),
    );
    assert_eq!(message(bad), "Stock Entry Type Lain cannot be set as standard");

    insert::<WarehouseType>(&mut ctx, json!({"name": "Transit"}))?;
    let gone: Result<()> = document::delete::<WarehouseType>(&mut ctx, "Transit");
    assert!(message(gone).contains("required by the system"));
    Ok(())
}
