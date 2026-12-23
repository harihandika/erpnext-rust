//! Varian item (`erpnext/controllers/item_variant.py`, TRX-04-013) beserta endpoint-nya (TRX-09-004) dan
//! penyebaran perubahan Item Attribute ke varian (`stock/doctype/item_attribute/item_attribute.py`).
//!
//! | Method (path Python) | Argumen | Balasan |
//! |---|---|---|
//! | [`GET_VARIANT`] (POST) | `template`, `args`, `variant`, `manufacturer`, `manufacturer_part_no` | nama varian, dokumen varian (berdasarkan Manufacturer), atau `null` |
//! | [`CREATE_VARIANT`] | `item`, `args`, `use_template_image` | dokumen Item baru yang belum disimpan |
//! | [`ENQUEUE_MULTIPLE_VARIANT_CREATION`] (POST) | `item`, `args`, `use_template_image` | jumlah varian dibuat (< 10 kombinasi) atau `"queued"` |
//! | [`CREATE_VARIANT_DOC_FOR_QUICK_ENTRY`] | `template`, `args` | nama varian yang sudah ada atau dokumen baru |
//!
//! Nilai `disabled` Item Attribute disalin ke varian oleh controller di `erp_stock_core`.

use std::collections::{BTreeMap, BTreeSet};

use erp_stock_core::{Item, ItemAttribute};
use frappe_core::document::{self, DocEvent};
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Map, Value, json};
use frappe_core::method::Method;
use frappe_core::permissions::{self, Perm};
use frappe_core::queue::{self, EnqueueOptions};
use frappe_core::rename::{self, RenameOptions};
use frappe_core::{Ctx, Error, Registry, Result, Row, builtin, mapper, store};

use crate::value::{flag, float, put, record, rows, set, setting_flag, text, throw, truthy};

/// Path Python `get_variant`.
pub const GET_VARIANT: &str = "erpnext.controllers.item_variant.get_variant";
/// Path Python `create_variant`.
pub const CREATE_VARIANT: &str = "erpnext.controllers.item_variant.create_variant";
/// Path Python `enqueue_multiple_variant_creation`.
pub const ENQUEUE_MULTIPLE_VARIANT_CREATION: &str =
    "erpnext.controllers.item_variant.enqueue_multiple_variant_creation";
/// Path Python `create_variant_doc_for_quick_entry`.
pub const CREATE_VARIANT_DOC_FOR_QUICK_ENTRY: &str =
    "erpnext.controllers.item_variant.create_variant_doc_for_quick_entry";
/// Path Python job `create_multiple_variants`.
pub const CREATE_MULTIPLE_VARIANTS_JOB: &str = "erpnext.controllers.item_variant.create_multiple_variants";

/// Jenis error `InvalidItemAttributeValueError`.
pub const INVALID_ATTRIBUTE_VALUE_ERROR: &str = "InvalidItemAttributeValueError";

/// Field template yang tidak pernah disalin ke varian.
const NOT_COPIED: [&str; 7] = [
    "naming_series",
    "item_code",
    "item_name",
    "published_in_website",
    "opening_stock",
    "variant_of",
    "valuation_rate",
];

fn invalid(message: String) -> Error {
    Error::validation_kind(INVALID_ATTRIBUTE_VALUE_ERROR, message)
}

/// `cstr(value)`.
fn cstr(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// `frappe.parse_json`: teks JSON diurai, nilai lain apa adanya.
fn parse_json(value: &Value) -> Result<Value> {
    match value {
        Value::String(s) if s.trim().is_empty() => Ok(Value::Null),
        Value::String(s) => Ok(serde_json::from_str(s)?),
        other => Ok(other.clone()),
    }
}

fn parse_object(value: &Value) -> Result<Map<String, Value>> {
    match parse_json(value)? {
        Value::Object(map) => Ok(map),
        Value::Null => Ok(Map::new()),
        _ => throw("Invalid arguments"),
    }
}

fn as_flag(value: &Value) -> bool {
    match value {
        Value::String(s) => !matches!(s.trim(), "" | "0" | "false"),
        other => truthy(Some(other)),
    }
}

fn item_document(ctx: &mut Ctx<'_>, name: &str) -> Result<Value> {
    crate::value::document(ctx, "Item", name)?.ok_or_else(|| Error::not_found("Item", name))
}

/// `frappe.has_permission("Item", doc=name, throw=True)`.
fn check_read(ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
    let row = store::get(ctx.store, "Item", name)?.ok_or_else(|| Error::not_found("Item", name))?;
    permissions::check(ctx, "Item", Perm::Read, Some(&row))
}

/// `get_item_codes_by_attributes`: item yang cocok dengan semua atribut (nilai tunggal atau daftar).
pub fn get_item_codes_by_attributes(
    ctx: &mut Ctx<'_>,
    filters: &Map<String, Value>,
    template: Option<&str>,
) -> Result<Vec<String>> {
    let mut matched: Option<BTreeSet<String>> = None;
    for (attribute, values) in filters {
        let values: Vec<String> = match values {
            Value::Array(list) => list.iter().map(|v| cstr(Some(v))).collect(),
            other => vec![cstr(Some(other))],
        };
        if values.is_empty() {
            continue;
        }
        let found = ctx.store.find(
            "Item Variant Attribute",
            &[("attribute", Value::from(attribute.as_str()))],
        )?;
        let mut codes = BTreeSet::new();
        for row in found {
            let value = cstr(row.get("attribute_value"));
            let parent = cstr(row.get("parent"));
            if !values.contains(&value) {
                continue;
            }
            if let Some(template) = template {
                let item = store::get(ctx.store, "Item", &parent)?;
                if item.is_none_or(|i| cstr(i.get("variant_of")) != template) {
                    continue;
                }
            }
            codes.insert(parent);
        }
        matched = Some(match matched {
            Some(previous) => previous.intersection(&codes).cloned().collect(),
            None => codes,
        });
    }
    Ok(matched.unwrap_or_default().into_iter().collect())
}

/// `find_variant`: varian `template` dengan atribut persis `args`.
pub fn find_variant(
    ctx: &mut Ctx<'_>,
    template: &str,
    args: &Map<String, Value>,
    except: Option<&str>,
) -> Result<Option<String>> {
    for name in get_item_codes_by_attributes(ctx, args, Some(template))? {
        if Some(name.as_str()) == except {
            continue;
        }
        let variant = item_document(ctx, &name)?;
        let attributes = rows(&variant, "attributes");
        if args.len() == attributes.len()
            && args.iter().all(|(attribute, value)| {
                let value = cstr(Some(value));
                attributes
                    .iter()
                    .any(|r| text(r, "attribute") == attribute && cstr(r.get("attribute_value")) == value)
            })
        {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

/// Argumen [`get_variant`].
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
pub struct GetVariant {
    /// Item template.
    pub template: String,
    /// `{atribut: nilai}` (objek atau teks JSON).
    pub args: Value,
    /// Varian yang dikecualikan.
    pub variant: Option<String>,
    /// Manufacturer (template berdasarkan Manufacturer).
    pub manufacturer: Option<String>,
    /// Nomor part pabrikan.
    pub manufacturer_part_no: Option<String>,
}

/// `get_variant`: varian yang cocok, atau varian baru untuk template berdasarkan Manufacturer.
pub fn get_variant(ctx: &mut Ctx<'_>, request: GetVariant) -> Result<Value> {
    check_read(ctx, &request.template)?;
    let template = item_document(ctx, &request.template)?;
    if text(&template, "variant_based_on") == "Manufacturer" {
        if let Some(manufacturer) = request.manufacturer.as_deref().filter(|m| !m.is_empty()) {
            let part = request.manufacturer_part_no.as_deref();
            return make_variant_based_on_manufacturer(ctx, &template, manufacturer, part);
        }
    }
    let args = parse_object(&request.args)?;
    if args.keys().all(|k| k == "use_template_image") {
        return throw("Please specify at least one attribute in the Attributes table");
    }
    let found = find_variant(ctx, &request.template, &args, request.variant.as_deref())?;
    Ok(found.map_or(Value::Null, Value::from))
}

/// `get_manufacturer_variant`.
pub fn get_manufacturer_variant(
    ctx: &mut Ctx<'_>,
    template: &str,
    manufacturer: &str,
    part_no: Option<&str>,
) -> Result<Option<String>> {
    let found = ctx.store.find(
        "Item Manufacturer",
        &[("manufacturer", Value::from(manufacturer))],
    )?;
    for row in found {
        if cstr(row.get("manufacturer_part_no")) != part_no.unwrap_or_default() {
            continue;
        }
        let code = cstr(row.get("item_code"));
        let item = store::get(ctx.store, "Item", &code)?;
        if item.is_some_and(|i| cstr(i.get("variant_of")) == template) {
            return Ok(Some(code));
        }
    }
    Ok(None)
}

/// Menyimpan dokumen Item baru.
fn insert_item(ctx: &mut Ctx<'_>, doc: Value) -> Result<Value> {
    let row = doc.as_object().cloned().unwrap_or_default();
    let mut item: Item = document::from_row(row)?;
    document::insert(ctx, &mut item)?;
    Ok(Value::Object(document::to_row(&item)?))
}

/// `make_variant_based_on_manufacturer`: varian per manufacturer dan nomor part, disimpan langsung.
pub fn make_variant_based_on_manufacturer(
    ctx: &mut Ctx<'_>,
    template: &Value,
    manufacturer: &str,
    part_no: Option<&str>,
) -> Result<Value> {
    let name = text(template, "name");
    if let Some(existing) = get_manufacturer_variant(ctx, name, manufacturer, part_no)? {
        return item_document(ctx, &existing);
    }
    let mut variant = Value::Object(mapper::new_row(ctx, "Item")?);
    copy_attributes_to_variant(ctx, template, &mut variant)?;
    let mut code = format!("{name} - {manufacturer}");
    if let Some(part) = part_no.filter(|p| !p.is_empty()) {
        code = format!("{code} - {part}");
    }
    let code = builtin::append_number_if_name_exists(ctx, "Item", &code)?;
    put(&mut variant, "item_code", code);
    let variant = ctx.with_flags(|f| f.ignore_mandatory = true, |ctx| insert_item(ctx, variant))?;
    let code = text(&variant, "name").to_string();
    let existing = ctx.store.find(
        "Item Manufacturer",
        &[
            ("item_code", Value::from(code.as_str())),
            ("manufacturer", Value::from(manufacturer)),
        ],
    )?;
    if existing.is_empty() {
        let row = json!({"item_code": code, "manufacturer": manufacturer, "manufacturer_part_no": part_no});
        let mut link: erp_stock_core::ItemManufacturer =
            document::from_row(row.as_object().cloned().unwrap_or_default())?;
        ctx.with_flags(
            |f| {
                f.ignore_mandatory = true;
                f.ignore_permissions = true;
            },
            |ctx| document::insert(ctx, &mut link),
        )?;
    }
    Ok(variant)
}

/// `set_variant_description`.
fn set_variant_description(template: &Value, variant: &mut Value, allowed: &[String]) {
    if !allowed.iter().any(|f| f == "description") {
        if text(variant, "description").is_empty() {
            put(variant, "description", "");
        }
        return;
    }
    if text(template, "variant_based_on") != "Item Attribute" || rows(variant, "attributes").is_empty() {
        return;
    }
    let mut description = text(template, "description").to_string();
    for row in rows(variant, "attributes") {
        description.push_str(&format!(
            "<div>{}: {}</div>",
            text(row, "attribute"),
            cstr(row.get("attribute_value"))
        ));
    }
    if !text(variant, "description").contains(&description) {
        put(variant, "description", description);
    }
}

/// Baris anak template sebagai baris baru varian.
fn copied_rows(source: &Value) -> Value {
    let rows = source.as_array().cloned().unwrap_or_default();
    Value::Array(
        rows.into_iter()
            .map(|mut row| {
                if let Some(map) = row.as_object_mut() {
                    for field in [
                        "name",
                        "parent",
                        "parentfield",
                        "parenttype",
                        "creation",
                        "modified",
                    ] {
                        map.remove(field);
                    }
                    map.insert("docstatus".into(), Value::from(0));
                }
                row
            })
            .collect(),
    )
}

/// `copy_attributes_to_variant`: field wajib dan field di Item Variant Settings ("Variant Field") disalin.
pub fn copy_attributes_to_variant(ctx: &mut Ctx<'_>, template: &Value, variant: &mut Value) -> Result<()> {
    let mut excluded: Vec<&str> = NOT_COPIED.to_vec();
    if text(template, "variant_based_on") == "Manufacturer" {
        excluded.extend(["manufacturer", "manufacturer_part_no"]);
    }
    if !flag(variant, "__islocal") && setting_flag(ctx, "Item Variant Settings", "allow_different_uom")? {
        excluded.extend(["stock_uom", "uoms", "sales_uom", "purchase_uom"]);
    }
    let mut allowed = vec!["variant_based_on".to_string()];
    if ctx.registry.has("Variant Field") {
        for row in ctx.store.find("Variant Field", &[])? {
            allowed.push(cstr(row.get("field_name")));
        }
    }
    for field in &ctx.doctype("Item")?.fields {
        let name = field.fieldname.as_str();
        if !(field.reqd || allowed.iter().any(|a| a == name)) || excluded.contains(&name) {
            continue;
        }
        let value = template.get(name).cloned().unwrap_or(Value::Null);
        if variant.get(name).unwrap_or(&Value::Null) == &value {
            continue;
        }
        if field.fieldtype.is_table() {
            put(variant, name, copied_rows(&value));
        } else {
            put(variant, name, value);
        }
    }
    put(variant, "variant_of", text(template, "name"));
    set_variant_description(template, variant, &allowed);
    Ok(())
}

/// Singkatan atribut; `overrides` memaksa singkatan untuk `(atribut, nilai)` tertentu.
pub fn get_variant_abbreviations(
    ctx: &mut Ctx<'_>,
    attributes: &[Value],
    overrides: &BTreeMap<(String, String), String>,
) -> Result<Vec<String>> {
    let mut abbreviations = Vec::new();
    for row in attributes {
        let attribute = text(row, "attribute");
        let value = cstr(row.get("attribute_value"));
        if let Some(abbr) = overrides
            .get(&(attribute.to_string(), value.clone()))
            .filter(|a| !a.is_empty())
        {
            abbreviations.push(abbr.clone());
            continue;
        }
        let Some(master) = crate::value::document(ctx, "Item Attribute", attribute)? else {
            continue;
        };
        if flag(&master, "numeric_values") {
            abbreviations.push(value);
        } else if let Some(found) = rows(&master, "item_attribute_values")
            .iter()
            .find(|v| text(v, "attribute_value") == value)
        {
            abbreviations.push(text(found, "abbr").to_string());
        }
    }
    Ok(abbreviations)
}

/// `make_variant_item_code`: kode dan nama dari template ditambah singkatan nilai atribut.
pub fn make_variant_item_code(
    ctx: &mut Ctx<'_>,
    template_code: &str,
    template_name: &str,
    variant: &mut Value,
) -> Result<()> {
    if !text(variant, "item_code").is_empty() {
        return Ok(());
    }
    let attributes = rows(variant, "attributes").to_vec();
    let abbreviations = get_variant_abbreviations(ctx, &attributes, &BTreeMap::new())?;
    if !abbreviations.is_empty() {
        let suffix = abbreviations.join("-");
        put(variant, "item_code", format!("{template_code}-{suffix}"));
        put(variant, "item_name", format!("{template_name}-{suffix}"));
    }
    Ok(())
}

/// Argumen [`create_variant`] dan [`enqueue_multiple_variant_creation`].
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
pub struct CreateVariant {
    /// Item template.
    pub item: String,
    /// `{atribut: nilai}` atau `{atribut: [nilai, ...]}` (objek atau teks JSON).
    pub args: Value,
    /// Pakai gambar template.
    pub use_template_image: Value,
}

/// Dokumen varian baru (belum disimpan) untuk `args`.
fn new_variant(ctx: &mut Ctx<'_>, item: &str, args: &Map<String, Value>, image: bool) -> Result<Value> {
    let template = item_document(ctx, item)?;
    let mut variant = Value::Object(mapper::new_row(ctx, "Item")?);
    put(&mut variant, "variant_based_on", "Item Attribute");
    let mut attributes = Vec::new();
    for row in rows(&template, "attributes") {
        let attribute = text(row, "attribute");
        if let Some(value) = args.get(attribute).filter(|v| truthy(Some(v))) {
            attributes.push(
                json!({"doctype": "Item Variant Attribute", "idx": attributes.len() + 1,
                "attribute": attribute, "attribute_value": value}),
            );
        }
    }
    put(&mut variant, "attributes", attributes);
    copy_attributes_to_variant(ctx, &template, &mut variant)?;
    if image && !text(&template, "image").is_empty() {
        put(&mut variant, "image", text(&template, "image"));
    }
    make_variant_item_code(
        ctx,
        text(&template, "item_code"),
        text(&template, "item_name"),
        &mut variant,
    )?;
    Ok(variant)
}

/// `create_variant`.
pub fn create_variant(ctx: &mut Ctx<'_>, request: CreateVariant) -> Result<Value> {
    permissions::check(ctx, "Item", Perm::Create, None)?;
    check_read(ctx, &request.item)?;
    let args = parse_object(&request.args)?;
    new_variant(ctx, &request.item, &args, as_flag(&request.use_template_image))
}

/// `generate_keyed_value_combinations`: semua kombinasi satu nilai per atribut.
pub fn generate_keyed_value_combinations(args: &Map<String, Value>) -> Vec<Map<String, Value>> {
    let mut results: Vec<Map<String, Value>> = Vec::new();
    for (key, values) in args {
        let Some(values) = values.as_array().filter(|v| !v.is_empty()) else {
            continue;
        };
        let previous = if results.is_empty() {
            vec![Map::new()]
        } else {
            results
        };
        results = previous
            .iter()
            .flat_map(|base| {
                values.iter().map(|value| {
                    let mut next = base.clone();
                    next.insert(key.clone(), value.clone());
                    next
                })
            })
            .collect();
    }
    results
}

/// `create_multiple_variants`: menyimpan varian untuk setiap kombinasi yang belum ada; mengembalikan jumlahnya.
pub fn create_multiple_variants(
    ctx: &mut Ctx<'_>,
    item: &str,
    args: &Map<String, Value>,
    use_template_image: bool,
) -> Result<i64> {
    let mut count = 0;
    for combination in generate_keyed_value_combinations(args) {
        check_read(ctx, item)?;
        if find_variant(ctx, item, &combination, None)?.is_some() {
            continue;
        }
        permissions::check(ctx, "Item", Perm::Create, None)?;
        let variant = new_variant(ctx, item, &combination, use_template_image)?;
        insert_item(ctx, variant)?;
        count += 1;
    }
    Ok(count)
}

fn create_multiple_variants_job(ctx: &mut Ctx<'_>, args: Row) -> Result<()> {
    let args = Value::Object(args);
    let values = parse_object(args.get("args").unwrap_or(&Value::Null))?;
    let image = args.get("use_template_image").is_some_and(as_flag);
    create_multiple_variants(ctx, text(&args, "item"), &values, image).map(|_| ())
}

/// `enqueue_multiple_variant_creation`: kurang dari 10 kombinasi dibuat langsung, selain itu diantrikan.
pub fn enqueue_multiple_variant_creation(ctx: &mut Ctx<'_>, request: CreateVariant) -> Result<Value> {
    let image = as_flag(&request.use_template_image);
    permissions::check(ctx, "Item", Perm::Create, None)?;
    let mut variants = parse_object(&request.args)?;
    variants.retain(|_, v| truthy(Some(v)));
    if variants.is_empty() {
        return throw("Please select at least one attribute value");
    }
    let total = variants
        .values()
        .map(|v| v.as_array().map_or(1, Vec::len))
        .fold(1usize, usize::saturating_mul);
    if total >= 600 {
        return throw("Please do not create more than 500 items at a time");
    }
    if total < 10 {
        return Ok(Value::from(create_multiple_variants(
            ctx,
            &request.item,
            &variants,
            image,
        )?));
    }
    let job = json!({"item": request.item, "args": variants, "use_template_image": image});
    queue::enqueue(
        ctx,
        CREATE_MULTIPLE_VARIANTS_JOB,
        &job.as_object().cloned().unwrap_or_default(),
        &EnqueueOptions::default(),
    )?;
    Ok(Value::from("queued"))
}

/// `validate_is_incremental`: nilai numerik harus di rentang dan sesuai kelipatan.
fn validate_is_incremental(range: &Value, attribute: &str, value: &str, item: &str) -> Result<()> {
    let Ok(number) = value.replace(',', "").trim().parse::<f64>() else {
        return Err(invalid(format!(
            "Value {value} for Attribute {attribute} must be a number for Item {item}"
        )));
    };
    let (from, to, increment) = (
        float(range, "from_range"),
        float(range, "to_range"),
        float(range, "increment"),
    );
    if increment == 0.0 {
        return throw(format!("Increment for Attribute {attribute} cannot be 0"));
    }
    let decimals = |text: &str| match text.rsplit_once('.') {
        Some((_, tail)) => tail.trim_end_matches('0').len(),
        None => text.trim_end_matches('0').len(),
    };
    let places = decimals(value).max(decimals(&frappe_core::float::py_repr(increment)));
    let remainder = frappe_core::float::rounded(
        (number - from).rem_euclid(increment),
        u32::try_from(places).unwrap_or(9),
        frappe_core::num::Rounding::default(),
    );
    if from <= number && number <= to && (remainder == 0.0 || remainder == increment) {
        return Ok(());
    }
    Err(invalid(format!(
        "Value for Attribute {attribute} must be within the range of {} to {} in the increments of {} for Item \
         {item}",
        frappe_core::float::py_repr(from),
        frappe_core::float::py_repr(to),
        frappe_core::float::py_repr(increment)
    )))
}

fn allow_rename_value(ctx: &mut Ctx<'_>) -> Result<bool> {
    setting_flag(ctx, "Item Variant Settings", "allow_rename_attribute_value")
}

/// `validate_item_attribute_value`.
fn validate_item_attribute_value(
    ctx: &mut Ctx<'_>,
    values: &[String],
    attribute: &str,
    value: &str,
    item: &str,
    from_variant: bool,
) -> Result<()> {
    let allow_rename = allow_rename_value(ctx)?;
    if values.iter().any(|v| v == value) || (allow_rename && from_variant) {
        return Ok(());
    }
    Err(invalid(if from_variant {
        format!("{value} is not a valid Value for Attribute {attribute} of Item {item}.")
    } else if allow_rename {
        format!("The value {value} cannot be removed as it is assigned to an existing Item {item}.")
    } else {
        format!(
            "The value {value} is already assigned to an existing Item {item}.<br>To still proceed with editing \
             this Attribute Value, enable Allow Rename Attribute Value in Item Variant Settings."
        )
    }))
}

/// `validate_item_variant_attributes`: `args` bawaan berasal dari atribut `item`.
pub fn validate_item_variant_attributes(
    ctx: &mut Ctx<'_>,
    item: &Value,
    args: Option<&Map<String, Value>>,
) -> Result<()> {
    let own: Map<String, Value> = match args.filter(|a| !a.is_empty()) {
        Some(args) => args.clone(),
        None => rows(item, "attributes")
            .iter()
            .map(|r| {
                (
                    text(r, "attribute").to_lowercase(),
                    r.get("attribute_value").cloned().unwrap_or(Value::Null),
                )
            })
            .collect(),
    };
    let ranges: Vec<Value> = ctx
        .store
        .find(
            "Item Variant Attribute",
            &[("parent", Value::from(text(item, "variant_of")))],
        )?
        .into_iter()
        .map(Value::Object)
        .filter(|r| flag(r, "numeric_values"))
        .collect();
    let name = text(item, "name").to_string();
    for (attribute, value) in &own {
        if !truthy(Some(value)) {
            continue;
        }
        let lower = attribute.to_lowercase();
        let value = cstr(Some(value));
        if let Some(range) = ranges
            .iter()
            .find(|r| text(r, "attribute").to_lowercase() == lower)
        {
            validate_is_incremental(range, attribute, &value, &name)?;
            continue;
        }
        let values: Vec<String> = ctx
            .store
            .find("Item Attribute Value", &[])?
            .iter()
            .filter(|r| cstr(r.get("parent")).to_lowercase() == lower)
            .map(|r| cstr(r.get("attribute_value")))
            .collect();
        validate_item_attribute_value(ctx, &values, attribute, &value, &name, true)?;
    }
    Ok(())
}

/// Argumen [`create_variant_doc_for_quick_entry`].
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
pub struct QuickEntry {
    /// Item template.
    pub template: String,
    /// `{atribut: nilai}`, atau `{manufacturer, manufacturer_part_no}` (objek atau teks JSON).
    pub args: Value,
}

/// `create_variant_doc_for_quick_entry`.
pub fn create_variant_doc_for_quick_entry(ctx: &mut Ctx<'_>, request: QuickEntry) -> Result<Value> {
    check_read(ctx, &request.template)?;
    let template = item_document(ctx, &request.template)?;
    let args = parse_object(&request.args)?;
    let args_value = Value::Object(args.clone());
    if text(&template, "variant_based_on") == "Manufacturer" {
        return get_variant(
            ctx,
            GetVariant {
                template: request.template,
                manufacturer: set(&args_value, "manufacturer").map(str::to_string),
                manufacturer_part_no: set(&args_value, "manufacturer_part_no").map(str::to_string),
                args: args_value,
                variant: None,
            },
        );
    }
    let existing = get_variant(
        ctx,
        GetVariant {
            template: request.template.clone(),
            args: args_value,
            ..GetVariant::default()
        },
    )?;
    if !existing.is_null() {
        return Ok(existing);
    }
    permissions::check(ctx, "Item", Perm::Create, None)?;
    let mut variant = new_variant(ctx, &request.template, &args, false)?;
    let code = text(&variant, "item_code").to_string();
    put(&mut variant, "name", code);
    validate_item_variant_attributes(ctx, &variant, Some(&args))?;
    Ok(variant)
}

/// Nilai atribut sebelum disimpan, per nama baris.
fn previous_values(before: Option<&Value>) -> BTreeMap<&str, &str> {
    before
        .map_or(&[] as &[Value], |b| rows(b, "item_attribute_values"))
        .iter()
        .map(|r| (text(r, "name"), text(r, "attribute_value")))
        .collect()
}

/// Atribut varian (`Item Variant Attribute`) yang dipakai varian, bukan template.
fn variant_attribute_rows(ctx: &mut Ctx<'_>, attribute: &str) -> Result<Vec<Row>> {
    let found = ctx
        .store
        .find("Item Variant Attribute", &[("attribute", Value::from(attribute))])?;
    let mut rows = Vec::new();
    for row in found {
        let item = store::get(ctx.store, "Item", &cstr(row.get("parent")))?;
        if item.is_some_and(|i| !cstr(i.get("variant_of")).is_empty()) {
            rows.push(row);
        }
    }
    Ok(rows)
}

/// `update_variant_attribute_values`: nilai atribut yang diganti nama disalin ke varian.
pub fn update_variant_attribute_values(ctx: &mut Ctx<'_>, doc: &Value, before: Option<&Value>) -> Result<()> {
    if flag(doc, "numeric_values") {
        return Ok(());
    }
    let old = previous_values(before);
    let renames: BTreeMap<&str, &str> = rows(doc, "item_attribute_values")
        .iter()
        .filter_map(|r| {
            let previous = *old.get(text(r, "name"))?;
            let current = text(r, "attribute_value");
            (previous != current).then_some((previous, current))
        })
        .collect();
    if renames.is_empty() {
        return Ok(());
    }
    for row in variant_attribute_rows(ctx, text(doc, "name"))? {
        if let Some(new) = renames.get(cstr(row.get("attribute_value")).as_str()) {
            let name = cstr(row.get("name"));
            store::set_value(
                ctx.store,
                "Item Variant Attribute",
                &name,
                &[("attribute_value", Value::from(*new))],
            )?;
        }
    }
    Ok(())
}

/// `rename_variant_item_code`: kode varian dihitung ulang dari template dan singkatan atribut terkini.
pub fn rename_variant_item_code(
    ctx: &mut Ctx<'_>,
    variant_name: &str,
    old_abbreviations: &BTreeMap<(String, String), String>,
) -> Result<()> {
    let variant = item_document(ctx, variant_name)?;
    let Some(template_name) = set(&variant, "variant_of") else {
        return Ok(());
    };
    let Some(template) = record(ctx, "Item", template_name)? else {
        return Ok(());
    };
    let attributes = rows(&variant, "attributes").to_vec();
    let code = text(&variant, "item_code");
    if !old_abbreviations.is_empty() {
        let previous = get_variant_abbreviations(ctx, &attributes, old_abbreviations)?;
        let expected = format!("{}-{}", text(&template, "item_code"), previous.join("-"));
        if previous.is_empty() || code != expected {
            return Ok(());
        }
    }
    let mut renamed = json!({"attributes": attributes});
    make_variant_item_code(
        ctx,
        text(&template, "item_code"),
        text(&template, "item_name"),
        &mut renamed,
    )?;
    let new_code = text(&renamed, "item_code");
    if new_code.is_empty() || new_code == code {
        return Ok(());
    }
    let new_name = rename::rename::<Item>(ctx, variant_name, new_code, RenameOptions::default())?;
    let mut values = vec![("item_code", Value::from(new_name.as_str()))];
    let item_name = text(&renamed, "item_name");
    if !item_name.is_empty() && item_name != text(&variant, "item_name") {
        values.push(("item_name", Value::from(item_name)));
    }
    store::set_value(ctx.store, "Item", &new_name, &values)?;
    Ok(())
}

/// `update_variant_item_codes_for_abbr_renames`.
pub fn update_variant_item_codes_for_abbr_renames(
    ctx: &mut Ctx<'_>,
    doc: &Value,
    before: Option<&Value>,
) -> Result<()> {
    let Some(before) = before.filter(|_| !flag(doc, "numeric_values")) else {
        return Ok(());
    };
    let old: BTreeMap<&str, &str> = rows(before, "item_attribute_values")
        .iter()
        .map(|r| (text(r, "name"), text(r, "abbr")))
        .collect();
    let attribute = text(doc, "name");
    let changed: BTreeMap<(String, String), String> = rows(doc, "item_attribute_values")
        .iter()
        .filter_map(|r| {
            let previous = *old.get(text(r, "name"))?;
            (previous != text(r, "abbr")).then(|| {
                (
                    (attribute.to_string(), text(r, "attribute_value").to_string()),
                    previous.to_string(),
                )
            })
        })
        .collect();
    if changed.is_empty() {
        return Ok(());
    }
    let variants: BTreeSet<String> = ctx
        .store
        .find("Item Variant Attribute", &[("attribute", Value::from(attribute))])?
        .iter()
        .filter(|r| {
            let key = (attribute.to_string(), cstr(r.get("attribute_value")));
            changed.contains_key(&key)
        })
        .map(|r| cstr(r.get("parent")))
        .collect();
    for variant in variants {
        rename_variant_item_code(ctx, &variant, &changed)?;
    }
    Ok(())
}

/// `ItemAttribute.validate_exising_items`: nilai yang dipakai varian tidak boleh dihapus atau keluar rentang.
pub fn validate_existing_items(ctx: &mut Ctx<'_>, doc: &Value, before: Option<&Value>) -> Result<()> {
    let attribute = text(doc, "name").to_string();
    let values: Vec<String> = rows(doc, "item_attribute_values")
        .iter()
        .map(|r| text(r, "attribute_value").to_string())
        .collect();
    let removed: BTreeSet<&str> = previous_values(before)
        .into_values()
        .filter(|v| !values.iter().any(|current| current == v))
        .collect();
    for row in variant_attribute_rows(ctx, &attribute)? {
        let value = cstr(row.get("attribute_value"));
        let item = cstr(row.get("parent"));
        if flag(doc, "numeric_values") {
            validate_is_incremental(doc, &attribute, &value, &item)?;
        } else if removed.contains(value.as_str()) {
            validate_item_attribute_value(ctx, &values, &attribute, &value, &item, false)?;
        }
    }
    Ok(())
}

/// `ItemAttribute.on_update`.
fn on_item_attribute_update(ctx: &mut Ctx<'_>, _doctype: &str, row: &mut Row) -> Result<()> {
    let attribute: ItemAttribute = document::from_row(row.clone())?;
    let before = match document::previous(ctx, &attribute)? {
        Some(previous) => Some(Value::Object(document::to_row(&previous)?)),
        None => None,
    };
    let doc = Value::Object(row.clone());
    update_variant_attribute_values(ctx, &doc, before.as_ref())?;
    update_variant_item_codes_for_abbr_renames(ctx, &doc, before.as_ref())?;
    validate_existing_items(ctx, &doc, before.as_ref())
}

/// Mendaftarkan endpoint varian dan hook Item Attribute bila Item dilayani Rust.
pub fn register(reg: &mut Registry) -> &mut Registry {
    if reg.resource("Item").is_none() {
        return reg;
    }
    reg.whitelist(GET_VARIANT, Method::new(get_variant).methods(&["POST"]));
    reg.whitelist(CREATE_VARIANT, Method::new(create_variant));
    reg.whitelist(
        ENQUEUE_MULTIPLE_VARIANT_CREATION,
        Method::new(enqueue_multiple_variant_creation).methods(&["POST"]),
    );
    reg.whitelist(
        CREATE_VARIANT_DOC_FOR_QUICK_ENTRY,
        Method::new(create_variant_doc_for_quick_entry),
    );
    reg.job(CREATE_MULTIPLE_VARIANTS_JOB, create_multiple_variants_job);
    reg.doc_event("Item Attribute", DocEvent::OnUpdate, on_item_attribute_update);
    reg
}
