//! STK-02-005 Item, STK-02-001 Batch, STK-02-017 Serial No, STK-02-013 Putaway Rule, STK-03-005 Stock Settings.

use erp_stock_core::batch::{BATCH, SERIAL_NO, update_maintenance_status, via_stock_ledger};
use erp_stock_core::putaway::available_capacity;
use erp_stock_core::{Batch, Item, ItemAttribute, PutawayRule, SerialNo, StockSettings, Warehouse};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{
    CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, defaults, document, single, store, test_store,
};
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
    // tabel anak `Item.allowed_companies` milik crate erp_party (lapisan di atas)
    reg.load_json(&[include_str!("../../erp_party/doctypes/company_restriction.json")])?;
    Ok(reg)
}

fn row(v: Value) -> Result<Row> {
    Ok(serde_json::from_value(v)?)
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

fn item_json(code: &str, extra: Value) -> Value {
    let mut v = json!({"item_code": code, "item_group": "Produk", "stock_uom": "Nos", "is_stock_item": 1});
    if let (Value::Object(base), Value::Object(extra)) = (&mut v, extra) {
        base.extend(extra);
    }
    v
}

fn enable_serial_batch(ctx: &mut Ctx<'_>) -> Result<()> {
    single::set_value(
        ctx,
        "Stock Settings",
        &[("enable_serial_and_batch_no_for_item", json!(1))],
    )
}

macro_rules! setup {
    ($ctx:ident) => {
        let _serial = SCHEMA.lock().unwrap_or_else(PoisonError::into_inner);
        let reg = registry()?;
        let mut store = test_store(&reg)?;
        let mut $ctx = Ctx::new(&mut *store, &reg, "Administrator");
        $ctx.flags.ignore_links = true;
    };
}

#[test]
fn item_uoms_types_and_settings() -> Result<()> {
    setup!(ctx);
    let a: Item = insert(&mut ctx, item_json(" A ", json!({})))?;
    assert_eq!(a.base.name, "A");
    assert_eq!(a.item_name.as_deref(), Some("A"));
    assert_eq!(a.uoms.len(), 1);
    assert_eq!(a.uoms[0].conversion_factor, Decimal::ONE);

    let twice =
        json!({"uoms": [{"uom": "Box", "conversion_factor": 10}, {"uom": "Box", "conversion_factor": 5}]});
    assert!(message(insert::<Item>(&mut ctx, item_json("B", twice))).contains("entered more than once"));
    let stock = json!({"uoms": [{"uom": "Nos", "conversion_factor": 2}]});
    assert!(
        message(insert::<Item>(&mut ctx, item_json("B", stock))).starts_with("Conversion factor for default")
    );
    let serial = json!({"is_stock_item": 0, "has_serial_no": 1});
    assert_eq!(
        message(insert::<Item>(&mut ctx, item_json("B", serial))),
        "'Has Serial No' cannot be 'Yes' for non-stock item"
    );
    let batch = json!({"has_batch_no": 1});
    assert!(
        message(insert::<Item>(&mut ctx, item_json("B", batch.clone())))
            .starts_with("Cannot enable <strong>Has Batch No</strong>")
    );
    enable_serial_batch(&mut ctx)?;
    let b: Item = insert(&mut ctx, item_json("B", batch))?;
    assert!(b.has_batch_no);

    let series = json!({"has_serial_no": 1, "serial_no_series": "#####"});
    let error = message(insert::<Item>(&mut ctx, item_json("S", series)));
    assert!(
        error.contains("There are no letters or numbers before the running number"),
        "{error}"
    );
    let asset = json!({"is_fixed_asset": 1, "asset_category": "Mesin"});
    assert_eq!(
        message(insert::<Item>(&mut ctx, item_json("F", asset))),
        "Fixed Asset Item must be a non-stock item."
    );
    let customer = json!({"is_customer_provided_item": 1, "is_purchase_item": 1});
    assert!(message(insert::<Item>(&mut ctx, item_json("C", customer))).contains("cannot be Purchase Item"));
    let customer = json!({"is_customer_provided_item": 1, "is_purchase_item": 0});
    let c: Item = insert(&mut ctx, item_json("C", customer))?;
    assert_eq!(
        c.default_material_request_type.as_deref(),
        Some("Customer Provided")
    );

    let reorder = json!({"reorder_levels": [
        {"warehouse": "G", "material_request_type": "Purchase", "warehouse_reorder_level": 1, "warehouse_reorder_qty": 1},
        {"warehouse": "G", "material_request_type": "Purchase", "warehouse_reorder_level": 1, "warehouse_reorder_qty": 1}]});
    assert!(
        message(insert::<Item>(&mut ctx, item_json("R", reorder))).contains("A reorder entry already exists")
    );
    let reorder = json!({"reorder_levels": [{"warehouse": "G", "material_request_type": "Purchase",
        "warehouse_reorder_level": 5}]});
    assert_eq!(
        message(insert::<Item>(&mut ctx, item_json("R", reorder))),
        "Row #1: Please set reorder quantity"
    );

    let barcode = json!({"barcodes": [{"barcode": "899123", "barcode_type": "Lain"}]});
    let r: Item = insert(&mut ctx, item_json("R", barcode.clone()))?;
    assert_eq!(r.barcodes[0].barcode_type, None);
    assert_eq!(
        message(insert::<Item>(&mut ctx, item_json("R2", barcode))),
        "Barcode 899123 already used in Item R"
    );
    let taxes = json!({"taxes": [{"item_tax_template": "PPN"}, {"item_tax_template": "PPN"}]});
    assert!(message(insert::<Item>(&mut ctx, item_json("T", taxes))).contains("entered twice"));
    let customers = json!({"customer_items": [{"ref_code": "K1"}, {"ref_code": "K2"}, {"ref_code": "K1"}]});
    let k: Item = insert(&mut ctx, item_json("K", customers))?;
    assert_eq!(k.customer_code.as_deref(), Some("K1,K2"));

    // penamaan lewat naming series
    defaults::set_default(&mut ctx, "item_naming_by", Some("Naming Series"), "__default")?;
    let mut named: Item = serde_json::from_value(item_json("", json!({})))?;
    named.item_code = None;
    document::insert(&mut ctx, &mut named)?;
    assert!(named.base.name.starts_with("STO-ITEM-"), "{}", named.base.name);
    assert!(named.base.name.ends_with("00001"), "{}", named.base.name);
    assert_eq!(named.item_code.as_deref(), Some(named.base.name.as_str()));
    Ok(())
}

#[test]
fn item_locked_after_transactions() -> Result<()> {
    setup!(ctx);
    enable_serial_batch(&mut ctx)?;
    insert::<Item>(&mut ctx, item_json("A", json!({})))?;
    ctx.store.insert(
        "Item Price",
        row(json!({"name": "IP-1", "item_code": "A", "uom": "Nos", "price_list": "Ritel", "docstatus": 0}))?,
    )?;
    ctx.store.insert(
        "Stock Ledger Entry",
        row(
            json!({"name": "SLE-1", "item_code": "A", "warehouse": "G", "is_cancelled": 0, "stock_uom": "Nos",
            "voucher_type": "Stock Entry", "voucher_no": "SE-1", "actual_qty": 1, "docstatus": 1}),
        )?,
    )?;
    let mut a: Item = document::get(&mut ctx, "A")?;
    a.stock_uom = Some("Box".into());
    assert!(
        message(document::save(&mut ctx, &mut a))
            .starts_with("Default Unit of Measure for Item A cannot be changed")
    );
    let mut a: Item = document::get(&mut ctx, "A")?;
    a.has_batch_no = true;
    let error = message(document::save(&mut ctx, &mut a));
    assert!(
        error.starts_with(
            "As there are existing submitted transactions against item A, you can not change the value of <strong>Has Batch No</strong>."
        ),
        "{error}"
    );
    assert!(error.ends_with("Stock Entry SE-1"), "{error}");
    let mut a: Item = document::get(&mut ctx, "A")?;
    a.valuation_method = Some("Moving Average".into());
    document::save(&mut ctx, &mut a)?; // FIFO ke Moving Average boleh
    a.valuation_method = Some("Standard Cost".into());
    // `cant_change` lebih dulu dari cek Standard Cost
    assert!(message(document::save(&mut ctx, &mut a)).contains("<strong>Valuation Method</strong>"));
    let mut a: Item = document::get(&mut ctx, "A")?;
    a.is_fixed_asset = true;
    a.is_stock_item = false;
    a.asset_category = Some("Mesin".into());
    assert!(message(document::save(&mut ctx, &mut a)).contains("Stock Ledger is created"));

    // nama dan deskripsi Item ikut ke Item Price
    let mut a: Item = document::get(&mut ctx, "A")?;
    a.item_name = Some("Barang A".into());
    document::save(&mut ctx, &mut a)?;
    let price = store::get(ctx.store, "Item Price", "IP-1")?.unwrap_or_default();
    assert_eq!(price.get("item_name"), Some(&json!("Barang A")));
    // UOM yang dipakai Item Price tidak boleh dihapus dari tabel
    ctx.store.insert(
        "Item Price",
        row(json!({"name": "IP-2", "item_code": "A", "uom": "Box", "price_list": "Ritel", "docstatus": 0}))?,
    )?;
    let mut a: Item = document::get(&mut ctx, "A")?;
    a.uoms.push(serde_json::from_value(
        json!({"uom": "Box", "conversion_factor": 12}),
    )?);
    document::save(&mut ctx, &mut a)?;
    let mut a: Item = document::get(&mut ctx, "A")?;
    a.uoms.retain(|u| u.uom.as_deref() != Some("Box"));
    assert!(message(document::save(&mut ctx, &mut a)).contains("Item Price IP-2 uses it"));

    // hapus Item: Bin dan Item Price ikut dihapus
    ctx.store
        .delete("Stock Ledger Entry", &[("name", json!("SLE-1"))])?;
    document::delete::<Item>(&mut ctx, "A")?;
    assert!(
        ctx.store
            .find("Item Price", &[("item_code", json!("A"))])?
            .is_empty()
    );
    Ok(())
}

#[test]
fn item_variants() -> Result<()> {
    setup!(ctx);
    insert::<Item>(&mut ctx, item_json("A", json!({})))?;
    let value = |v: &str, a: &str| json!({"attribute_value": v, "abbr": a});
    insert::<ItemAttribute>(
        &mut ctx,
        json!({"attribute_name": "Warna", "item_attribute_values": [value("Merah", "M"), value("Biru", "B")]}),
    )?;
    insert::<ItemAttribute>(
        &mut ctx,
        json!({"attribute_name": "Ukuran", "numeric_values": 1, "from_range": 10, "to_range": 20, "increment": 2.5}),
    )?;
    let attributes = json!({"has_variants": 1, "attributes": [{"attribute": "Warna"},
        {"attribute": "Ukuran", "numeric_values": 1, "from_range": 10, "to_range": 20, "increment": 2.5}]});
    let template: Item = insert(&mut ctx, item_json("T", attributes))?;
    assert_eq!(template.variant_based_on.as_deref(), Some("Item Attribute"));
    assert_eq!(
        message(insert::<Item>(
            &mut ctx,
            item_json("X", json!({"has_variants": 1}))
        )),
        "Attribute table is mandatory"
    );

    let variant = |code: &str, color: &str, size: &str| {
        item_json(
            code,
            json!({"variant_of": "T", "attributes": [{"attribute": "Warna", "attribute_value": color},
                {"attribute": "Ukuran", "attribute_value": size}]}),
        )
    };
    let red: Item = insert(&mut ctx, variant("T-M", "Merah", "12.5"))?;
    assert!(
        red.attributes
            .iter()
            .all(|a| a.variant_of.as_deref() == Some("T"))
    );
    assert_eq!(
        message(insert::<Item>(&mut ctx, variant("T-M2", "Merah", "12.5"))),
        "Item variant T-M exists with same attributes"
    );
    assert_eq!(
        message(insert::<Item>(&mut ctx, variant("T-H", "Hijau", "10"))),
        "Attribute Value <strong>Hijau</strong> is not valid for the selected attribute <strong>Warna</strong>."
    );
    assert_eq!(
        message(insert::<Item>(&mut ctx, variant("T-B", "Biru", "11"))),
        "Value for Attribute Ukuran must be within the range of 10.0 to 20.0 in the increments of 2.5 for Item T-B"
    );
    insert::<Item>(&mut ctx, variant("T-B", "Biru", "20"))?;
    let other = item_json(
        "T-Z",
        json!({"variant_of": "T", "stock_uom": "Box",
        "attributes": [{"attribute": "Warna", "attribute_value": "Biru"}]}),
    );
    assert!(
        message(insert::<Item>(&mut ctx, other)).starts_with("Default Unit of Measure for Variant 'Box'")
    );
    assert_eq!(
        message(insert::<Item>(
            &mut ctx,
            item_json("Y", json!({"variant_of": "A"}))
        )),
        "Item <strong>A</strong> is not a template item."
    );

    let mut template: Item = document::get(&mut ctx, "T")?;
    template.has_variants = false;
    assert_eq!(
        message(document::save(&mut ctx, &mut template)),
        "Item has variants."
    );
    let mut template: Item = document::get(&mut ctx, "T")?;
    template
        .attributes
        .retain(|a| a.attribute.as_deref() == Some("Warna"));
    assert!(
        message(document::save(&mut ctx, &mut template)).contains("deleted attributes exist in Variants")
    );
    // menghapus template ikut menghapus varian
    document::delete::<Item>(&mut ctx, "T")?;
    assert!(ctx.store.find("Item", &[("variant_of", json!("T"))])?.is_empty());
    Ok(())
}

#[test]
fn batches() -> Result<()> {
    setup!(ctx);
    enable_serial_batch(&mut ctx)?;
    let auto = json!({"has_batch_no": 1, "create_new_batch": 1, "batch_number_series": "B-.###"});
    insert::<Item>(&mut ctx, item_json("B", auto))?;
    insert::<Item>(&mut ctx, item_json("M", json!({"has_batch_no": 1})))?;
    insert::<Item>(&mut ctx, item_json("N", json!({})))?;
    let expiry =
        json!({"has_batch_no": 1, "has_expiry_date": 1, "shelf_life_in_days": 10, "create_new_batch": 1});
    insert::<Item>(&mut ctx, item_json("E", expiry))?;

    let first: Batch = insert(&mut ctx, json!({"item": "B"}))?;
    assert_eq!(first.batch_id.as_deref(), Some("B-001"));
    assert_eq!(first.base.name.len(), 10, "{}", first.base.name);
    assert!(first.use_batchwise_valuation);
    assert_eq!(first.manufacturing_date, Some(ctx.now().date()));
    assert_eq!(BATCH.resolve(&mut ctx, "B", " b-001 ")?, first.base.name);

    let manual: Batch = insert(&mut ctx, json!({"item": "M", "batch_id": " X1 "}))?;
    assert_eq!(manual.batch_id.as_deref(), Some("X1"));
    assert_eq!(
        message(insert::<Batch>(&mut ctx, json!({"item": "M", "batch_id": "x1"}))),
        "Batch x1 already exists for Item M"
    );
    insert::<Batch>(&mut ctx, json!({"item": "B", "batch_id": "X1"}))?; // nomor sama, Item lain
    assert_eq!(
        message(insert::<Batch>(&mut ctx, json!({"item": "M"}))),
        "Batch ID is mandatory"
    );
    assert_eq!(
        message(insert::<Batch>(&mut ctx, json!({"item": "N", "batch_id": "Z"}))),
        "The selected item cannot have Batch"
    );
    let dated: Batch = insert(
        &mut ctx,
        json!({"item": "E", "batch_id": "E1", "manufacturing_date": "2026-01-01"}),
    )?;
    assert_eq!(dated.expiry_date, NaiveDate::from_ymd_opt(2026, 1, 11));
    let wrong = json!({"item": "E", "batch_id": "E2", "manufacturing_date": "2026-02-01", "expiry_date": "2026-01-01"});
    assert_eq!(
        message(insert::<Batch>(&mut ctx, wrong)),
        "<strong>Expiry Date</strong> must be after <strong>Manufacturing Date</strong>"
    );
    // Moving Average + do_not_use_batchwise_valuation
    single::set_value(
        &mut ctx,
        "Stock Settings",
        &[("do_not_use_batchwise_valuation", json!(1))],
    )?;
    insert::<Item>(
        &mut ctx,
        item_json(
            "V",
            json!({"has_batch_no": 1, "valuation_method": "Moving Average"}),
        ),
    )?;
    let moving: Batch = insert(&mut ctx, json!({"item": "V", "batch_id": "V1"}))?;
    assert!(!moving.use_batchwise_valuation);
    Ok(())
}

#[test]
fn serial_numbers() -> Result<()> {
    setup!(ctx);
    enable_serial_batch(&mut ctx)?;
    insert::<Item>(
        &mut ctx,
        item_json("S", json!({"has_serial_no": 1, "serial_no_series": "SN-.####"})),
    )?;
    let direct = json!({"item_code": "S", "serial_no": "SN-1", "warehouse": "G", "company": "_C"});
    assert!(
        message(insert::<SerialNo>(&mut ctx, direct.clone()))
            .starts_with("New Serial No cannot have Warehouse")
    );
    let mut posted: SerialNo = serde_json::from_value(direct)?;
    via_stock_ledger(|| document::insert(&mut ctx, &mut posted))?;
    assert_eq!(SERIAL_NO.resolve(&mut ctx, "S", "sn-1")?, posted.base.name);
    assert_eq!(
        message(insert::<SerialNo>(
            &mut ctx,
            json!({"item_code": "S", "serial_no": " sn-1 ", "company": "_C"})
        )),
        "Serial No sn-1 already exists for Item S"
    );
    let warranty: SerialNo = insert(
        &mut ctx,
        json!({"item_code": "S", "serial_no": "SN-2", "company": "_C", "warranty_expiry_date": "2999-01-01", "amc_expiry_date": "2000-01-01"}),
    )?;
    assert_eq!(warranty.maintenance_status.as_deref(), Some("Under Warranty"));
    let mut moved: SerialNo = document::get(&mut ctx, &warranty.base.name)?;
    moved.warehouse = Some("G".into());
    assert_eq!(
        message(document::save(&mut ctx, &mut moved)),
        "Warehouse cannot be changed for Serial No."
    );
    let mut moved: SerialNo = document::get(&mut ctx, &warranty.base.name)?;
    moved.warehouse = Some("G".into());
    via_stock_ledger(|| document::save(&mut ctx, &mut moved))?;

    ctx.store.insert(
        "Serial No",
        row(
            json!({"name": "old", "item_code": "S", "serial_no": "SN-3", "warranty_expiry_date": "2000-01-01",
            "maintenance_status": "Under Warranty", "docstatus": 0}),
        )?,
    )?;
    update_maintenance_status(&mut ctx)?;
    let old = store::get(ctx.store, "Serial No", "old")?.unwrap_or_default();
    assert_eq!(old.get("maintenance_status"), Some(&json!("Out of Warranty")));

    ctx.store.insert(
        "Stock Ledger Entry",
        row(json!({"name": "SLE-1", "item_code": "S", "warehouse": "G", "is_cancelled": 0, "serial_no": "x\nOLD",
            "voucher_type": "Stock Entry", "voucher_no": "SE-1", "actual_qty": 1, "docstatus": 1}))?,
    )?;
    assert_eq!(
        message(document::delete::<SerialNo>(&mut ctx, "old")),
        "Cannot delete Serial No SN-3, as it is used in stock transactions"
    );
    Ok(())
}

#[test]
fn putaway_rules() -> Result<()> {
    setup!(ctx);
    ctx.store.insert(
        "Company",
        row(json!({"name": "_C", "company_name": "_C", "abbr": "C", "default_currency": "IDR", "docstatus": 0}))?,
    )?;
    ctx.flags.ignore_mandatory = true;
    insert::<Warehouse>(
        &mut ctx,
        json!({"warehouse_name": "Semua", "company": "_C", "is_group": 1}),
    )?;
    ctx.flags.ignore_mandatory = false;
    insert::<Warehouse>(
        &mut ctx,
        json!({"warehouse_name": "Rak", "company": "_C", "parent_warehouse": "Semua - C"}),
    )?;
    let boxes = json!({"uoms": [{"uom": "Box", "conversion_factor": 10}]});
    insert::<Item>(&mut ctx, item_json("P", boxes))?;
    insert::<Item>(&mut ctx, item_json("J", json!({"is_stock_item": 0})))?;

    let rule = |item: &str, warehouse: &str, capacity: i64, priority: i64| {
        json!({"item_code": item, "warehouse": warehouse, "company": "_C", "capacity": capacity, "uom": "Box",
            "priority": priority})
    };
    let first: PutawayRule = insert(&mut ctx, rule("P", "Rak - C", 5, 1))?;
    assert_eq!(first.base.name, "PUT-0001");
    assert_eq!(first.stock_capacity, Decimal::from(50));
    assert_eq!(first.conversion_factor, Decimal::from(10));
    assert_eq!(first.stock_uom.as_deref(), Some("Nos"));
    assert!((available_capacity(&mut ctx, "PUT-0001")? - 50.0).abs() < 1e-9);
    assert_eq!(
        message(insert::<PutawayRule>(&mut ctx, rule("P", "Rak - C", 5, 1))),
        "Putaway Rule already exists for Item <strong>P</strong> in Warehouse <strong>Rak - C</strong>."
    );
    assert_eq!(
        message(insert::<PutawayRule>(&mut ctx, rule("P", "Semua - C", 5, 1))),
        "Warehouse <strong>Semua - C</strong> must be an enabled warehouse that is not a group."
    );
    assert_eq!(
        message(insert::<PutawayRule>(&mut ctx, rule("J", "Rak - C", 5, 1))),
        "Item <strong>J</strong> is not a stock item."
    );
    document::delete::<PutawayRule>(&mut ctx, "PUT-0001")?;
    assert_eq!(
        message(insert::<PutawayRule>(&mut ctx, rule("P", "Rak - C", 0, 1))),
        "Capacity must be greater than 0"
    );
    assert_eq!(
        message(insert::<PutawayRule>(&mut ctx, rule("P", "Rak - C", 1, 0))),
        "Priority cannot be less than 1."
    );
    Ok(())
}

#[test]
fn stock_settings_serial_batch_switch() -> Result<()> {
    setup!(ctx);
    let mut settings: StockSettings = single::get_doc(&mut ctx)?;
    settings.enable_serial_and_batch_no_for_item = true;
    document::save(&mut ctx, &mut settings)?;
    assert_eq!(
        defaults::get_default(&mut ctx, "enable_serial_and_batch_no_for_item", "__default")?.as_deref(),
        Some("1")
    );
    insert::<Item>(&mut ctx, item_json("S", json!({"has_serial_no": 1})))?;
    let mut settings: StockSettings = single::get_doc(&mut ctx)?;
    settings.enable_serial_and_batch_no_for_item = false;
    assert!(message(document::save(&mut ctx, &mut settings)).contains("items with serial / batch enabled"));

    ctx.store.insert(
        "Repost Item Valuation",
        row(json!({"name": "R-1", "status": "Queued", "posting_date": "2026-01-05", "docstatus": 1}))?,
    )?;
    let mut settings: StockSettings = single::get_doc(&mut ctx)?;
    settings.stock_frozen_upto = NaiveDate::from_ymd_opt(2026, 1, 31);
    assert!(message(document::save(&mut ctx, &mut settings)).starts_with("Stock/Accounts can not be frozen"));
    let mut settings: StockSettings = single::get_doc(&mut ctx)?;
    settings.stock_frozen_upto = NaiveDate::from_ymd_opt(2026, 1, 1);
    document::save(&mut ctx, &mut settings)?;
    Ok(())
}
