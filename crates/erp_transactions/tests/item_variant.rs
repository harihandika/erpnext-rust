//! Varian item (`erpnext/controllers/item_variant.py`) dan penyebaran perubahan Item Attribute.
//!
//! Skenario mengikuti `controllers/tests/test_item_variant.py` dan
//! `stock/doctype/item_attribute/test_item_attribute.py`.

use erp_stock_core::{Item, ItemAttribute};
use erp_transactions::item_variant::{
    CREATE_VARIANT_DOC_FOR_QUICK_ENTRY, CreateVariant, GetVariant, INVALID_ATTRIBUTE_VALUE_ERROR,
    create_multiple_variants, create_variant, enqueue_multiple_variant_creation,
    generate_keyed_value_combinations, get_item_codes_by_attributes, get_variant,
    validate_item_variant_attributes,
};
use frappe_core::meta::serde_json::{self, Map, Value, json};
use frappe_core::{
    CORE_DOCTYPE_JSON, Controller, Ctx, Registry, Result, Row, builtin, document, method, queue, test_store,
};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    reg.load_json(queue::DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_party::register(&mut reg)?;
    erp_transactions::register(&mut reg);
    Ok(reg)
}

fn insert<T: Controller>(ctx: &mut Ctx<'_>, v: Value) -> Result<T> {
    let mut d: T = serde_json::from_value(v)?;
    document::insert(ctx, &mut d)?;
    Ok(d)
}

fn object(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

fn txt<'v>(v: &'v Value, key: &str) -> &'v str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn message<T>(result: Result<T>) -> String {
    result.err().map(|e| e.to_string()).unwrap_or_default()
}

macro_rules! setup {
    ($ctx:ident) => {
        let reg = registry()?;
        let mut store = test_store(&reg)?;
        let mut $ctx = Ctx::new(&mut *store, &reg, "Administrator");
        $ctx.flags.ignore_links = true;
        fixtures(&mut $ctx)?;
    };
}

fn fixtures(ctx: &mut Ctx<'_>) -> Result<()> {
    let value = |v: &str, a: &str| json!({"attribute_value": v, "abbr": a});
    insert::<ItemAttribute>(
        ctx,
        json!({"attribute_name": "Warna", "item_attribute_values": [value("Merah", "M"), value("Biru", "B")]}),
    )?;
    insert::<ItemAttribute>(
        ctx,
        json!({"attribute_name": "Ukuran", "numeric_values": 1, "from_range": 10, "to_range": 20,
            "increment": 2.5}),
    )?;
    insert::<Item>(
        ctx,
        json!({"item_code": "T", "item_name": "Kaos", "item_group": "Produk", "stock_uom": "Nos",
            "is_stock_item": 1, "has_variants": 1, "attributes": [{"attribute": "Warna"},
            {"attribute": "Ukuran", "numeric_values": 1, "from_range": 10, "to_range": 20, "increment": 2.5}]}),
    )?;
    Ok(())
}

fn request(args: Value) -> CreateVariant {
    CreateVariant {
        item: "T".into(),
        args,
        use_template_image: Value::from(0),
    }
}

fn find(ctx: &mut Ctx<'_>, args: Value) -> Result<Value> {
    get_variant(
        ctx,
        GetVariant {
            template: "T".into(),
            args,
            ..GetVariant::default()
        },
    )
}

#[test]
fn create_and_find_variants() -> Result<()> {
    setup!(ctx);
    let draft = create_variant(&mut ctx, request(json!({"Warna": "Merah", "Ukuran": "12.5"})))?;
    assert_eq!(txt(&draft, "item_code"), "T-M-12.5");
    assert_eq!(txt(&draft, "item_name"), "Kaos-M-12.5");
    assert_eq!(txt(&draft, "variant_of"), "T");
    assert_eq!(txt(&draft, "item_group"), "Produk");
    assert!(find(&mut ctx, json!({"Warna": "Merah", "Ukuran": "12.5"}))?.is_null());

    let combos = object(json!({"Warna": ["Merah", "Biru"], "Ukuran": ["10"]}));
    assert_eq!(generate_keyed_value_combinations(&combos).len(), 2);
    assert_eq!(create_multiple_variants(&mut ctx, "T", &combos, false)?, 2);
    assert_eq!(create_multiple_variants(&mut ctx, "T", &combos, false)?, 0);
    let found = find(&mut ctx, json!(r#"{"Warna": "Merah", "Ukuran": "10"}"#))?;
    assert_eq!(found, Value::from("T-M-10"));
    assert_eq!(
        get_item_codes_by_attributes(&mut ctx, &object(json!({"Ukuran": ["10"]})), Some("T"))?,
        vec!["T-B-10".to_string(), "T-M-10".to_string()]
    );
    assert_eq!(
        message(find(&mut ctx, json!({}))),
        "Please specify at least one attribute in the Attributes table"
    );

    let args: Row = object(json!({"template": "T", "args": r#"{"Warna": "Biru", "Ukuran": "10"}"#}));
    let existing = method::execute(&mut ctx, CREATE_VARIANT_DOC_FOR_QUICK_ENTRY, "GET", args)?;
    assert_eq!(existing, Value::from("T-B-10"));

    let wrong = json!({"name": "T-X", "variant_of": "T",
        "attributes": [{"attribute": "Warna", "attribute_value": "Hijau"}]});
    let error = validate_item_variant_attributes(&mut ctx, &wrong, None)
        .err()
        .map_or_else(String::new, |e| e.kind().to_string());
    assert_eq!(error, INVALID_ATTRIBUTE_VALUE_ERROR);

    let few =
        enqueue_multiple_variant_creation(&mut ctx, request(json!({"Warna": ["Merah"], "Ukuran": ["15"]})))?;
    assert_eq!(few, Value::from(1));
    let many = enqueue_multiple_variant_creation(
        &mut ctx,
        request(json!({"Warna": ["Merah", "Biru"], "Ukuran": ["10", "12.5", "15", "17.5", "20"]})),
    )?;
    assert_eq!(many, Value::from("queued"));
    Ok(())
}

#[test]
fn attribute_renames_reach_variants() -> Result<()> {
    setup!(ctx);
    let combos = object(json!({"Warna": ["Merah", "Biru"], "Ukuran": ["10"]}));
    create_multiple_variants(&mut ctx, "T", &combos, false)?;

    let mut color: ItemAttribute = document::get(&mut ctx, "Warna")?;
    color.item_attribute_values[0].abbr = Some("MR".into());
    color.item_attribute_values[1].attribute_value = Some("Biru Tua".into());
    document::save(&mut ctx, &mut color)?;

    assert_eq!(
        find(&mut ctx, json!({"Warna": "Merah", "Ukuran": "10"}))?,
        Value::from("T-MR-10")
    );
    let renamed: Item = document::get(&mut ctx, "T-MR-10")?;
    assert_eq!(renamed.item_code.as_deref(), Some("T-MR-10"));
    assert_eq!(renamed.item_name.as_deref(), Some("Kaos-MR-10"));
    assert_eq!(
        find(&mut ctx, json!({"Warna": "Biru Tua", "Ukuran": "10"}))?,
        Value::from("T-B-10")
    );

    let mut color: ItemAttribute = document::get(&mut ctx, "Warna")?;
    color.item_attribute_values.remove(0);
    assert!(
        message(document::save(&mut ctx, &mut color))
            .starts_with("The value Merah is already assigned to an existing Item T-MR-10.")
    );
    Ok(())
}
