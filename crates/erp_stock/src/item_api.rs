//! Endpoint `erpnext.stock.get_item_details` (STK-09-046): pembungkus fungsi mesin transaksi dengan cek izin
//! seperti Python.
//!
//! Belum: `get_pos_profile`, `apply_price_list`, `get_batch_based_item_price`, `calculate_service_end_date`,
//! `get_default_bom`, `get_blanket_order_details`.

use std::collections::BTreeMap;

use erp_transactions::get_item_details as engine;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Map, Value, json};
use frappe_core::method::Method;
use frappe_core::num::cint;
use frappe_core::permissions::{self, Perm};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Registry, Result};

use crate::reports::{flag, number, text};

/// Argumen endpoint `get_item_details`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct ItemDetailArgs {
    #[serde(default, alias = "args")]
    ctx: Value,
    #[serde(default)]
    doc: Value,
    #[serde(default)]
    overwrite_warehouse: Value,
    #[serde(default)]
    item_code: String,
    #[serde(default)]
    warehouse: String,
    #[serde(default)]
    company: String,
    #[serde(default)]
    include_child_warehouses: Value,
    #[serde(default)]
    batch_no: String,
    #[serde(default)]
    uom: String,
    #[serde(default)]
    throw_if_missing: Value,
    #[serde(default)]
    tax_template: String,
    #[serde(default)]
    tax_category: String,
    #[serde(default)]
    item_codes: Value,
    #[serde(default)]
    item_rates: Value,
    #[serde(default)]
    item_tax_templates: Value,
    #[serde(default)]
    serial_nos: Value,
}

fn parsed(value: &Value) -> Value {
    match value {
        Value::String(text) => serde_json::from_str(text).unwrap_or_else(|_| value.clone()),
        other => other.clone(),
    }
}

fn check(ctx: &mut Ctx<'_>, doctype: &str, ptype: Perm, name: &str) -> Result<()> {
    if ctx.flags.ignore_permissions {
        return Ok(());
    }
    if name.is_empty() {
        return permissions::check(ctx, doctype, ptype, None);
    }
    let row = store::get(ctx.store, doctype, name)?;
    permissions::check(ctx, doctype, ptype, row.as_ref())
}

/// `erpnext.require_user_permission`: hanya User Permission yang menolak.
fn user_allowed(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<()> {
    if name.is_empty() || ctx.flags.ignore_permissions {
        return Ok(());
    }
    let rules = permissions::user_permissions(ctx)?;
    match rules.get(doctype) {
        Some(rules) if !rules.is_empty() && !rules.iter().any(|r| r.doc == name) => Err(
            Error::PermissionDenied(format!("No permission for {doctype} {name}")),
        ),
        _ => Ok(()),
    }
}

fn item_value(ctx: &mut Ctx<'_>, item_code: &str) -> Result<Value> {
    let Some(mut item) = store::get(ctx.store, "Item", item_code)? else {
        return Err(Error::not_found("Item", item_code));
    };
    let taxes: Vec<Value> = if ctx.registry.has("Item Tax") {
        let mut rows = ctx
            .store
            .find("Item Tax", &[("parent", Value::from(item_code))])?;
        rows.sort_by_key(|r| r.get("idx").map_or(0, |v| cint(v, 0)));
        rows.into_iter().map(Value::Object).collect()
    } else {
        Vec::new()
    };
    item.insert("taxes".into(), Value::Array(taxes));
    Ok(Value::Object(item))
}

/// `get_item_details`.
pub fn get_item_details(ctx: &mut Ctx<'_>, args: ItemDetailArgs) -> Result<Value> {
    let inner = parsed(&args.ctx);
    let item_code = inner.get("item_code").and_then(Value::as_str).unwrap_or("");
    check(ctx, "Item", Perm::Read, item_code)?;
    let doc = parsed(&args.doc);
    let doc = doc.is_object().then_some(&doc);
    let overwrite = args.overwrite_warehouse.is_null() || cint(&args.overwrite_warehouse, 1) != 0;
    engine::get_item_details(ctx, &inner, doc, overwrite)
}

/// `get_item_tax_template`.
pub fn get_item_tax_template(ctx: &mut Ctx<'_>, args: ItemDetailArgs) -> Result<Option<String>> {
    let inner = parsed(&args.ctx);
    let item_code = inner.get("item_code").and_then(Value::as_str).unwrap_or("");
    if item_code.is_empty() {
        return Err(Error::validation(
            "Item/Item Code required to get Item Tax Template.",
        ));
    }
    check(ctx, "Item", Perm::Read, item_code)?;
    let item = item_value(ctx, item_code)?;
    let mut out = Value::Object(Map::new());
    engine::get_item_tax_template(ctx, &inner, &item, &mut out)
}

/// `get_item_tax_map`.
pub fn get_item_tax_map(ctx: &mut Ctx<'_>, args: ItemDetailArgs) -> Result<String> {
    if !args.tax_template.is_empty() {
        check(ctx, "Item Tax Template", Perm::Select, &args.tax_template)?;
    }
    let template = (!args.tax_template.is_empty()).then_some(args.tax_template.as_str());
    engine::get_item_tax_map(ctx, &parsed(&args.doc), template)
}

/// `get_item_tax_info`: template pajak per baris (`item_codes` = `[[item, nama baris], ...]`).
pub fn get_item_tax_info(ctx: &mut Ctx<'_>, args: ItemDetailArgs) -> Result<BTreeMap<String, Value>> {
    let doc = parsed(&args.doc);
    let rates = parsed(&args.item_rates);
    let templates = parsed(&args.item_tax_templates);
    let company = doc.get("company").cloned().unwrap_or(Value::Null);
    let mut out = BTreeMap::new();
    for pair in parsed(&args.item_codes).as_array().into_iter().flatten() {
        let (Some(code), Some(row_name)) = (
            pair.get(0).and_then(Value::as_str),
            pair.get(1).and_then(Value::as_str),
        ) else {
            continue;
        };
        let Some(current) = templates.get(row_name).filter(|t| !t.is_null()) else {
            continue;
        };
        if out.contains_key(row_name) {
            continue;
        }
        check(ctx, "Item", Perm::Read, code)?;
        let item = item_value(ctx, code)?;
        let inner = json!({"company": company, "tax_category": args.tax_category,
            "base_net_rate": rates.get(row_name), "item_tax_template": current});
        let mut line = Value::Object(Map::new());
        let template = engine::get_item_tax_template(ctx, &inner, &item, &mut line)?;
        if let Some(name) = &template {
            check(ctx, "Item Tax Template", Perm::Select, name)?;
        }
        let map = engine::get_item_tax_map(ctx, &doc, template.as_deref())?;
        if let Some(line) = line.as_object_mut() {
            line.insert("item_tax_template".into(), json!(template));
            line.insert("item_tax_rate".into(), Value::from(map));
        }
        out.insert(row_name.to_string(), line);
    }
    Ok(out)
}

/// `get_conversion_factor`.
pub fn get_conversion_factor(ctx: &mut Ctx<'_>, args: ItemDetailArgs) -> Result<Value> {
    let missing = cint(&args.throw_if_missing, 0) != 0;
    let factor = engine::get_conversion_factor(ctx, &args.item_code, &args.uom, missing)?;
    Ok(json!({"conversion_factor": if factor == 0.0 { 1.0 } else { factor }}))
}

/// `get_projected_qty`.
pub fn get_projected_qty(ctx: &mut Ctx<'_>, args: ItemDetailArgs) -> Result<Value> {
    check(ctx, "Item", Perm::Read, &args.item_code)?;
    user_allowed(ctx, "Warehouse", &args.warehouse)?;
    let filters = [
        ("item_code", Value::from(args.item_code.as_str())),
        ("warehouse", Value::from(args.warehouse.as_str())),
    ];
    let qty = ctx
        .store
        .find("Bin", &filters)?
        .first()
        .map(|b: &Row| number(b, "projected_qty"));
    Ok(json!({"projected_qty": qty.map(|q| q.to_string().parse::<f64>().unwrap_or(0.0))}))
}

/// `get_bin_details`.
pub fn get_bin_details(ctx: &mut Ctx<'_>, args: ItemDetailArgs) -> Result<Value> {
    check(ctx, "Item", Perm::Select, "")?;
    user_allowed(ctx, "Warehouse", &args.warehouse)?;
    let warehouse = Some(args.warehouse.as_str()).filter(|w| !w.is_empty());
    let company = Some(args.company.as_str()).filter(|c| !c.is_empty());
    let children = cint(&args.include_child_warehouses, 0) != 0;
    engine::get_bin_details(ctx, &args.item_code, warehouse, company, children)
}

/// `get_batch_qty`.
pub fn get_batch_qty(ctx: &mut Ctx<'_>, args: ItemDetailArgs) -> Result<Value> {
    user_allowed(ctx, "Warehouse", &args.warehouse)?;
    if args.batch_no.is_empty() {
        return Ok(Value::Null);
    }
    let batch = store::get(ctx.store, "Batch", &args.batch_no)?.unwrap_or_default();
    if flag(&batch, "disabled") {
        return Ok(json!({"actual_batch_qty": 0.0}));
    }
    let now = ctx.now();
    let item = if args.item_code.is_empty() {
        text(&batch, "item").to_string()
    } else {
        args.item_code.clone()
    };
    let qty = erp_stock_core::bundle::available_batches(ctx, &item, &args.warehouse, now)?
        .into_iter()
        .find(|(name, _)| *name == args.batch_no)
        .map_or(0.0, |(_, qty)| qty);
    Ok(json!({"actual_batch_qty": qty}))
}

/// `get_valuation_rate`.
pub fn get_valuation_rate(ctx: &mut Ctx<'_>, args: ItemDetailArgs) -> Result<f64> {
    check(ctx, "Item", Perm::Read, &args.item_code)?;
    check(ctx, "Company", Perm::Select, &args.company)?;
    user_allowed(ctx, "Warehouse", &args.warehouse)?;
    let warehouse = Some(args.warehouse.as_str()).filter(|w| !w.is_empty());
    engine::get_valuation_rate(ctx, &args.item_code, &args.company, warehouse)
}

/// `get_serial_no`: Python hanya mengembalikan nomor seri yang diberikan.
pub fn get_serial_no(_ctx: &mut Ctx<'_>, args: ItemDetailArgs) -> Result<Value> {
    Ok(match parsed(&args.serial_nos) {
        Value::Array(serials) => Value::Array(serials),
        _ => json!([]),
    })
}

/// Mendaftarkan endpoint di berkas ini.
pub fn register(reg: &mut Registry) -> &mut Registry {
    macro_rules! endpoint {
        ($($path:literal => $function:ident),+ $(,)?) => {
            $(reg.whitelist(concat!("erpnext.stock.get_item_details.", $path), Method::new($function));)+
        };
    }
    endpoint!(
        "get_item_details" => get_item_details,
        "get_item_tax_template" => get_item_tax_template,
        "get_item_tax_map" => get_item_tax_map,
        "get_item_tax_info" => get_item_tax_info,
        "get_conversion_factor" => get_conversion_factor,
        "get_projected_qty" => get_projected_qty,
        "get_bin_details" => get_bin_details,
        "get_batch_qty" => get_batch_qty,
        "get_valuation_rate" => get_valuation_rate,
        "get_serial_no" => get_serial_no,
    );
    reg
}
