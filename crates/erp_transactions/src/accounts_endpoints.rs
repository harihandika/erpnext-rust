//! Endpoint `erpnext/controllers/accounts_controller.py` (TRX-09-001): `apply_shipping_rule` (dengan
//! `ShippingRule.apply`), `set_advances`, `get_missing_company_details`, dan
//! `update_company_master_and_address`.
//!
//! Belum: `skipped_print_details` di user settings (Frappe Rust belum menyimpannya), sehingga logo/website kosong
//! selalu ditanyakan.

use frappe_core::doctypes::Address;
use frappe_core::meta::FieldType;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{Map, Value, json};
use frappe_core::method::{DocMethod, Method};
use frappe_core::permissions::{self, Perm};
use frappe_core::query::{Filter, ListQuery, get_all};
use frappe_core::{Ctx, Error, Registry, Result, Row, document, store, template};

use crate::advances::set_advances;
use crate::apply::calculate_value;
use crate::value::{
    append, document as load, flag, float, precision, put, record, round, rows, rows_mut, set, text, throw,
};

/// Path `get_missing_company_details`.
pub const GET_MISSING_COMPANY_DETAILS: &str =
    "erpnext.controllers.accounts_controller.get_missing_company_details";
/// Path `update_company_master_and_address`.
pub const UPDATE_COMPANY_MASTER_AND_ADDRESS: &str =
    "erpnext.controllers.accounts_controller.update_company_master_and_address";

/// DocType invoice yang punya tabel uang muka.
const ADVANCE_DOCTYPES: [&str; 3] = ["Sales Invoice", "Purchase Invoice", "POS Invoice"];
/// DocType yang punya `shipping_rule`.
const SHIPPING_DOCTYPES: [&str; 8] = [
    "Quotation",
    "Sales Order",
    "Delivery Note",
    "Sales Invoice",
    "Supplier Quotation",
    "Purchase Order",
    "Purchase Receipt",
    "Purchase Invoice",
];

/// Templat alamat bawaan Frappe (`Address Template` default).
const DEFAULT_ADDRESS_TEMPLATE: &str = "{{ address_line1 }}<br>\n\
{% if address_line2 %}{{ address_line2 }}<br>{% endif -%}\n\
{{ city }}<br>\n\
{% if state %}{{ state }}<br>{% endif -%}\n\
{% if pincode %}PIN: {{ pincode }}<br>{% endif -%}\n\
{{ country }}<br>\n\
{% if phone %}Phone: {{ phone }}<br>{% endif -%}\n\
{% if fax %}Fax: {{ fax }}<br>{% endif -%}\n\
{% if email_id %}Email: {{ email_id }}<br>{% endif -%}";

/// `get_address_display`: alamat dirender dengan Address Template negaranya atau default.
pub fn get_address_display(ctx: &mut Ctx<'_>, address: &str) -> Result<String> {
    let Some(row) = store::get(ctx.store, "Address", address)? else {
        return Ok(String::new());
    };
    let mut source = None;
    if ctx.registry.has("Address Template") {
        let country = row.get("country").and_then(Value::as_str).unwrap_or_default();
        let found = ctx
            .store
            .find("Address Template", &[("country", Value::from(country))])?;
        let found = if found.is_empty() {
            ctx.store
                .find("Address Template", &[("is_default", Value::from(1))])?
        } else {
            found
        };
        source = found
            .first()
            .and_then(|t| t.get("template"))
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(str::to_string);
    }
    template::render(ctx, source.as_deref().unwrap_or(DEFAULT_ADDRESS_TEMPLATE), &row)
}

fn company_currency(ctx: &mut Ctx<'_>, company: &str) -> Result<String> {
    Ok(record(ctx, "Company", company)?
        .map(|c| text(&c, "default_currency").to_string())
        .unwrap_or_default())
}

/// `get_shipping_address`: alamat dari field Link `shipping_address_name` atau `shipping_address`.
fn shipping_address(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<Option<Value>> {
    for field in ["shipping_address_name", "shipping_address"] {
        let link = ctx
            .doctype(doctype)?
            .field(field)
            .is_some_and(|f| f.fieldtype == FieldType::Link);
        if link && set(doc, field).is_some() {
            return record(ctx, "Address", text(doc, field));
        }
    }
    Ok(None)
}

/// `ShippingRule.validate_countries`.
fn validate_countries(rule: &Value, address: &Value) -> Result<()> {
    let countries = rows(rule, "countries");
    if countries.is_empty() {
        return Ok(());
    }
    let country = text(address, "country");
    if country.is_empty() {
        return throw("Shipping Address does not have country, which is required for this Shipping Rule");
    }
    if !countries.iter().any(|c| text(c, "country") == country) {
        return throw(format!(
            "Shipping rule not applicable for country {country} in Shipping Address"
        ));
    }
    Ok(())
}

/// `get_net_total`: total bersih sebelum diskon Grand Total, yang bergantung pada ongkos kirim.
fn net_total(ctx: &Ctx<'_>, doctype: &str, doc: &Value) -> f64 {
    if text(doc, "apply_discount_on") != "Grand Total"
        || float(doc, "discount_amount") == 0.0
        || flag(doc, "is_cash_or_non_trade_discount")
    {
        return float(doc, "base_net_total");
    }
    let item_doctype = format!("{doctype} Item");
    let digits = precision(ctx, &item_doctype, "base_net_amount");
    let rate = float(doc, "conversion_rate");
    let total: f64 = rows(doc, "items")
        .iter()
        .filter(|i| !flag(i, "is_alternative"))
        .map(|i| {
            let amount = (float(i, "net_amount") + float(i, "distributed_discount_amount")) * rate;
            round(ctx, amount, digits)
        })
        .sum();
    round(ctx, total, precision(ctx, doctype, "base_net_total"))
}

/// `get_stock_items() or get_asset_items()`.
fn has_stock_or_asset_items(ctx: &mut Ctx<'_>, doc: &Value) -> Result<bool> {
    for item in rows(doc, "items") {
        if let Some(row) = record(ctx, "Item", text(item, "item_code"))? {
            if flag(&row, "is_stock_item") || flag(&row, "is_fixed_asset") {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn set_by_rule(tax: &Value) -> bool {
    flag(tax, "set_by_shipping_rule")
}

/// `ShippingRule.apply`: hitung ongkos kirim dan tulis sebagai baris pajak.
pub fn apply_rule(ctx: &mut Ctx<'_>, rule_name: &str, doctype: &str, doc: &mut Value) -> Result<()> {
    let Some(rule) = load(ctx, "Shipping Rule", rule_name)? else {
        return Err(Error::not_found("Shipping Rule", rule_name));
    };
    if let Some(address) = shipping_address(ctx, doctype, doc)? {
        validate_countries(&rule, &address)?;
    }
    let value = match text(&rule, "calculate_based_on") {
        "Net Total" => Some(net_total(ctx, doctype, doc)),
        "Net Weight" => Some(float(doc, "total_net_weight")),
        _ => None,
    };
    let mut amount = match value {
        Some(value) => rows(&rule, "conditions")
            .iter()
            .find(|c| {
                float(c, "to_value") == 0.0
                    || (float(c, "from_value") <= value && value <= float(c, "to_value"))
            })
            .map_or(0.0, |c| float(c, "shipping_amount")),
        None if text(&rule, "calculate_based_on") == "Fixed" => float(&rule, "shipping_amount"),
        None => 0.0,
    };
    let currency = company_currency(ctx, text(doc, "company"))?;
    if text(doc, "currency") != currency {
        let rate = float(doc, "conversion_rate");
        if rate == 0.0 {
            return throw("Conversion Rate is mandatory");
        }
        amount = round(ctx, amount / rate, 2);
    }

    let table = ctx
        .doctype(doctype)?
        .field("taxes")
        .and_then(|f| f.options.clone())
        .unwrap_or_default();
    let selling = text(&rule, "shipping_rule_type") == "Selling";
    let mut charge = Map::new();
    charge.insert("charge_type".into(), Value::from("Actual"));
    charge.insert("account_head".into(), Value::from(text(&rule, "account")));
    charge.insert("cost_center".into(), Value::from(text(&rule, "cost_center")));
    charge.insert("set_by_shipping_rule".into(), Value::from(1));
    if selling {
        if table != "Sales Taxes and Charges" {
            return throw("Shipping rule only applicable for Selling");
        }
    } else {
        if table != "Purchase Taxes and Charges" {
            return throw("Shipping rule only applicable for Buying");
        }
        let category = if has_stock_or_asset_items(ctx, doc)? {
            "Valuation and Total"
        } else {
            "Total"
        };
        charge.insert("category".into(), Value::from(category));
        charge.insert("add_deduct_tax".into(), Value::from("Add"));
    }
    charge.insert("doctype".into(), Value::from(table));

    // Baris terakhir dari aturan sebelumnya mengikuti aturan ini.
    let existing = rows_mut(doc, "taxes").and_then(|r| r.iter_mut().rev().find(|t| set_by_rule(t)));
    if let Some(row) = existing {
        put(row, "account_head", text(&rule, "account"));
        put(row, "description", text(&rule, "label"));
        if set(&rule, "cost_center").is_some() {
            put(row, "cost_center", text(&rule, "cost_center"));
        }
        put(row, "tax_amount", amount);
    } else {
        charge.insert("tax_amount".into(), Value::from(amount));
        charge.insert("description".into(), Value::from(text(&rule, "label")));
        append(doc, "taxes", charge);
    }
    Ok(())
}

/// `AccountsController.apply_shipping_rule`: terapkan aturan lalu hitung ulang pajak dan total.
pub fn apply_shipping_rule(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value) -> Result<()> {
    let rule = text(doc, "shipping_rule").to_string();
    if !rule.is_empty() {
        apply_rule(ctx, &rule, doctype, doc)?;
    }
    if !rule.is_empty() || rows(doc, "taxes").iter().any(set_by_rule) {
        let currency = company_currency(ctx, text(doc, "company"))?;
        calculate_value(ctx, doctype, &currency, doc)?;
    }
    Ok(())
}

/// Alamat yang tertaut ke Company: utama dulu, lalu yang paling lama.
fn company_addresses(ctx: &mut Ctx<'_>, company: &str) -> Result<Vec<Value>> {
    if !permissions::has_permission(ctx, "Address", Perm::Read, None)? {
        return Ok(Vec::new());
    }
    let query = ListQuery::filtered(vec![
        Filter::eq("link_doctype", "Company"),
        Filter::eq("link_name", company),
        Filter::eq("parenttype", "Address"),
    ])
    .fields(&["parent"]);
    let mut found = Vec::new();
    for link in get_all(ctx, "Dynamic Link", &query)? {
        let parent = link.get("parent").and_then(Value::as_str).unwrap_or_default();
        if let Some(address) = record(ctx, "Address", parent)? {
            found.push(address);
        }
    }
    found.sort_by_key(|a| {
        (
            std::cmp::Reverse(flag(a, "is_primary_address")),
            text(a, "creation").to_string(),
        )
    });
    Ok(found)
}

fn can(ctx: &mut Ctx<'_>, doctype: &str, ptype: Perm, name: Option<&str>) -> Result<bool> {
    let doc = match name {
        Some(name) => store::get(ctx.store, doctype, name)?,
        None => None,
    };
    permissions::has_permission(ctx, doctype, ptype, doc.as_ref())
}

/// `get_missing_company_details`: data company yang kurang untuk cetak. `Null` bila pengguna tidak boleh
/// melengkapinya (dengan pesan), `false` bila sudah lengkap.
pub fn get_missing_company_details(ctx: &mut Ctx<'_>, doctype: &str, docname: &str) -> Result<Value> {
    if !can(ctx, doctype, Perm::Read, Some(docname))? {
        return Err(Error::PermissionDenied(format!(
            "No permission to read {doctype} {docname}"
        )));
    }
    let doc = record(ctx, doctype, docname)?.ok_or_else(|| Error::not_found(doctype, docname))?;
    let company = text(&doc, "company").to_string();
    let address_field = if matches!(
        doctype,
        "Purchase Order" | "Purchase Invoice" | "Request for Quotation"
    ) {
        "billing_address"
    } else {
        "company_address"
    };
    let company_address = text(&doc, address_field).to_string();
    let details = record(ctx, "Company", &company)?.ok_or_else(|| Error::not_found("Company", &company))?;
    let contact = set(&details, "phone_no").is_some() && set(&details, "email").is_some();

    if !contact && !can(ctx, "Company", Perm::Write, None)? {
        ctx.msgprint(
            "Some required Company details are missing. You don't have permission to update them. Please contact your System Manager.",
        );
        return Ok(Value::Null);
    }
    if company_address.is_empty() && !can(ctx, doctype, Perm::Write, None)? {
        ctx.msgprint(
            "Company Address is missing. You don't have permission to update it. Please contact your System Manager.",
        );
        return Ok(Value::Null);
    }
    let address_line = company_addresses(ctx, &company)?
        .first()
        .map(|a| text(a, "address_line1").to_string())
        .unwrap_or_default();
    if address_line.is_empty() && !can(ctx, "Address", Perm::Create, None)? {
        ctx.msgprint(
            "Company Address is missing. You don't have permission to create an Address. Please contact your System Manager.",
        );
        return Ok(Value::Null);
    }
    let complete = contact && !company_address.is_empty() && !address_line.is_empty();
    let optional = set(&details, "company_logo").is_some() && set(&details, "website").is_some();
    if complete && (optional || !can(ctx, "Company", Perm::Write, Some(&company))?) {
        return Ok(Value::Bool(false));
    }
    Ok(json!({
        "company_logo": details.get("company_logo"),
        "website": details.get("website"),
        "phone_no": details.get("phone_no"),
        "email": details.get("email"),
        "address_line": address_line,
        "company": company,
        "company_address": company_address,
        "name": docname,
    }))
}

/// `update_doc_company_address`: tulis alamat company ke dokumen tanpa mengubah `modified`.
fn update_doc_company_address(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
    address: &str,
    new_address: bool,
) -> Result<()> {
    if address.is_empty() {
        return Ok(());
    }
    let (address_field, display_field) = match doctype {
        "Purchase Order" | "Purchase Invoice" | "Request for Quotation" => {
            ("billing_address", "billing_address_display")
        }
        _ => ("company_address", "company_address_display"),
    };
    let meta = ctx.doctype(doctype)?;
    if meta.field(address_field).is_none() || meta.field(display_field).is_none() {
        return throw(format!("{doctype} has no {address_field} field"));
    }
    let current = record(ctx, doctype, name)?.is_some_and(|d| set(&d, display_field).is_some());
    if current && !new_address {
        return Ok(());
    }
    let display = get_address_display(ctx, address)?;
    store::set_value(
        ctx.store,
        doctype,
        name,
        &[
            (address_field, Value::from(address)),
            (display_field, Value::from(display)),
        ],
    )
}

/// `update_company_master_and_address`.
pub fn update_company_master_and_address(
    ctx: &mut Ctx<'_>,
    current_doctype: &str,
    name: &str,
    company: &str,
    details: &Value,
) -> Result<()> {
    if !can(ctx, current_doctype, Perm::Write, Some(name))? {
        return Err(Error::PermissionDenied(
            "You don't have permission to update this document. Please contact your System Manager.".into(),
        ));
    }
    if !can(ctx, "Company", Perm::Write, Some(company))? {
        return Err(Error::PermissionDenied(
            "You don't have permission to update Company details. Please contact your System Manager.".into(),
        ));
    }
    let parsed;
    let details = match details {
        Value::String(raw) => {
            parsed = frappe_core::meta::serde_json::from_str::<Value>(raw)?;
            &parsed
        }
        other => other,
    };
    if let Some(invalid) = set(details, "email").and_then(frappe_core::invalid_email) {
        return throw(format!("{invalid} is not a valid Email Address"));
    }
    let updates: Vec<(&str, Value)> = ["company_logo", "website", "phone_no", "email"]
        .into_iter()
        .filter_map(|f| set(details, f).map(|v| (f, Value::from(v))))
        .collect();
    if !updates.is_empty() {
        store::set_value(ctx.store, "Company", company, &updates)?;
    }
    let mut company_address = text(details, "company_address").to_string();
    let new_address = set(details, "address_line1").is_some();
    if new_address {
        if !can(ctx, "Address", Perm::Create, None)? {
            return Err(Error::PermissionDenied(
                "You don't have permission to create a Company Address. Please contact your System Manager."
                    .into(),
            ));
        }
        let mut row = Row::new();
        for field in [
            "address_title",
            "address_type",
            "address_line1",
            "address_line2",
            "city",
            "state",
            "pincode",
            "country",
        ] {
            if let Some(value) = set(details, field) {
                row.insert(field.into(), Value::from(value));
            }
        }
        row.insert("is_your_company_address".into(), Value::from(1));
        row.insert(
            "links".into(),
            json!([{"link_doctype": "Company", "link_name": company}]),
        );
        let mut address: Address = document::from_row(row)?;
        document::insert(ctx, &mut address)?;
        company_address = document::to_row(&address)?
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
    }
    update_doc_company_address(ctx, current_doctype, name, &company_address, new_address)
}

#[derive(Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct MissingArgs {
    doctype: String,
    docname: String,
}

#[derive(Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct UpdateArgs {
    current_doctype: String,
    name: String,
    company: String,
    details: Value,
}

/// Daftarkan method dokumen dan endpoint.
pub fn register(reg: &mut Registry) -> &mut Registry {
    for doctype in SHIPPING_DOCTYPES {
        if reg.resource(doctype).is_none() || !reg.has("Shipping Rule") {
            continue;
        }
        reg.doc_method(
            doctype,
            "apply_shipping_rule",
            DocMethod::new(move |ctx: &mut Ctx<'_>, row: &mut Row, _args: Value| {
                with_value(row, |doc| apply_shipping_rule(ctx, doctype, doc))
            }),
        );
    }
    for doctype in ADVANCE_DOCTYPES {
        if reg.resource(doctype).is_none() || !reg.has("Payment Entry") {
            continue;
        }
        reg.doc_method(
            doctype,
            "set_advances",
            DocMethod::new(move |ctx: &mut Ctx<'_>, row: &mut Row, _args: Value| {
                with_value(row, |doc| set_advances(ctx, doctype, doc))
            }),
        );
    }
    if reg.has("Company") && reg.has("Address") {
        reg.whitelist(
            GET_MISSING_COMPANY_DETAILS,
            Method::new(|ctx: &mut Ctx<'_>, a: MissingArgs| {
                get_missing_company_details(ctx, &a.doctype, &a.docname)
            }),
        );
    }
    if reg.resource("Company").is_some() && reg.has("Address") {
        reg.whitelist(
            UPDATE_COMPANY_MASTER_AND_ADDRESS,
            Method::new(|ctx: &mut Ctx<'_>, a: UpdateArgs| {
                update_company_master_and_address(ctx, &a.current_doctype, &a.name, &a.company, &a.details)
            })
            .methods(&["POST"]),
        );
    }
    reg
}

/// Method dokumen bekerja pada bentuk JSON; hasilnya ditulis kembali ke baris.
fn with_value(row: &mut Row, apply: impl FnOnce(&mut Value) -> Result<()>) -> Result<Value> {
    let mut doc = Value::Object(std::mem::take(row));
    let result = apply(&mut doc);
    if let Value::Object(doc) = doc {
        *row = doc;
    }
    result.map(|()| Value::Null)
}
