//! Promotional Scheme (`erpnext/accounts/doctype/promotional_scheme/promotional_scheme.py`): validasi slab dan
//! pembentukan Pricing Rule dari slab diskon.
//!
//! DocType Pricing Rule belum punya controller Rust, jadi penyimpanannya milik pemilik CRUD: [`on_update`]
//! mengembalikan aturan yang harus dihapus, dinonaktifkan, dan disimpan ([`SchemeChanges`]).

use frappe_core::document::DocEvent;
use frappe_core::mapper::new_row;
use frappe_core::meta::serde_json::{Map, Value};
use frappe_core::query::{Filter, ListQuery, get_all};
use frappe_core::{Ctx, Error, Registry, Result, Row};

use crate::value::{document, flag, float, int, put, record, rows, set, text, throw};

const DOCTYPE: &str = "Promotional Scheme";
/// Jenis kesalahan Python `TransactionExists`.
pub const TRANSACTION_EXISTS_ERROR: &str = "TransactionExists";

const PRICING_RULE_FIELDS: [&str; 22] = [
    "apply_on",
    "mixed_conditions",
    "is_cumulative",
    "other_item_code",
    "other_item_group",
    "apply_rule_on_other",
    "other_brand",
    "selling",
    "buying",
    "applicable_for",
    "valid_from",
    "valid_upto",
    "customer",
    "customer_group",
    "territory",
    "sales_partner",
    "campaign",
    "supplier",
    "supplier_group",
    "company",
    "currency",
    "apply_multiple_pricing_rules",
];

const OTHER_FIELDS: [&str; 8] = [
    "min_qty",
    "max_qty",
    "min_amount",
    "max_amount",
    "priority",
    "warehouse",
    "threshold_percentage",
    "rule_description",
];

const PRICE_DISCOUNT_FIELDS: [&str; 9] = [
    "rate_or_discount",
    "apply_discount_on",
    "apply_discount_on_rate",
    "rate",
    "discount_amount",
    "discount_percentage",
    "validate_applied_rule",
    "apply_multiple_pricing_rules",
    "for_price_list",
];

const PRODUCT_DISCOUNT_FIELDS: [&str; 10] = [
    "free_item",
    "free_qty",
    "free_item_uom",
    "free_item_rate",
    "same_item",
    "is_recursive",
    "recurse_for",
    "apply_recursion_over",
    "apply_multiple_pricing_rules",
    "round_free_qty",
];

/// Perubahan Pricing Rule akibat menyimpan skema.
#[derive(Debug, Clone, Default)]
pub struct SchemeChanges {
    /// Aturan yang dihapus (slab atau nilai `applicable_for` yang tidak ada lagi).
    pub delete: Vec<String>,
    /// Aturan yang sudah dipakai transaksi sehingga hanya dinonaktifkan.
    pub disable: Vec<String>,
    /// Aturan yang disisipkan (tanpa `name`) atau diperbarui (dengan `name`).
    pub save: Vec<Value>,
}

/// `frappe.scrub`.
fn scrub(label: &str) -> String {
    label.to_lowercase().replace([' ', '-'], "_")
}

fn strings(values: &[String]) -> Value {
    Value::Array(values.iter().map(|v| Value::from(v.as_str())).collect())
}

/// Slab harga lalu produk, beserta nama tabelnya.
fn slabs(doc: &Value) -> impl Iterator<Item = (&'static str, &Value)> {
    ["price_discount_slabs", "product_discount_slabs"]
        .into_iter()
        .flat_map(|t| rows(doc, t).iter().map(move |r| (t, r)))
}

fn table_label(table: &str) -> &'static str {
    if table == "price_discount_slabs" {
        "Price Discount Slabs"
    } else {
        "Product Discount Slabs"
    }
}

/// `are_ranges_overlapping`: batas atas 0 berarti tanpa batas.
fn ranges_overlap(min: f64, max: f64, other_min: f64, other_max: f64) -> bool {
    let bound = |v: f64| if v == 0.0 { f64::INFINITY } else { v };
    min.max(other_min) <= bound(max).min(bound(other_max))
}

/// `are_warehouses_distinct`: kedua gudang terpisah di pohon.
fn warehouses_distinct(ctx: &mut Ctx<'_>, first: &str, second: &str) -> Result<bool> {
    if first.is_empty() || second.is_empty() || first == second {
        return Ok(false);
    }
    let mut range = |name: &str| -> Result<(i64, i64)> {
        Ok(record(ctx, "Warehouse", name)?.map_or((0, 0), |w| (int(&w, "lft"), int(&w, "rgt"))))
    };
    let (lft, rgt) = range(first)?;
    let (other_lft, other_rgt) = range(second)?;
    Ok(rgt < other_lft || other_rgt < lft)
}

/// `are_price_lists_distinct`.
fn price_lists_distinct(slab: &Value, other: &Value) -> bool {
    let (first, second) = (text(slab, "for_price_list"), text(other, "for_price_list"));
    if first == second {
        return false;
    }
    if !first.is_empty() && !second.is_empty() {
        return true;
    }
    [slab, other]
        .into_iter()
        .all(|d| set(d, "rate_or_discount").unwrap_or("Discount Percentage") == "Discount Percentage")
}

/// `are_slabs_conflicting`: dua slab bisa berlaku untuk qty dan amount yang sama.
pub fn are_slabs_conflicting(ctx: &mut Ctx<'_>, slab: &Value, other: &Value) -> Result<bool> {
    if int(slab, "priority") != int(other, "priority")
        || (flag(slab, "apply_multiple_pricing_rules") && flag(other, "apply_multiple_pricing_rules"))
        || warehouses_distinct(ctx, text(slab, "warehouse"), text(other, "warehouse"))?
        || price_lists_distinct(slab, other)
    {
        return Ok(false);
    }
    let range = |a: &str, b: &str| (float(slab, a), float(slab, b), float(other, a), float(other, b));
    let (min, max, other_min, other_max) = range("min_qty", "max_qty");
    if !ranges_overlap(min, max, other_min, other_max) {
        return Ok(false);
    }
    let (min, max, other_min, other_max) = range("min_amount", "max_amount");
    Ok(ranges_overlap(min, max, other_min, other_max))
}

fn validate_overlapping_slabs(ctx: &mut Ctx<'_>, doc: &Value) -> Result<()> {
    if flag(doc, "disable") || text(doc, "apply_on") == "Transaction" {
        return Ok(());
    }
    let active: Vec<(&str, &Value)> = slabs(doc).filter(|(_, d)| !flag(d, "disable")).collect();
    for (at, (table, slab)) in active.iter().enumerate() {
        for (other_table, other) in &active[at + 1..] {
            if are_slabs_conflicting(ctx, slab, other)? {
                return throw(format!(
                    "Row {} in {} and row {} in {} apply to the same quantity and amount. Change the ranges, set a different Priority, or enable Apply Multiple Pricing Rules on both rows.",
                    int(slab, "idx"),
                    table_label(table),
                    int(other, "idx"),
                    table_label(other_table),
                ));
            }
        }
    }
    Ok(())
}

/// Nilai tabel `applicable_for` (mis. daftar customer).
fn applicable_values(doc: &Value) -> Vec<String> {
    let field = scrub(text(doc, "applicable_for"));
    rows(doc, &field)
        .iter()
        .filter_map(|r| set(r, &field).map(str::to_string))
        .collect()
}

fn scheme_rules(ctx: &mut Ctx<'_>, scheme: &str, fields: &[&str]) -> Result<Vec<Value>> {
    if !ctx.registry.has("Pricing Rule") || scheme.is_empty() {
        return Ok(Vec::new());
    }
    let query = ListQuery::filtered(vec![Filter::eq("promotional_scheme", scheme)])
        .fields(fields)
        .order_by("creation asc");
    Ok(get_all(ctx, "Pricing Rule", &query)?
        .into_iter()
        .map(Value::Object)
        .collect())
}

/// `get_invalid_pricing_rules`: aturan yang `applicable_for`-nya tidak lagi sesuai skema.
pub fn invalid_pricing_rules(ctx: &mut Ctx<'_>, doc: &Value) -> Result<Vec<String>> {
    let applicable = text(doc, "applicable_for");
    let field = scrub(applicable);
    let mut fields = vec!["name", "applicable_for"];
    if !applicable.is_empty() {
        fields.push(&field);
    }
    let allowed = applicable_values(doc);
    Ok(scheme_rules(ctx, text(doc, "name"), &fields)?
        .iter()
        .filter(|rule| {
            let rule_applicable = text(rule, "applicable_for");
            if applicable.is_empty() {
                !rule_applicable.is_empty()
            } else {
                rule_applicable != applicable || !allowed.iter().any(|v| v == text(rule, &field))
            }
        })
        .map(|rule| text(rule, "name").to_string())
        .collect())
}

/// `validate_pricing_rules`: aturan tidak sesuai dihapus, kecuali sudah dipakai transaksi (kesalahan).
fn removable_invalid_rules(ctx: &mut Ctx<'_>, doc: &Value) -> Result<Vec<String>> {
    let invalid = invalid_pricing_rules(ctx, doc)?;
    if invalid.is_empty() || !ctx.registry.has("Pricing Rule Detail") {
        return Ok(invalid);
    }
    let query = ListQuery::filtered(vec![
        Filter::new("pricing_rule", "in", strings(&invalid)),
        Filter::new("docstatus", "<", 2),
    ])
    .fields(&["name"])
    .limit(1);
    if !get_all(ctx, "Pricing Rule Detail", &query)?.is_empty() {
        let name = text(doc, "name");
        return Err(Error::validation_kind(
            TRANSACTION_EXISTS_ERROR,
            format!(
                "You can't change the Applicable For because transactions are present against the Promotional Scheme {name}. Kindly disable this Promotional Scheme and create new for new Applicable For."
            ),
        ));
    }
    Ok(invalid)
}

/// `validate`.
pub fn validate(ctx: &mut Ctx<'_>, doc: &Value) -> Result<()> {
    if !flag(doc, "selling") && !flag(doc, "buying") {
        return throw("Either 'Selling' or 'Buying' must be selected");
    }
    if slabs(doc).next().is_none() {
        return throw("Price or product discount slabs are required");
    }
    let applicable = text(doc, "applicable_for");
    if !applicable.is_empty() && rows(doc, &scrub(applicable)).is_empty() {
        return throw(format!("The field {applicable} is required"));
    }
    validate_overlapping_slabs(ctx, doc)?;
    removable_invalid_rules(ctx, doc)?;
    if flag(doc, "mixed_conditions")
        && rows(doc, "product_discount_slabs")
            .iter()
            .any(|s| flag(s, "is_recursive"))
    {
        return throw("Recursive Discounts with Mixed condition is not supported by the system");
    }
    Ok(())
}

/// Pricing Rule yang dirujuk dokumen lain (`get_linked_pricing_rules`).
fn linked_rules(ctx: &mut Ctx<'_>, rules: &[String]) -> Result<Vec<String>> {
    let links: Vec<(String, String, bool)> = ctx
        .registry
        .doctypes()
        .flat_map(|dt| {
            dt.fields
                .iter()
                .filter(|f| f.options.as_deref() == Some("Pricing Rule") && f.fieldtype.as_str() == "Link")
                .map(|f| (dt.name.clone(), f.fieldname.clone(), dt.issingle))
        })
        .collect();
    let mut linked = Vec::new();
    for (doctype, field, single) in links {
        if single {
            let stored = ctx.store.singles(&doctype)?;
            linked.extend(stored.get(&field).and_then(Value::as_str).map(str::to_string));
            continue;
        }
        let query = ListQuery::filtered(vec![Filter::new(&field, "in", strings(rules))]).fields(&[&field]);
        linked.extend(
            get_all(ctx, &doctype, &query)?
                .iter()
                .filter_map(|r| r.get(&field).and_then(Value::as_str))
                .map(str::to_string),
        );
    }
    Ok(linked)
}

/// Nilai field skema yang disalin ke setiap aturan (`get_args_for_pricing_rule`).
fn base_args(doc: &Value) -> Map<String, Value> {
    let applicable = scrub(text(doc, "applicable_for"));
    let mut args = Map::new();
    args.insert("promotional_scheme".into(), Value::from(text(doc, "name")));
    for field in PRICING_RULE_FIELDS {
        if field == applicable {
            args.insert(field.into(), strings(&applicable_values(doc)));
        } else {
            args.insert(field.into(), doc.get(field).cloned().unwrap_or(Value::Null));
        }
    }
    args
}

/// `set_args`: isi aturan `rule` dari skema dan slab.
fn set_args(doc: &Value, rule: &mut Value, args: Map<String, Value>, table: &str, slab: &Value) {
    for (field, value) in args {
        put(rule, &field, value);
    }
    let discount: &[&str] = if table == "price_discount_slabs" {
        &PRICE_DISCOUNT_FIELDS
    } else {
        &PRODUCT_DISCOUNT_FIELDS
    };
    for field in OTHER_FIELDS.iter().chain(discount) {
        let target = match *field {
            "min_amount" => "min_amt",
            "max_amount" => "max_amt",
            other => other,
        };
        put(rule, target, slab.get(*field).cloned().unwrap_or(Value::Null));
    }
    put(rule, "promotional_scheme_id", text(slab, "name"));
    put(rule, "promotional_scheme", text(doc, "name"));
    let disable = if flag(slab, "disable") {
        flag(slab, "disable")
    } else {
        flag(doc, "disable")
    };
    put(rule, "disable", i64::from(disable));
    let product = table != "price_discount_slabs";
    put(
        rule,
        "price_or_product_discount",
        if product { "Product" } else { "Price" },
    );

    let apply_on = scrub(text(doc, "apply_on"));
    for field in ["items", "item_groups", "brands"] {
        let values = rows(doc, field);
        if values.is_empty() {
            continue;
        }
        let children = values
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let mut child = Map::new();
                child.insert("idx".into(), Value::from(i + 1));
                child.insert(apply_on.clone(), d.get(&apply_on).cloned().unwrap_or(Value::Null));
                child.insert("uom".into(), d.get("uom").cloned().unwrap_or(Value::Null));
                Value::Object(child)
            })
            .collect();
        put(rule, field, Value::Array(children));
    }
}

/// Nama aturan yang sudah ada untuk slab (dan nilai `applicable_for`).
fn existing_rule(ctx: &mut Ctx<'_>, slab: &str, applicable: Option<(&str, &str)>) -> Result<Option<String>> {
    let mut filters = vec![Filter::eq("promotional_scheme_id", slab)];
    if let Some((field, value)) = applicable {
        filters.push(Filter::eq(field, value));
    }
    let query = ListQuery::filtered(filters).fields(&["name"]).limit(1);
    Ok(get_all(ctx, "Pricing Rule", &query)?
        .first()
        .and_then(|r| r.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string))
}

/// `get_pricing_rules`: satu aturan per slab, atau per slab dan nilai `applicable_for`.
pub fn pricing_rules(ctx: &mut Ctx<'_>, doc: &Value) -> Result<Vec<Value>> {
    let applicable = scrub(text(doc, "applicable_for"));
    let known: Vec<String> = {
        let found = scheme_rules(
            ctx,
            text(doc, "name"),
            &["promotional_scheme_id", "applicable_for"],
        )?;
        found
            .iter()
            .filter(|r| text(r, "applicable_for") == text(doc, "applicable_for"))
            .map(|r| text(r, "promotional_scheme_id").to_string())
            .collect()
    };
    let values: Vec<String> = if applicable.is_empty() {
        Vec::new()
    } else {
        applicable_values(doc)
    };
    let mut result = Vec::new();
    let all: Vec<(&str, Value)> = slabs(doc).map(|(t, s)| (t, s.clone())).collect();
    for (table, slab) in all {
        let slab_name = text(&slab, "name").to_string();
        let targets: Vec<Option<&str>> = if values.is_empty() {
            vec![None]
        } else {
            values.iter().map(|v| Some(v.as_str())).collect()
        };
        for value in targets {
            let name = if known.contains(&slab_name) {
                existing_rule(ctx, &slab_name, value.map(|v| (applicable.as_str(), v)))?
            } else {
                None
            };
            let mut rule = match name {
                Some(name) => document(ctx, "Pricing Rule", &name)?
                    .ok_or_else(|| Error::not_found("Pricing Rule", &name))?,
                None => Value::Object(new_row(ctx, "Pricing Rule")?),
            };
            let mut args = base_args(doc);
            if let Some(value) = value {
                args.insert(applicable.clone(), Value::from(value));
            }
            put(&mut rule, "title", text(doc, "name"));
            set_args(doc, &mut rule, args, table, &slab);
            result.push(rule);
        }
    }
    Ok(result)
}

/// `on_update`: perubahan Pricing Rule setelah skema disimpan.
pub fn on_update(ctx: &mut Ctx<'_>, doc: &Value) -> Result<SchemeChanges> {
    validate(ctx, doc)?;
    let mut changes = SchemeChanges {
        delete: removable_invalid_rules(ctx, doc)?,
        ..SchemeChanges::default()
    };
    // Aturan milik slab yang dihapus.
    let slab_names: Vec<String> = slabs(doc).map(|(_, s)| text(s, "name").to_string()).collect();
    let orphans: Vec<(String, bool)> = scheme_rules(
        ctx,
        text(doc, "name"),
        &["name", "promotional_scheme_id", "disable"],
    )?
    .iter()
    .filter(|r| !slab_names.iter().any(|s| s == text(r, "promotional_scheme_id")))
    .map(|r| (text(r, "name").to_string(), flag(r, "disable")))
    .collect();
    if !orphans.is_empty() {
        let names: Vec<String> = orphans.iter().map(|(n, _)| n.clone()).collect();
        let linked = linked_rules(ctx, &names)?;
        for (name, disabled) in orphans {
            if !linked.contains(&name) {
                if !changes.delete.contains(&name) {
                    changes.delete.push(name);
                }
            } else if !disabled {
                changes.disable.push(name);
            }
        }
    }
    changes.save = pricing_rules(ctx, doc)?;
    // Aturan yang akan dihapus tidak diperbarui.
    changes
        .save
        .retain(|r| set(r, "name").is_none_or(|n| !changes.delete.iter().any(|d| d == n)));
    Ok(changes)
}

/// `on_trash`: semua aturan skema.
pub fn on_trash(ctx: &mut Ctx<'_>, scheme: &str) -> Result<Vec<String>> {
    Ok(scheme_rules(ctx, scheme, &["name"])?
        .iter()
        .map(|r| text(r, "name").to_string())
        .collect())
}

fn validate_event(ctx: &mut Ctx<'_>, _doctype: &str, row: &mut Row) -> Result<()> {
    let doc = Value::Object(std::mem::take(row));
    let result = validate(ctx, &doc);
    if let Value::Object(doc) = doc {
        *row = doc;
    }
    result
}

/// Daftarkan validasi skema; berjalan bila Rust memiliki CRUD Promotional Scheme.
pub fn register(reg: &mut Registry) -> &mut Registry {
    if reg.has(DOCTYPE) {
        reg.doc_event(DOCTYPE, DocEvent::Validate, validate_event);
    }
    reg
}
