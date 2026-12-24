//! Endpoint `pricing_rule.py`: hitung dan lepas Pricing Rule dari baris dokumen. Mesin harganya ada di
//! `erp_transactions::pricing_rule`; di sini hanya cek konteks dan permission.
//!
//! Belum: validasi price list pada konteks dan pembatasan Company Restriction.

use std::collections::BTreeSet;

use erp_transactions::pricing_rule::{apply_pricing_rule, reset_pricing_rule_details};
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::method::Method;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Registry, Result, permissions};

use crate::common::{float, object_arg, require, row_of, text, throw};

/// Dokumen yang boleh meminta harga.
const TRANSACTIONS: [&str; 13] = [
    "Quotation",
    "Sales Order",
    "Delivery Note",
    "Sales Invoice",
    "POS Invoice",
    "Supplier Quotation",
    "Purchase Order",
    "Purchase Receipt",
    "Purchase Invoice",
    "Material Request",
    "BOM",
    "Request for Quotation",
    "Opportunity",
];

/// `validate_pricing_context`.
fn check_context(ctx: &mut Ctx<'_>, doctype: &str, name: &str, args: &Row) -> Result<()> {
    if !TRANSACTIONS.contains(&doctype) {
        return throw("Invalid doctype");
    }
    let name = if row_of(ctx, doctype, name)?.is_empty() {
        ""
    } else {
        name
    };
    require(ctx, doctype, Perm::Read, name)?;
    for (party_type, field) in [("Customer", "customer"), ("Supplier", "supplier")] {
        let party = text(args, field);
        if !party.is_empty() && !row_of(ctx, party_type, party)?.is_empty() {
            require(ctx, party_type, Perm::Read, party)?;
        }
    }
    Ok(())
}

fn parsed(value: Option<&Value>) -> Result<Value> {
    Ok(match value {
        Some(Value::String(text)) if !text.is_empty() => serde_json::from_str(text)?,
        Some(other) => other.clone(),
        None => Value::Null,
    })
}

fn apply(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let context = object_arg(args, "args")?;
    let doc = parsed(args.get("doc"))?;
    check_context(ctx, text(&context, "doctype"), text(&context, "name"), &context)?;
    let context = Value::Object(context.into_iter().collect());
    let doc = (!doc.is_null()).then_some(&doc);
    Ok(Value::from(apply_pricing_rule(ctx, &context, doc)?))
}

/// `remove_pricing_rule_for_item` untuk satu baris.
fn reset(ctx: &mut Ctx<'_>, rules: &str, row: &mut Value, item_code: Option<&str>, rate: f64) -> Result<()> {
    reset_pricing_rule_details(ctx, rules, row, item_code, rate)
}

fn remove_one(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let mut details = Value::Object(object_arg(args, "item_details")?.into_iter().collect());
    let field = |key: &str| details.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let (doctype, name) = (field("parenttype"), field("parent"));
    check_context(ctx, &doctype, &name, &Row::new())?;
    let rate = args.get("rate").map_or(0.0, |v| float(frappe_core::num::flt(v)));
    let item = Some(text(args, "item_code")).filter(|v| !v.is_empty());
    reset(ctx, text(args, "pricing_rules"), &mut details, item, rate)?;
    Ok(details)
}

fn remove_all(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let items = parsed(args.get("item_list"))?;
    let Some(items) = items.as_array() else {
        return Ok(Value::from(Vec::<Value>::new()));
    };
    let mut out = Vec::new();
    for item in items {
        let field = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        check_context(ctx, &field("parenttype"), &field("parent"), &Row::new())?;
        let rules = field("pricing_rules");
        if rules.is_empty() {
            continue;
        }
        let rate = item
            .get("price_list_rate")
            .map_or(0.0, |v| float(frappe_core::num::flt(v)));
        let code = field("item_code");
        let mut details = item.clone();
        reset(
            ctx,
            &rules,
            &mut details,
            Some(code.as_str()).filter(|c| !c.is_empty()),
            rate,
        )?;
        out.push(details);
    }
    Ok(Value::from(out))
}

/// `get_item_uoms`: UOM item yang dicakup Pricing Rule.
fn item_uoms(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let filters = object_arg(args, "filters")?;
    let field = match text(&filters, "apply_on") {
        "Item Code" => "name",
        "Item Group" => "item_group",
        "Brand" => "brand",
        _ => return throw("Invalid Apply On"),
    };
    let wanted = [(field, Value::from(text(&filters, "value")))];
    let search = text(args, "txt").to_lowercase();
    let mut uoms = BTreeSet::new();
    for item in permissions::get_list(ctx, "Item", &wanted)? {
        let child = [
            ("parent", Value::from(text(&item, "name"))),
            ("parenttype", Value::from("Item")),
        ];
        for row in ctx.store.find("UOM Conversion Detail", &child)? {
            let uom = text(&row, "uom");
            if uom.to_lowercase().starts_with(&search) {
                uoms.insert(uom.to_string());
            }
        }
    }
    Ok(Value::from(
        uoms.into_iter().map(|u| Value::from(vec![u])).collect::<Vec<_>>(),
    ))
}

pub fn register(reg: &mut Registry) {
    let path = |name: &str| format!("erpnext.accounts.doctype.pricing_rule.pricing_rule.{name}");
    reg.whitelist(
        &path("apply_pricing_rule"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| apply(ctx, &args)),
    );
    reg.whitelist(
        &path("remove_pricing_rule_for_item"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| remove_one(ctx, &args)),
    );
    reg.whitelist(
        &path("remove_pricing_rules"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| remove_all(ctx, &args)),
    );
    reg.whitelist(
        &path("get_item_uoms"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| item_uoms(ctx, &args)),
    );
}
