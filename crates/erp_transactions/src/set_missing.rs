//! `set_missing_values` dokumen transaksi: akun pihak dan jatuh tempo invoice, default pihak
//! (`accounts.party._get_party_details`: alamat, kontak, price list, Tax Rule, termin pembayaran, tim sales),
//! mata uang price list, nilai baris dari `get_item_details`, dan baris pajak dari template.
//!
//! Port `set_missing_values` di `accounts_controller.py`, `selling_controller.py`, `buying_controller.py`,
//! `sales_invoice.py`, `purchase_invoice.py`, dan `sales_order.py`.
//!
//! Belum: POS (`set_pos_fields`), Quotation/Opportunity untuk Lead, teks alamat (`render_address`, templat
//! Jinja), price list menurut User Permission, permission pada pihak dan akun, `set_expense_account` Purchase
//! Invoice, biaya retur (`set_returned_valuation_charges`), dan override regional.

use std::collections::BTreeSet;

use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{Map, Value};
use frappe_core::{Ctx, Error, Result, nestedset};

use crate::exchange::Side;
use crate::get_item_details::{get_item_details_for, get_uom_conv_factor};
use crate::party::find_party_account;
use crate::payment_schedule::get_due_date_from_template;
use crate::pricing_rule::get_applied_pricing_rules;
use crate::value::{
    append, date, date_value, document, flag, float, int, precision, put, record, round, rows, set, setting,
    text, to_float, truthy,
};

/// Field item yang selalu ditimpa nilai `get_item_details` (`force_item_fields`).
const FORCE_ITEM_FIELDS: &[&str] = &[
    "item_group",
    "brand",
    "stock_uom",
    "is_fixed_asset",
    "pricing_rules",
    "weight_per_unit",
    "weight_uom",
    "total_weight",
    "valuation_rate",
];

/// Field yang direset bila Pricing Rule baris dicabut.
const RULE_RESET_FIELDS: &[&str] = &[
    "price_list_rate",
    "discount_percentage",
    "discount_amount",
    "rate",
    "margin_rate_or_amount",
    "margin_type",
    "remove_free_item",
];

/// Argumen `_get_party_details`.
#[derive(Debug, Clone, Copy, Default)]
pub struct PartyQuery<'a> {
    /// `Customer` atau `Supplier`.
    pub party_type: &'a str,
    /// Nama pihak.
    pub party: &'a str,
    /// Company transaksi.
    pub company: &'a str,
    /// DocType transaksi.
    pub doctype: &'a str,
    /// Tanggal posting atau transaksi.
    pub posting_date: Option<NaiveDate>,
    /// Tanggal tagihan supplier.
    pub bill_date: Option<NaiveDate>,
    /// Alamat pihak yang sudah dipilih.
    pub party_address: Option<&'a str>,
    /// Alamat kirim.
    pub shipping_address: Option<&'a str>,
    /// Alamat asal kirim supplier.
    pub dispatch_address: Option<&'a str>,
    /// Alamat company.
    pub company_address: Option<&'a str>,
    /// Kontak yang sudah dipilih.
    pub contact_person: Option<&'a str>,
    /// Price list bila pihak tidak punya default.
    pub price_list: Option<&'a str>,
    /// Ambil `payment_terms_template` pihak.
    pub fetch_payment_terms_template: bool,
}

fn has_field(ctx: &Ctx<'_>, doctype: &str, field: &str) -> bool {
    ctx.doctype(doctype).is_ok_and(|m| m.field(field).is_some())
}

fn field_of(ctx: &mut Ctx<'_>, doctype: &str, name: &str, field: &str) -> Result<Option<String>> {
    Ok(record(ctx, doctype, name)?.and_then(|r| set(&r, field).map(str::to_string)))
}

/// Dokumen `doctype` ("Address", "Contact") yang tertaut ke `(link_doctype, link_name)` lewat Dynamic Link.
fn linked(ctx: &mut Ctx<'_>, doctype: &str, link_doctype: &str, link_name: &str) -> Result<Vec<Value>> {
    if link_name.is_empty() || !ctx.registry.has(doctype) || !ctx.registry.has("Dynamic Link") {
        return Ok(Vec::new());
    }
    let filters = [
        ("parenttype", Value::from(doctype)),
        ("link_doctype", Value::from(link_doctype)),
        ("link_name", Value::from(link_name)),
    ];
    let mut names = BTreeSet::new();
    for link in ctx.store.find("Dynamic Link", &filters)? {
        names.insert(text(&Value::Object(link), "parent").to_string());
    }
    let mut out = Vec::new();
    for name in names {
        out.extend(record(ctx, doctype, &name)?);
    }
    Ok(out)
}

fn first_by<F: Fn(&Value) -> (i64, i64)>(mut found: Vec<Value>, key: F) -> Option<String> {
    found.sort_by_key(|r| std::cmp::Reverse(key(r)));
    found.first().map(|r| text(r, "name").to_string())
}

/// `get_default_address(doctype, name)`: alamat aktif, yang utama didahulukan.
pub fn get_default_address(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Option<String>> {
    let found = linked(ctx, "Address", doctype, name)?
        .into_iter()
        .filter(|a| !flag(a, "disabled"))
        .collect();
    Ok(first_by(found, |a| (int(a, "is_primary_address"), 0)))
}

/// `get_party_shipping_address`: alamat kirim yang ditandai, atau satu-satunya alamat bertipe Shipping.
pub fn get_party_shipping_address(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Option<String>> {
    let mut found: Vec<Value> = linked(ctx, "Address", doctype, name)?
        .into_iter()
        .filter(|a| !flag(a, "disabled"))
        .filter(|a| flag(a, "is_shipping_address") || text(a, "address_type") == "Shipping")
        .collect();
    found.sort_by_key(|a| std::cmp::Reverse(int(a, "is_shipping_address")));
    let marked = found.first().is_some_and(|a| flag(a, "is_shipping_address"));
    Ok(found
        .first()
        .filter(|_| marked || found.len() == 1)
        .map(|a| text(a, "name").to_string()))
}

/// `get_default_contact`: kontak utama atau penagihan.
pub fn get_default_contact(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Option<String>> {
    let found = linked(ctx, "Contact", doctype, name)?
        .into_iter()
        .filter(|c| flag(c, "is_primary_contact") || flag(c, "is_billing_contact"))
        .collect();
    Ok(first_by(found, |c| {
        (int(c, "is_primary_contact"), int(c, "is_billing_contact"))
    }))
}

/// `get_payment_terms_template(party, party_type, company)`: dari pihak, grupnya, lalu Company.
pub fn get_payment_terms_template(
    ctx: &mut Ctx<'_>,
    party_type: &str,
    party: &str,
    company: &str,
) -> Result<Option<String>> {
    let (group_doctype, group_field) = match party_type {
        "Customer" => ("Customer Group", "customer_group"),
        "Supplier" => ("Supplier Group", "supplier_group"),
        _ => return Ok(None),
    };
    let Some(row) = record(ctx, party_type, party)? else {
        return Ok(None);
    };
    let mut template = set(&row, "payment_terms").map(str::to_string);
    if template.is_none() {
        template = field_of(ctx, group_doctype, text(&row, group_field), "payment_terms")?;
    }
    if template.is_none() {
        template = field_of(ctx, "Company", company, "payment_terms")?;
    }
    Ok(template)
}

/// `get_due_date(posting_date, party_type, party, company, bill_date, template_name)`.
pub fn get_due_date(
    ctx: &mut Ctx<'_>,
    posting_date: Option<NaiveDate>,
    party_type: &str,
    party: &str,
    company: &str,
    bill_date: Option<NaiveDate>,
    template: Option<&str>,
) -> Result<Option<NaiveDate>> {
    let Some(base) = bill_date.or(posting_date).filter(|_| !party.is_empty()) else {
        return Ok(None);
    };
    let template = match template.filter(|t| !t.is_empty()) {
        Some(t) => Some(t.to_string()),
        None => get_payment_terms_template(ctx, party_type, party, company)?,
    };
    match template {
        Some(t) => get_due_date_from_template(ctx, &t, posting_date.unwrap_or(base), bill_date).map(Some),
        None => Ok(Some(base)),
    }
}

/// `get_tax_template(posting_date, args)` dari Tax Rule: aturan dengan kunci cocok terbanyak, lalu prioritas.
pub fn get_tax_template(
    ctx: &mut Ctx<'_>,
    posting_date: Option<NaiveDate>,
    args: &[(String, String)],
) -> Result<Option<String>> {
    if !ctx.registry.has("Tax Rule") {
        return Ok(None);
    }
    let mut args: Vec<(String, String)> = args.to_vec();
    if !args.iter().any(|(k, _)| k == "tax_category") {
        args.push(("tax_category".into(), String::new()));
    }
    // nilai yang diterima per kunci: kosong atau nilai argumen; grup pohon juga leluhurnya
    let mut accepted: Vec<(String, Vec<String>)> = Vec::new();
    for (key, value) in &args {
        let group = match key.as_str() {
            "customer_group" => Some("Customer Group"),
            "supplier_group" => Some("Supplier Group"),
            _ => None,
        };
        let mut values = vec![String::new()];
        if let Some(doctype) = group {
            let mut value = value.clone();
            if value.is_empty() {
                value = root_of(ctx, doctype)?;
            }
            if !value.is_empty() && record(ctx, doctype, &value)?.is_some() {
                values.extend(nestedset::ancestors_of(ctx, doctype, &value)?);
                values.push(value);
            }
        } else if key == "tax_category" {
            values = vec![value.clone()];
        } else {
            values.push(value.clone());
        }
        accepted.push((key.clone(), values));
    }
    let mut rules: Vec<Value> = ctx
        .store
        .find("Tax Rule", &[])?
        .into_iter()
        .map(Value::Object)
        .filter(|rule| {
            let (from, to) = (date(rule, "from_date"), date(rule, "to_date"));
            let in_range = match posting_date {
                Some(day) => from.is_none_or(|f| f <= day) && to.is_none_or(|t| t >= day),
                None => from.is_none() && to.is_none(),
            };
            in_range
                && accepted
                    .iter()
                    .all(|(key, values)| values.iter().any(|v| v == text(rule, key)))
        })
        .collect();
    let matched = |rule: &Value| args.iter().filter(|(k, _)| truthy(rule.get(k.as_str()))).count();
    rules.sort_by(|a, b| text(a, "name").cmp(text(b, "name")));
    rules.sort_by_key(|r| std::cmp::Reverse((matched(r), int(r, "priority"))));
    let Some(rule) = rules.first() else {
        return Ok(None);
    };
    let Some(template) = set(rule, "sales_tax_template").or_else(|| set(rule, "purchase_tax_template"))
    else {
        return Ok(None);
    };
    let doctype = format!("{} Taxes and Charges Template", text(rule, "tax_type"));
    let disabled = record(ctx, &doctype, template)?.is_some_and(|t| flag(&t, "disabled"));
    Ok((!disabled).then(|| template.to_string()))
}

/// `get_root_of(doctype)`: node pohon tanpa induk.
fn root_of(ctx: &mut Ctx<'_>, doctype: &str) -> Result<String> {
    if !ctx.registry.has(doctype) {
        return Ok(String::new());
    }
    let mut nodes: Vec<Value> = ctx
        .store
        .find(doctype, &[])?
        .into_iter()
        .map(Value::Object)
        .collect();
    nodes.sort_by_key(|n| int(n, "lft"));
    Ok(nodes
        .first()
        .map_or_else(String::new, |n| text(n, "name").to_string()))
}

fn put_optional(out: &mut Value, field: &str, value: Option<String>) {
    put(out, field, value.map_or(Value::Null, Value::from));
}

/// `set_address_details`: mengembalikan `(alamat tagih pihak, alamat kirim pihak)`.
fn address_details(
    ctx: &mut Ctx<'_>,
    q: &PartyQuery<'_>,
    party_row: &Value,
    out: &mut Value,
) -> Result<(Option<String>, Option<String>)> {
    let customer = q.party_type == "Customer";
    let billing = match q.party_address {
        Some(a) => Some(a.to_string()),
        None => get_default_address(ctx, q.party_type, q.party)?,
    };
    put_optional(
        out,
        if customer {
            "customer_address"
        } else {
            "supplier_address"
        },
        billing.clone(),
    );
    let (field, given) = if customer {
        ("shipping_address_name", q.shipping_address)
    } else {
        ("dispatch_address", q.dispatch_address)
    };
    let shipping = match given {
        Some(a) => Some(a.to_string()),
        None => get_party_shipping_address(ctx, q.party_type, q.party)?,
    };
    put_optional(out, field, shipping.clone());

    let company_address = match q.company_address {
        Some(a) => Some(a.to_string()),
        None => get_default_address(ctx, "Company", q.company)?,
    };
    put_optional(out, "company_address", company_address.clone());
    if matches!(
        q.doctype,
        "Material Request"
            | "Supplier Quotation"
            | "Purchase Order"
            | "Purchase Receipt"
            | "Purchase Invoice"
    ) {
        if let Some(a) = q.shipping_address {
            put(out, "shipping_address", a);
        }
        if let Some(a) = company_address {
            put(out, "billing_address", a.as_str());
            if set(out, "shipping_address").is_none() {
                put(out, "shipping_address", a);
            }
        }
    }

    let from_shipping = setting(ctx, "Accounts Settings", "determine_address_tax_category_from")?.as_str()
        == Some("Shipping Address");
    let address = if from_shipping { &shipping } else { &billing };
    let mut category = text(party_row, "tax_category").to_string();
    if let Some(address) = address {
        if let Some(found) = field_of(ctx, "Address", address, "tax_category")? {
            category = found;
        }
    }
    put(out, "tax_category", category);
    Ok((billing, shipping))
}

/// `set_contact_details` dan `complete_contact_details`.
fn contact_details(ctx: &mut Ctx<'_>, q: &PartyQuery<'_>, out: &mut Value) -> Result<()> {
    let contact = match q.contact_person {
        Some(c) => Some(c.to_string()),
        None => get_default_contact(ctx, q.party_type, q.party)?,
    };
    let row = match &contact {
        Some(name) => record(ctx, "Contact", name)?,
        None => None,
    };
    put_optional(out, "contact_person", row.as_ref().and(contact));
    for (target, source) in [
        ("contact_display", "full_name"),
        ("contact_email", "email_id"),
        ("contact_mobile", "mobile_no"),
        ("contact_phone", "phone"),
        ("contact_designation", "designation"),
        ("contact_department", "department"),
    ] {
        let value = row.as_ref().and_then(|r| set(r, source)).map(str::to_string);
        put_optional(out, target, value);
    }
    if has_field(ctx, q.doctype, "shipping_contact_person") {
        for field in [
            "shipping_contact_person",
            "shipping_contact_display",
            "shipping_contact_mobile",
            "shipping_contact_email",
        ] {
            put(out, field, Value::Null);
        }
    }
    Ok(())
}

fn price_list_enabled(ctx: &mut Ctx<'_>, price_list: Option<&str>) -> Result<bool> {
    let Some(name) = price_list.filter(|p| !p.is_empty()) else {
        return Ok(false);
    };
    Ok(record(ctx, "Price List", name)?.is_some_and(|p| flag(&p, "enabled")))
}

/// `set_price_list` tanpa User Permission.
fn price_list_details(
    ctx: &mut Ctx<'_>,
    q: &PartyQuery<'_>,
    party_row: &Value,
    out: &mut Value,
) -> Result<()> {
    let customer = q.party_type == "Customer";
    let mut price_list = set(party_row, "default_price_list").map(str::to_string);
    if !price_list_enabled(ctx, price_list.as_deref())? {
        price_list = None;
        if customer {
            let group = text(party_row, "customer_group").to_string();
            price_list = field_of(ctx, "Customer Group", &group, "default_price_list")?;
            if !price_list_enabled(ctx, price_list.as_deref())? {
                price_list = None;
            }
        }
    }
    let mut price_list = price_list.or_else(|| q.price_list.map(str::to_string));
    if !price_list_enabled(ctx, price_list.as_deref())? {
        price_list = None;
    }
    if let Some(name) = &price_list {
        let currency = field_of(ctx, "Price List", name, "currency")?;
        put_optional(out, "price_list_currency", currency);
    }
    let field = if customer {
        "selling_price_list"
    } else {
        "buying_price_list"
    };
    put_optional(out, field, price_list);
    Ok(())
}

/// Argumen Tax Rule pihak (`get_tax_rule_party_details` dan `set_taxes`).
fn tax_rule_args(
    ctx: &mut Ctx<'_>,
    q: &PartyQuery<'_>,
    party_row: &Value,
    category: &str,
    billing: Option<&str>,
    shipping: Option<&str>,
) -> Result<Vec<(String, String)>> {
    let customer = q.party_type == "Customer";
    let mut args = vec![
        (q.party_type.to_ascii_lowercase(), q.party.to_string()),
        ("company".to_string(), q.company.to_string()),
    ];
    let mut push = |key: &str, value: &str| args.push((key.to_string(), value.to_string()));
    if !category.is_empty() {
        push("tax_category", category);
    }
    let group_field = if customer {
        "customer_group"
    } else {
        "supplier_group"
    };
    if let Some(group) = set(party_row, group_field) {
        push(group_field, group);
    }
    for (prefix, address) in [("billing", billing), ("shipping", shipping)] {
        let Some(address) = address else { continue };
        if let Some(row) = record(ctx, "Address", address)? {
            for (suffix, source) in [
                ("city", "city"),
                ("county", "county"),
                ("state", "state"),
                ("zipcode", "pincode"),
                ("country", "country"),
            ] {
                push(&format!("{prefix}_{suffix}"), text(&row, source));
            }
        }
    }
    push("tax_type", if customer { "Sales" } else { "Purchase" });
    Ok(args)
}

/// `_get_party_details`: nilai default transaksi dari Customer atau Supplier.
pub fn get_party_details(ctx: &mut Ctx<'_>, q: &PartyQuery<'_>) -> Result<Value> {
    let mut out = Value::Object(Map::new());
    let party_key = q.party_type.to_ascii_lowercase();
    put(&mut out, &party_key, q.party);
    let customer = q.party_type == "Customer";
    if matches!(q.doctype, "POS Invoice" | "Sales Invoice" | "Purchase Invoice") {
        let account = find_party_account(ctx, q.party_type, q.party, q.company)?;
        put_optional(&mut out, if customer { "debit_to" } else { "credit_to" }, account);
        let due = get_due_date(
            ctx,
            q.posting_date,
            q.party_type,
            q.party,
            q.company,
            q.bill_date,
            None,
        )?;
        put(&mut out, "due_date", date_value(due));
    }
    let Some(party_row) = record(ctx, q.party_type, q.party)? else {
        return Err(Error::not_found(q.party_type, q.party));
    };
    let (billing, shipping) = address_details(ctx, q, &party_row, &mut out)?;
    contact_details(ctx, q, &mut out)?;

    let mut copy = vec!["tax_withholding_category", "tax_withholding_group", "language"];
    if customer {
        copy.extend(["customer_name", "customer_group", "territory"]);
    } else {
        copy.extend(["supplier_name", "supplier_group"]);
    }
    for field in copy {
        put(
            &mut out,
            field,
            party_row.get(field).cloned().unwrap_or(Value::Null),
        );
    }
    let defaults: &[&str] = if customer {
        &["currency", "sales_partner", "commission_rate"]
    } else {
        &["currency"]
    };
    for field in defaults {
        let value = party_row.get(format!("default_{field}"));
        // angka dari PostgreSQL datang sebagai teks: "0.000000000" sama dengan nol
        let empty = *field == "commission_rate" && value.is_none_or(|v| to_float(v) == 0.0);
        if truthy(value) && !empty {
            put(&mut out, field, value.cloned().unwrap_or(Value::Null));
        }
    }
    price_list_details(ctx, q, &party_row, &mut out)?;

    let category = text(&out, "tax_category").to_string();
    let args = tax_rule_args(
        ctx,
        q,
        &party_row,
        &category,
        billing.as_deref(),
        shipping.as_deref(),
    )?;
    if let Some(template) = get_tax_template(ctx, q.posting_date, &args)? {
        put(&mut out, "taxes_and_charges", template);
    }
    if q.fetch_payment_terms_template {
        let template = get_payment_terms_template(ctx, q.party_type, q.party, q.company)?;
        put_optional(&mut out, "payment_terms_template", template);
    }
    if set(&out, "currency").is_none() {
        let currency = match set(&party_row, "default_currency") {
            Some(c) => Some(c.to_string()),
            None => field_of(ctx, "Company", q.company, "default_currency")?,
        };
        put_optional(&mut out, "currency", currency);
    }
    if customer {
        let team = document(ctx, "Customer", q.party)?.unwrap_or_default();
        let members: Vec<Value> = rows(&team, "sales_team")
            .iter()
            .map(|row| {
                let mut member = Value::Object(Map::new());
                for field in ["sales_person", "allocated_percentage", "commission_rate"] {
                    let value = row.get(field).cloned().unwrap_or(Value::Null);
                    let value = if field == "allocated_percentage" && to_float(&value) == 0.0 {
                        Value::Null
                    } else {
                        value
                    };
                    put(&mut member, field, value);
                }
                member
            })
            .collect();
        put(&mut out, "sales_team", Value::Array(members));
    }
    Ok(out)
}

/// `update_if_missing`: isi field DocType `doc` yang belum ada (`null`) dari `values`.
pub fn update_if_missing(ctx: &Ctx<'_>, doctype: &str, doc: &mut Value, values: &Value) {
    for (key, value) in values.as_object().into_iter().flatten() {
        if value.is_null() || !has_field(ctx, doctype, key) {
            continue;
        }
        if let Some(table) = value.as_array() {
            if rows(doc, key).is_empty() {
                for row in table {
                    append(doc, key, row.as_object().cloned().unwrap_or_default());
                }
            }
        } else if doc.get(key).is_none_or(Value::is_null) {
            put(doc, key, value.clone());
        }
    }
}

/// Baris pajak template (`_get_taxes_and_charges`).
pub fn get_taxes_and_charges(ctx: &mut Ctx<'_>, master: &str, name: &str) -> Result<Vec<Map<String, Value>>> {
    let Some(template) = document(ctx, master, name)? else {
        return Err(Error::not_found(master, name));
    };
    Ok(rows(&template, "taxes")
        .iter()
        .filter_map(Value::as_object)
        .map(|tax| {
            let mut tax = tax.clone();
            for field in [
                "name",
                "owner",
                "creation",
                "modified",
                "modified_by",
                "docstatus",
                "idx",
                "parent",
                "parentfield",
                "parenttype",
                "doctype",
            ] {
                tax.remove(field);
            }
            tax
        })
        .collect())
}

fn append_template_taxes(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &mut Value,
    master: &str,
    for_validate: bool,
) -> Result<()> {
    if for_validate || !has_field(ctx, doctype, "taxes") || !rows(doc, "taxes").is_empty() {
        return Ok(());
    }
    let Some(template) = set(doc, "taxes_and_charges").map(str::to_string) else {
        return Ok(());
    };
    for tax in get_taxes_and_charges(ctx, master, &template)? {
        append(doc, "taxes", tax);
    }
    Ok(())
}

/// DocType child tabel `items`.
fn item_doctype(ctx: &Ctx<'_>, doctype: &str) -> Result<String> {
    Ok(ctx
        .doctype(doctype)?
        .field("items")
        .and_then(|f| f.options.clone())
        .unwrap_or_else(|| format!("{doctype} Item")))
}

/// Argumen `get_item_details` satu baris: field dokumen induk ditimpa field baris.
fn item_args(ctx: &Ctx<'_>, doctype: &str, child: &str, doc: &Value, item: &Value) -> Value {
    let mut args = Map::new();
    for (key, value) in doc.as_object().into_iter().flatten() {
        if !value.is_array() && has_field(ctx, doctype, key) {
            args.insert(key.clone(), value.clone());
        }
    }
    for (key, value) in item.as_object().into_iter().flatten() {
        args.insert(key.clone(), value.clone());
    }
    let mut args = Value::Object(args);
    if matches!(
        doctype,
        "Quotation" | "Sales Order" | "Delivery Note" | "Sales Invoice"
    ) {
        put(&mut args, "document_type", format!("{doctype} Item"));
    }
    if doctype == "Quotation" && text(doc, "quotation_to") == "Customer" {
        if let Some(party) = set(doc, "party_name") {
            put(&mut args, "customer", party);
        }
    }
    put(&mut args, "doctype", doctype);
    put(&mut args, "name", doc.get("name").cloned().unwrap_or(Value::Null));
    let row_name = item.get("name").cloned().unwrap_or(Value::Null);
    put(&mut args, "child_docname", row_name);
    put(&mut args, "child_doctype", child);
    let ignore = doc.get("ignore_pricing_rule").cloned().unwrap_or(Value::from(0));
    put(&mut args, "ignore_pricing_rule", ignore);
    if set(&args, "transaction_date").is_none() {
        let posting = args.get("posting_date").cloned().unwrap_or(Value::Null);
        put(&mut args, "transaction_date", posting);
    }
    if flag(doc, "is_subcontracted") {
        put(&mut args, "is_subcontracted", 1);
    }
    args
}

/// Isi baris dari hasil `get_item_details`.
fn apply_item_details(ctx: &Ctx<'_>, child: &str, doc_is_return: bool, item: &mut Value, ret: &Value) {
    let removed = flag(ret, "pricing_rule_removed");
    for (field, value) in ret.as_object().into_iter().flatten() {
        if value.is_null() || !has_field(ctx, child, field) {
            continue;
        }
        let current = item.get(field.as_str());
        let missing = current.is_none_or(Value::is_null);
        let serial_batch =
            matches!(field.as_str(), "serial_no" | "batch_no") && flag(item, "use_serial_batch_fields");
        if missing || FORCE_ITEM_FIELDS.contains(&field.as_str()) || serial_batch {
            put(item, field, value.clone());
            if field == "batch_no" && set(item, "batch_no").is_some() && !flag(item, "is_free_item") {
                if float(ret, "rate") != 0.0 {
                    put(item, "rate", float(ret, "rate"));
                }
                if float(item, "price_list_rate") == 0.0 && float(ret, "price_list_rate") != 0.0 {
                    put(item, "price_list_rate", float(ret, "price_list_rate"));
                }
            }
        } else if (matches!(field.as_str(), "cost_center" | "conversion_factor") && !truthy(current))
            || (field == "item_tax_rate" && !doc_is_return)
            || (field == "expense_account" && !truthy(current))
            || (removed && RULE_RESET_FIELDS.contains(&field.as_str()))
        {
            put(item, field, value.clone());
        }
    }
}

/// `apply_pricing_rule_on_items`: nilai harga baris dari hasil Pricing Rule; mengembalikan baris gratis.
fn apply_pricing_rule_on_item(
    ctx: &mut Ctx<'_>,
    child: &str,
    item: &mut Value,
    ret: &Value,
    messages: &mut Vec<String>,
) -> Result<Vec<Value>> {
    if flag(ret, "validate_applied_rule") {
        for rule in get_applied_pricing_rules(text(item, "pricing_rules"))? {
            let Some(row) = record(ctx, "Pricing Rule", &rule)? else {
                continue;
            };
            for field in ["discount_percentage", "discount_amount", "rate"] {
                if float(item, field) < float(&row, field) {
                    messages.push(format!(
                        "Row {}: user has not applied the rule <strong>{rule}</strong> on the item <strong>{}</strong>",
                        int(item, "idx"),
                        text(item, "item_code")
                    ));
                }
            }
        }
        return Ok(Vec::new());
    }
    if text(ret, "price_or_product_discount") != "Price" {
        return Ok(rows(ret, "free_item_data").to_vec());
    }
    put(
        item,
        "pricing_rules",
        ret.get("pricing_rules").cloned().unwrap_or(Value::Null),
    );
    if let Some(others) = set(ret, "apply_rule_on_other_items") {
        let others = get_applied_pricing_rules(others)?;
        if !others.is_empty() && !others.iter().any(|o| o == text(item, "item_code")) {
            return Ok(Vec::new());
        }
    }
    for field in ["discount_percentage", "discount_amount"] {
        put(item, field, ret.get(field).cloned().unwrap_or(Value::Null));
    }
    if flag(ret, "has_pricing_rule_for_rate") || text(ret, "pricing_rule_for") == "Rate" {
        put(
            item,
            "price_list_rate",
            ret.get("price_list_rate").cloned().unwrap_or(Value::Null),
        );
    }
    let list = float(item, "price_list_rate");
    if list != 0.0 {
        let p = precision(ctx, child, "rate");
        let mut rate = round(ctx, list * (1.0 - float(item, "discount_percentage") / 100.0), p);
        if float(item, "discount_amount") != 0.0 {
            rate = list - float(item, "discount_amount");
        }
        put(item, "rate", rate);
    }
    if flag(item, "apply_discount_on_discounted_rate") && float(ret, "rate") != 0.0 {
        put(item, "rate", float(ret, "rate"));
    }
    Ok(Vec::new())
}

/// `apply_pricing_rule_for_free_items`.
fn apply_free_items(ctx: &mut Ctx<'_>, doc: &mut Value, free: Vec<Value>, new_document: bool) -> Result<()> {
    let key = |row: &Value| {
        (
            text(row, "item_code").to_string(),
            text(row, "pricing_rules").to_string(),
        )
    };
    let mut pending: Vec<((String, String), Value)> = Vec::new();
    for row in free {
        let k = key(&row);
        pending.retain(|(other, _)| *other != k);
        pending.push((k, row));
    }
    if let Some(items) = crate::value::rows_mut(doc, "items") {
        for item in items.iter_mut().filter(|i| flag(i, "is_free_item")) {
            let k = key(item);
            if let Some(at) = pending.iter().position(|(other, _)| *other == k) {
                let (_, data) = pending.remove(at);
                for (field, value) in data.as_object().into_iter().flatten() {
                    if !matches!(field.as_str(), "item_name" | "description") {
                        put(item, field, value.clone());
                    }
                }
            }
        }
    }
    for ((_, rule), row) in pending {
        let optional = !new_document
            && record(ctx, "Pricing Rule", &rule)?.is_some_and(|r| flag(&r, "dont_enforce_free_item_qty"));
        if !optional {
            append(doc, "items", row.as_object().cloned().unwrap_or_default());
        }
    }
    Ok(())
}

/// Baris tanpa `item_code`: UOM saling mengisi, faktor konversi minimal 1.
fn complete_non_item_row(ctx: &mut Ctx<'_>, item: &mut Value) -> Result<()> {
    let uom = set(item, "uom").map(str::to_string);
    let stock_uom = set(item, "stock_uom").map(str::to_string);
    if uom.is_some() != stock_uom.is_some() {
        let either = uom.or(stock_uom).unwrap_or_default();
        put(item, "uom", either.as_str());
        put(item, "stock_uom", either);
    }
    let found = get_uom_conv_factor(ctx, text(item, "uom"), text(item, "stock_uom"))?;
    let factor = found
        .filter(|f| *f != 0.0)
        .or_else(|| Some(float(item, "conversion_factor")).filter(|f| *f != 0.0))
        .unwrap_or(1.0);
    put(item, "conversion_factor", factor);
    Ok(())
}

/// `set_missing_item_details(for_validate)`: isi baris item (dan baris gratis Pricing Rule) serta tabel
/// `pricing_rules`. Mengembalikan pesan untuk pengguna.
pub fn set_missing_item_details(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &mut Value,
    for_validate: bool,
) -> Result<Vec<String>> {
    let mut messages = Vec::new();
    if doc.get("items").is_none() {
        return Ok(messages);
    }
    let child = item_doctype(ctx, doctype)?;
    let new_document = set(doc, "name").is_none();
    let is_return = flag(doc, "is_return") && set(doc, "return_against").is_some();
    let track_rules = has_field(ctx, doctype, "pricing_rules");
    if track_rules {
        put(doc, "pricing_rules", Value::Array(Vec::new()));
    }
    let default_cost_center = match set(doc, "cost_center") {
        Some(c) => Some(c.to_string()),
        None => field_of(ctx, "Company", text(doc, "company"), "cost_center")?,
    };
    let mut removed = BTreeSet::new();
    let mut free = Vec::new();
    for index in 0..rows(doc, "items").len() {
        let mut item = rows(doc, "items")[index].clone();
        if set(&item, "item_code").is_none() {
            complete_non_item_row(ctx, &mut item)?;
        } else {
            let args = item_args(ctx, doctype, &child, doc, &item);
            let mut parent = doc.clone();
            put(&mut parent, "doctype", doctype);
            let ret = get_item_details_for(ctx, &args, Some(&parent), for_validate, false)?;
            messages.extend(
                rows(&ret, "pricing_rule_messages")
                    .iter()
                    .filter_map(|m| m.as_str().map(str::to_string)),
            );
            if flag(&ret, "pricing_rule_removed") {
                let after = get_applied_pricing_rules(text(&ret, "pricing_rules"))?;
                removed.extend(
                    get_applied_pricing_rules(text(&args, "pricing_rules"))?
                        .into_iter()
                        .filter(|r| !after.contains(r)),
                );
            }
            apply_item_details(ctx, &child, is_return, &mut item, &ret);
            if matches!(doctype, "Purchase Invoice" | "Sales Invoice") {
                if has_field(ctx, &child, "is_fixed_asset") {
                    put(&mut item, "is_fixed_asset", int(&ret, "is_fixed_asset"));
                }
                let category = set(&ret, "tax_withholding_category");
                if has_field(ctx, &child, "tax_withholding_category")
                    && set(&item, "tax_withholding_category").is_none()
                {
                    if let Some(category) = category {
                        put(&mut item, "tax_withholding_category", category);
                    }
                }
            }
            if has_field(ctx, &child, "cost_center") && set(&item, "cost_center").is_none() {
                put_optional(&mut item, "cost_center", default_cost_center.clone());
            }
            if set(&ret, "pricing_rules").is_some() {
                free.extend(apply_pricing_rule_on_item(
                    ctx,
                    &child,
                    &mut item,
                    &ret,
                    &mut messages,
                )?);
                if track_rules {
                    for rule in get_applied_pricing_rules(text(&ret, "pricing_rules"))? {
                        let mut row = Map::new();
                        row.insert("pricing_rule".into(), rule.into());
                        row.insert("item_code".into(), text(&item, "item_code").into());
                        row.insert(
                            "child_docname".into(),
                            item.get("name").cloned().unwrap_or(Value::Null),
                        );
                        row.insert("rule_applied".into(), 1.into());
                        append(doc, "pricing_rules", row);
                    }
                }
            }
        }
        if let Some(row) = crate::value::rows_mut(doc, "items").and_then(|r| r.get_mut(index)) {
            *row = item;
        }
    }
    apply_free_items(ctx, doc, free, new_document)?;
    // baris gratis aturan yang dicabut ikut hilang, kecuali aturannya masih dipakai baris lain
    for row in rows(doc, "pricing_rules") {
        removed.remove(text(row, "pricing_rule"));
    }
    let mut drop = BTreeSet::new();
    for rule in removed {
        let optional =
            record(ctx, "Pricing Rule", &rule)?.is_some_and(|r| flag(&r, "dont_enforce_free_item_qty"));
        if !optional {
            drop.insert(rule);
        }
    }
    if !drop.is_empty() {
        if let Some(items) = crate::value::rows_mut(doc, "items") {
            items.retain(|i| !(flag(i, "is_free_item") && drop.contains(text(i, "pricing_rules"))));
        }
    }
    Ok(messages)
}

/// `set_supplier_from_item_default`: supplier bawaan item (atau Item Group) pertama yang punya.
fn supplier_from_item_default(ctx: &mut Ctx<'_>, doc: &Value) -> Result<Option<String>> {
    if !ctx.registry.has("Item Default") {
        return Ok(None);
    }
    let company = text(doc, "company").to_string();
    for row in rows(doc, "items") {
        let code = text(row, "item_code").to_string();
        let group = field_of(ctx, "Item", &code, "item_group")?.unwrap_or_default();
        for parent in [code, group] {
            let filters = [
                ("parent", Value::from(parent)),
                ("company", Value::from(company.as_str())),
            ];
            let supplier = ctx
                .store
                .find("Item Default", &filters)?
                .into_iter()
                .find_map(|d| set(&Value::Object(d), "default_supplier").map(str::to_string));
            if supplier.is_some() {
                return Ok(supplier);
            }
        }
    }
    Ok(None)
}

/// Akun pihak dan jatuh tempo invoice yang belum diisi.
fn set_invoice_account(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value) -> Result<()> {
    let (party_type, party_field, account_field) = match doctype {
        "Sales Invoice" => ("Customer", "customer", "debit_to"),
        "Purchase Invoice" => ("Supplier", "supplier", "credit_to"),
        _ => return Ok(()),
    };
    let party = text(doc, party_field).to_string();
    let company = text(doc, "company").to_string();
    if set(doc, account_field).is_none() {
        let account = find_party_account(ctx, party_type, &party, &company)?;
        let currency = match &account {
            Some(a) => field_of(ctx, "Account", a, "account_currency")?,
            None => None,
        };
        put_optional(doc, account_field, account);
        put_optional(doc, "party_account_currency", currency);
    }
    if set(doc, "due_date").is_none() && (doctype == "Purchase Invoice" || !party.is_empty()) {
        let bill_date = (doctype == "Purchase Invoice")
            .then(|| date(doc, "bill_date"))
            .flatten();
        let template = set(doc, "payment_terms_template").map(str::to_string);
        let due = get_due_date(
            ctx,
            date(doc, "posting_date"),
            party_type,
            &party,
            &company,
            bill_date,
            template.as_deref(),
        )?;
        put(doc, "due_date", date_value(due));
    }
    Ok(())
}

/// Company dokumen berubah sejak disimpan terakhir (dokumen baru: ya).
fn company_changed(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<bool> {
    let Some(name) = set(doc, "name") else {
        return Ok(true);
    };
    Ok(record(ctx, doctype, name)?.is_none_or(|stored| text(&stored, "company") != text(doc, "company")))
}

fn set_party_defaults(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value, selling: bool) -> Result<()> {
    let party = if selling {
        set(doc, "customer")
            .or_else(|| set(doc, "party_name").filter(|_| text(doc, "quotation_to") == "Customer"))
    } else {
        set(doc, "supplier")
    };
    let Some(party) = party.map(str::to_string) else {
        return Ok(());
    };
    let owned = |field: &str| set(doc, field).map(str::to_string);
    let company = text(doc, "company").to_string();
    let posting_date = date(doc, "posting_date").or_else(|| date(doc, "transaction_date"));
    let (party_address, shipping_address, dispatch_address, company_address) = if selling {
        (
            owned("customer_address"),
            owned("shipping_address_name"),
            None,
            owned("company_address"),
        )
    } else {
        (
            owned("supplier_address"),
            owned("shipping_address"),
            owned("dispatch_address"),
            owned("billing_address"),
        )
    };
    let contact_person = owned("contact_person");
    let fetch = if selling {
        company_changed(ctx, doctype, doc)?
    } else {
        !flag(doc, "ignore_default_payment_terms_template")
    };
    let query = PartyQuery {
        party_type: if selling { "Customer" } else { "Supplier" },
        party: &party,
        company: &company,
        doctype,
        posting_date,
        bill_date: if selling { None } else { date(doc, "bill_date") },
        party_address: party_address.as_deref(),
        shipping_address: shipping_address.as_deref(),
        dispatch_address: dispatch_address.as_deref(),
        company_address: company_address.as_deref(),
        contact_person: contact_person.as_deref(),
        price_list: None,
        fetch_payment_terms_template: fetch,
    };
    let mut details = get_party_details(ctx, &query)?;
    if let Some(map) = details.as_object_mut() {
        if selling && set(doc, "sales_partner").is_some() {
            map.remove("commission_rate");
        }
    }
    update_if_missing(ctx, doctype, doc, &details);
    Ok(())
}

/// `price_list_rate` nol pada dokumen dari struct DocType berarti belum diisi (di Python masih `None`), jadi
/// dikosongkan supaya [`set_missing_values`] mengisinya dari Item Price.
pub fn clear_unset_prices(doc: &mut Value) {
    for item in crate::value::rows_mut(doc, "items").into_iter().flatten() {
        if item.get("price_list_rate").is_some() && float(item, "price_list_rate") == 0.0 {
            put(item, "price_list_rate", Value::Null);
        }
    }
}

/// `set_missing_values(for_validate)` Quotation, Sales Order, Delivery Note, Sales Invoice, Purchase Order,
/// Purchase Receipt, Purchase Invoice, dan Supplier Quotation. Mengembalikan pesan untuk pengguna.
pub fn set_missing_values(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &mut Value,
    for_validate: bool,
) -> Result<Vec<String>> {
    let selling = matches!(
        doctype,
        "Quotation" | "Sales Order" | "Delivery Note" | "Sales Invoice"
    );
    set_invoice_account(ctx, doctype, doc)?;
    if doctype == "Purchase Invoice" && !for_validate {
        let supplier = text(doc, "supplier").to_string();
        let withholding = record(ctx, "Supplier", &supplier)?.is_some_and(|s| {
            set(&s, "tax_withholding_category").is_some() || set(&s, "tax_withholding_group").is_some()
        });
        if withholding {
            put(doc, "apply_tds", 1);
        }
    }
    let company_currency =
        field_of(ctx, "Company", text(doc, "company"), "default_currency")?.unwrap_or_default();
    let messages = if selling {
        set_party_defaults(ctx, doctype, doc, true)?;
        append_template_taxes(
            ctx,
            doctype,
            doc,
            "Sales Taxes and Charges Template",
            for_validate,
        )?;
        crate::accounts_controller::set_price_list_currency(
            ctx,
            doctype,
            doc,
            &company_currency,
            Side::Selling,
        )?;
        set_missing_item_details(ctx, doctype, doc, for_validate)?
    } else {
        if has_field(ctx, doctype, "supplier") && set(doc, "supplier").is_none() {
            if let Some(supplier) = supplier_from_item_default(ctx, doc)? {
                put(doc, "supplier", supplier);
            }
        }
        crate::accounts_controller::set_price_list_currency(
            ctx,
            doctype,
            doc,
            &company_currency,
            Side::Buying,
        )?;
        set_party_defaults(ctx, doctype, doc, false)?;
        let messages = set_missing_item_details(ctx, doctype, doc, for_validate)?;
        append_template_taxes(
            ctx,
            doctype,
            doc,
            "Purchase Taxes and Charges Template",
            for_validate,
        )?;
        messages
    };
    if doctype == "Sales Order" {
        if let Some(delivery) = set(doc, "delivery_date").map(str::to_string) {
            for item in crate::value::rows_mut(doc, "items").into_iter().flatten() {
                if set(item, "delivery_date").is_none() {
                    put(item, "delivery_date", delivery.as_str());
                }
            }
        }
    }
    Ok(messages)
}
