//! `TransactionBase` (`erpnext/utilities/transaction_base.py`): waktu posting, UOM bilangan bulat, kecocokan
//! dengan dokumen sebelumnya, rate yang sama, field default tabel, mata uang akun pihak, dan
//! [`process_item_selection`] (TRX-09-007).
//!
//! Belum diport: salinan lampiran Terms and Conditions, penghapusan Event, dan pengisian teks alamat/kontak
//! pihak (`set_customer_details`, `set_party_address_and_contact`).

use std::collections::{BTreeSet, HashSet};

use erp_stock_core::ledger::{outgoing_rate, posting_datetime};
use frappe_core::meta::chrono::NaiveTime;
use frappe_core::meta::serde_json::{self, Map, Value, json};
use frappe_core::method::DocMethod;
use frappe_core::permissions::{self, Perm};
use frappe_core::{Ctx, Error, Registry, Result, Row};

use crate::get_item_details::{NOT_APPLICABLE_TAX, get_item_details};
use crate::value::{
    append, date, flag, float, int, precision, put, record, round, rows, rows_mut, set, setting,
    setting_flag, text, throw, truthy,
};

/// Jenis error qty pecahan pada UOM bilangan bulat (`UOMMustBeIntegerError`).
pub const UOM_MUST_BE_INTEGER_ERROR: &str = "UOMMustBeIntegerError";

/// DocType yang rate barisnya bisa dikunci Blanket Order.
const BLANKET_RATE_DOCTYPES: [&str; 3] = ["Sales Order", "Quotation", "Purchase Order"];

/// DocType yang boleh meminta detail harga (`PRICING_TRANSACTION_DOCTYPES`).
const PRICING_DOCTYPES: [&str; 13] = [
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

fn has_field(ctx: &Ctx<'_>, doctype: &str, field: &str) -> bool {
    ctx.registry.has(doctype) && ctx.doctype(doctype).is_ok_and(|m| m.field(field).is_some())
}

/// DocType anak tabel `field` milik `doctype`.
fn child_doctype(ctx: &Ctx<'_>, doctype: &str, field: &str) -> Option<String> {
    ctx.doctype(doctype)
        .ok()?
        .table_fields()
        .find(|(f, _)| f.fieldname == field)
        .map(|(_, child)| child.to_string())
}

/// `get_all_children(parenttype=child)`: `(DocType anak, baris)` semua tabel, atau hanya tabel `only`.
fn all_rows<'d>(
    ctx: &Ctx<'_>,
    doctype: &str,
    doc: &'d Value,
    only: Option<&str>,
) -> Result<Vec<(String, &'d Value)>> {
    let mut found = Vec::new();
    for (field, child) in ctx.doctype(doctype)?.table_fields() {
        if only.is_some_and(|c| c != child) {
            continue;
        }
        for row in rows(doc, &field.fieldname) {
            found.push((child.to_string(), row));
        }
    }
    Ok(found)
}

/// `validate_posting_time`: tanpa "Edit Posting Date and Time" tanggal dan waktu diisi saat ini. `restoring`
/// berlaku saat impor data atau pemulihan dokumen.
pub fn validate_posting_time(ctx: &Ctx<'_>, doc: &mut Value, restoring: bool) -> Result<()> {
    if restoring && !text(doc, "posting_date").is_empty() {
        put(doc, "set_posting_time", 1);
    }
    if !flag(doc, "set_posting_time") {
        let now = ctx.now();
        put(doc, "posting_date", now.format("%Y-%m-%d").to_string());
        put(doc, "posting_time", now.format("%H:%M:%S%.6f").to_string());
        return Ok(());
    }
    let time = text(doc, "posting_time");
    if !time.is_empty()
        && NaiveTime::parse_from_str(time, "%H:%M:%S%.f").is_err()
        && NaiveTime::parse_from_str(time, "%H:%M").is_err()
    {
        return throw("Invalid Posting Time");
    }
    Ok(())
}

/// `validate_uoms_are_enabled`.
fn validate_uoms_enabled(ctx: &mut Ctx<'_>, uoms: &BTreeSet<String>) -> Result<()> {
    let mut disabled = Vec::new();
    for uom in uoms {
        let row = record(ctx, "UOM", uom)?;
        if row.is_some_and(|u| {
            u.get("enabled")
                .is_some_and(|v| frappe_core::num::cint(v, 1) == 0)
        }) {
            disabled.push(uom.as_str());
        }
    }
    if disabled.is_empty() {
        return Ok(());
    }
    throw(format!("Unit of Measure {} is disabled.", disabled.join(", ")))
}

fn whole_number_uoms(ctx: &mut Ctx<'_>, uoms: &BTreeSet<String>) -> Result<HashSet<String>> {
    let mut whole = HashSet::new();
    for uom in uoms {
        if record(ctx, "UOM", uom)?.is_some_and(|u| flag(&u, "must_be_whole_number")) {
            whole.insert(uom.clone());
        }
    }
    Ok(whole)
}

/// `validate_qty_is_integer`.
fn validate_qty_is_integer(ctx: &Ctx<'_>, child: &str, row: &Value, field: &str, uom: &str) -> Result<()> {
    if !truthy(row.get(field)) {
        return Ok(());
    }
    let qty = round(ctx, float(row, field), precision(ctx, child, field));
    if qty.fract() == 0.0 {
        return Ok(());
    }
    Err(Error::validation_kind(
        UOM_MUST_BE_INTEGER_ERROR,
        format!(
            "Row {}: Quantity ({qty}) cannot be a fraction. To allow this, disable 'Must be Whole Number' in UOM \
             {uom}.",
            int(row, "idx")
        ),
    ))
}

/// `validate_uom_is_integer(doc, uom_field, qty_fields, child_dt)`.
pub fn validate_uom_is_integer(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    uom_field: &str,
    qty_fields: &[&str],
    child: Option<&str>,
) -> Result<()> {
    let uoms: BTreeSet<String> = all_rows(ctx, doctype, doc, None)?
        .iter()
        .filter_map(|(_, r)| set(r, uom_field).map(str::to_string))
        .collect();
    validate_uoms_enabled(ctx, &uoms)?;
    let whole = whole_number_uoms(ctx, &uoms)?;
    if whole.is_empty() {
        return Ok(());
    }
    for (child, row) in all_rows(ctx, doctype, doc, child)? {
        let uom = text(row, uom_field);
        if whole.contains(uom) {
            for field in qty_fields {
                validate_qty_is_integer(ctx, &child, row, field, uom)?;
            }
        }
    }
    Ok(())
}

/// `validate_item_stock_uom_is_integer`: qty satuan stok sesuai UOM stok item; `filter` menyaring baris.
pub fn validate_item_stock_uom_is_integer(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    item_field: &str,
    qty_fields: &[&str],
    child: Option<&str>,
    filter: Option<&dyn Fn(&Value) -> bool>,
) -> Result<()> {
    let mut checked = Vec::new();
    for (child, row) in all_rows(ctx, doctype, doc, child)? {
        let item = text(row, item_field);
        if item.is_empty() || filter.is_some_and(|f| !f(row)) {
            continue;
        }
        if let Some(master) = record(ctx, "Item", item)? {
            if let Some(uom) = set(&master, "stock_uom") {
                checked.push((child, row, uom.to_string()));
            }
        }
    }
    let uoms: BTreeSet<String> = checked.iter().map(|(_, _, uom)| uom.clone()).collect();
    validate_uoms_enabled(ctx, &uoms)?;
    let whole = whole_number_uoms(ctx, &uoms)?;
    for (child, row, uom) in checked {
        if whole.contains(&uom) {
            for field in qty_fields {
                validate_qty_is_integer(ctx, &child, row, field, &uom)?;
            }
        }
    }
    Ok(())
}

/// Satu entri `ref` `validate_with_previous_doc`.
#[derive(Debug, Clone, Copy)]
pub struct PreviousDoc<'a> {
    /// DocType yang dirujuk (kunci `ref`), mis. `Sales Order` atau `Sales Order Item`.
    pub reference: &'a str,
    /// Field baris yang berisi nama dokumen/baris rujukan.
    pub ref_dn_field: &'a str,
    /// `[field, kondisi]` yang harus cocok.
    pub compare_fields: &'a [(&'a str, &'a str)],
    /// Rujukan ke baris anak.
    pub is_child_table: bool,
    /// Beberapa baris boleh merujuk baris yang sama.
    pub allow_duplicate_prev_row_id: bool,
}

fn value_text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// `validate_value(fieldname, condition, val2, doc)`.
fn validate_value(
    ctx: &Ctx<'_>,
    doctype: &str,
    target: &Value,
    field: &str,
    condition: &str,
    expected: &Value,
) -> Result<()> {
    let df = ctx.doctype(doctype)?.field(field);
    let numeric =
        df.is_some_and(|f| f.fieldtype.is_float_like() || matches!(f.fieldtype.as_str(), "Int" | "Check"));
    let order = if numeric {
        float(target, field).partial_cmp(&crate::value::to_float(expected))
    } else {
        Some(value_text(target.get(field)).cmp(&value_text(Some(expected))))
    };
    let matches = order.is_some_and(|o| match condition {
        "!=" => o.is_ne(),
        ">" => o.is_gt(),
        "<" => o.is_lt(),
        ">=" => o.is_ge(),
        "<=" => o.is_le(),
        _ => o.is_eq(),
    });
    if matches {
        return Ok(());
    }
    let label = df
        .and_then(|f| f.label.clone())
        .unwrap_or_else(|| field.to_string());
    let expected = value_text(Some(expected));
    if ctx.doctype(doctype)?.istable {
        return throw(format!(
            "Incorrect value in row {}: {label} must be {condition} {expected}",
            int(target, "idx")
        ));
    }
    throw(format!("Incorrect value: {label} must be {condition} {expected}"))
}

/// `validate_with_previous_doc(ref)`: field dokumen harus sama dengan dokumen yang dirujuk. Retur tidak
/// membandingkan `uom` dan `conversion_factor`.
pub fn validate_with_previous_doc(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    references: &[PreviousDoc<'_>],
) -> Result<()> {
    let excluded: &[&str] = if flag(doc, "is_return") {
        &["conversion_factor", "uom"]
    } else {
        &[]
    };
    let item_doctype = format!("{doctype} Item");
    let items = all_rows(ctx, doctype, doc, Some(&item_doctype))?;
    for previous in references {
        let mut child_rows = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        for (_, row) in &items {
            let Some(name) = set(row, previous.ref_dn_field) else {
                continue;
            };
            if previous.is_child_table {
                child_rows.push((name, *row));
                if !seen.contains(&name) {
                    seen.push(name);
                } else if !previous.allow_duplicate_prev_row_id {
                    return throw(format!(
                        "Duplicate row {} with same {}",
                        int(row, "idx"),
                        previous.reference
                    ));
                }
            } else if !seen.contains(&name) {
                seen.push(name);
            }
        }
        let targets: Vec<(&str, &str, &Value)> = if previous.is_child_table {
            child_rows
                .iter()
                .map(|(name, row)| (*name, item_doctype.as_str(), *row))
                .collect()
        } else {
            seen.iter().map(|name| (*name, doctype, doc)).collect()
        };
        for (name, target_doctype, target) in targets {
            let Some(values) = record(ctx, previous.reference, name)? else {
                return throw(format!("Invalid reference {} {name}", previous.reference));
            };
            for (field, condition) in previous.compare_fields {
                let Some(expected) = values.get(*field) else {
                    continue;
                };
                if expected.is_null() || expected.as_str() == Some("") || excluded.contains(field) {
                    continue;
                }
                validate_value(ctx, target_doctype, target, field, condition, expected)?;
            }
        }
    }
    Ok(())
}

/// `is_internal_transfer` untuk dokumen penjualan dan pembelian.
fn is_internal_transfer(doctype: &str, doc: &Value) -> bool {
    let party = if matches!(doctype, "Sales Invoice" | "Delivery Note" | "Sales Order") {
        "is_internal_customer"
    } else {
        "is_internal_supplier"
    };
    flag(doc, party) && text(doc, "represents_company") == text(doc, "company")
}

/// `validate_rate_with_reference_doc([[ref_dt, ref_dn_field, ref_link_field], ...])`: "Maintain Same Rate".
pub fn validate_rate_with_reference_doc(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    references: &[(&str, &str, &str)],
) -> Result<()> {
    if doctype != "Sales Order" && is_internal_transfer(doctype, doc) {
        return Ok(());
    }
    let settings = if matches!(
        doctype,
        "Purchase Order" | "Purchase Invoice" | "Purchase Receipt"
    ) {
        "Buying Settings"
    } else {
        "Selling Settings"
    };
    let action = value_text(Some(&setting(ctx, settings, "maintain_same_rate_action")?));
    let role = value_text(Some(&setting(ctx, settings, "role_to_override_stop_action")?));
    let user = ctx.user.clone();
    let overrides = !role.is_empty() && permissions::roles(ctx, &user)?.contains(&role);
    let child = child_doctype(ctx, doctype, "items").unwrap_or_else(|| format!("{doctype} Item"));
    let places = precision(ctx, &child, "rate");

    let mut stops = Vec::new();
    for (reference, name_field, link_field) in references {
        for row in rows(doc, "items") {
            let Some(link) = set(row, link_field) else {
                continue;
            };
            let Some(source) = record(ctx, &format!("{reference} Item"), link)? else {
                continue;
            };
            let (rate, source_rate) = (float(row, "rate"), float(&source, "rate"));
            if round(ctx, rate - source_rate, places).abs() < 0.01 {
                continue;
            }
            // Rate sumber hanya disebut bila pengguna boleh membaca dokumen yang memuatnya.
            let readable = match record(ctx, reference, text(&source, "parent"))? {
                Some(Value::Object(parent)) => {
                    permissions::has_permission(ctx, reference, Perm::Read, Some(&parent))?
                }
                _ => false,
            };
            let mut message = format!(
                "Row #{}: Rate must be same as {reference}: {}",
                int(row, "idx"),
                text(row, name_field)
            );
            if readable {
                message = format!(
                    "{message} ({} / {})",
                    frappe_core::float::py_repr(rate),
                    frappe_core::float::py_repr(source_rate)
                );
            }
            if action != "Stop" {
                ctx.msgprint_with(message, "Warning", Some("orange"));
            } else if !overrides {
                stops.push(message);
            }
        }
    }
    if stops.is_empty() {
        Ok(())
    } else {
        throw(stops.join("\n"))
    }
}

/// `copy_changed_default_field`: "Set default X" yang berubah disalin ke baris tersimpan, kecuali bila update yang
/// sama mengubah baris.
fn copy_changed_default_field(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &mut Value,
    before: &Value,
    default_field: &str,
    child_table: &str,
    child_field: &str,
) -> Result<()> {
    let value = doc.get(default_field).cloned().unwrap_or(Value::Null);
    if !truthy(Some(&value)) || before.get(default_field) == Some(&value) {
        return Ok(());
    }
    let mut tables = vec![child_table];
    if default_field == "set_warehouse" {
        tables.push("packed_items");
    }
    let saved: Vec<(String, Value)> = tables
        .iter()
        .flat_map(|t| rows(before, t))
        .map(|r| {
            (
                text(r, "name").to_string(),
                r.get(child_field).cloned().unwrap_or(Value::Null),
            )
        })
        .collect();
    let previous = |row: &Value| {
        saved
            .iter()
            .find(|(name, _)| name == text(row, "name"))
            .map(|(_, v)| v.clone())
    };
    let changed = tables
        .iter()
        .flat_map(|t| rows(doc, t))
        .any(|row| previous(row).is_some_and(|v| row.get(child_field).cloned().unwrap_or(Value::Null) != v));
    if changed {
        return Ok(());
    }
    for table in tables {
        if doc.get(table).is_none() {
            continue;
        }
        if let Some(rows) = rows_mut(doc, table) {
            for row in rows {
                if previous(row).is_some()
                    && (default_field != "set_warehouse" || !flag(row, "delivered_by_supplier"))
                {
                    put(row, child_field, value.clone());
                }
            }
        }
    }
    // Simpan sudah memeriksa User Permission baris sebelum penyalinan ini.
    let row = doc.as_object().cloned();
    permissions::check(ctx, doctype, Perm::Write, row.as_ref())
}

/// `reset_default_field_value`: "Set default X" dikosongkan bila baris tidak seragam. `before` adalah dokumen
/// sebelum disimpan (`None` saat insert).
pub fn reset_default_field_value(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &mut Value,
    before: Option<&Value>,
    default_field: &str,
    child_table: &str,
    child_field: &str,
) -> Result<()> {
    if let Some(before) = before {
        copy_changed_default_field(ctx, doctype, doc, before, default_field, child_table, child_field)?;
    }
    let values: BTreeSet<Option<String>> = rows(doc, child_table)
        .iter()
        .filter(|r| default_field != "set_warehouse" || !flag(r, "delivered_by_supplier"))
        .map(|r| {
            r.get(child_field)
                .filter(|v| !v.is_null())
                .map(|v| value_text(Some(v)))
        })
        .collect();
    if values.len() > 1 {
        put(doc, default_field, Value::Null);
    }
    Ok(())
}

/// Akun piutang/hutang dan uang muka pihak harus bermata uang tagihan pihak atau mata uang company.
pub fn validate_currency_for_party_account(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<()> {
    let account_type = match doctype {
        "Customer" => "Receivable",
        "Supplier" => "Payable",
        _ => return Ok(()),
    };
    let default_currency = text(doc, "default_currency");
    for row in rows(doc, "accounts") {
        let company = text(row, "company");
        let company_currency = record(ctx, "Company", company)?
            .map_or_else(String::new, |c| text(&c, "default_currency").to_string());
        let mut currency_of = |field: &str| -> Result<String> {
            Ok(record(ctx, "Account", text(row, field))?
                .map_or_else(String::new, |a| text(&a, "account_currency").to_string()))
        };
        let party = currency_of("account")?;
        let advance = currency_of("advance_account")?;
        if !party.is_empty() && party != default_currency && party != company_currency {
            return throw(format!(
                "{account_type} Account: {} ({party}) must be in either customer billing currency: \
                 {default_currency} or Company default currency: {company_currency}",
                text(row, "account")
            ));
        }
        if !advance.is_empty() && advance != default_currency && advance != company_currency {
            return throw(format!(
                "Advance Account: {} must be in either customer billing currency: {default_currency} or Company \
                 default currency: {company_currency}",
                text(row, "advance_account")
            ));
        }
        if !party.is_empty() && !advance.is_empty() && party != advance {
            return throw(format!(
                "Both {account_type} Account: {} and Advance Account: {} must be of same currency for company: \
                 {company}",
                text(row, "account"),
                text(row, "advance_account")
            ));
        }
    }
    Ok(())
}

/// `fetch_item_details`: argumen `get_item_details` dari dokumen dan barisnya.
fn item_args(doctype: &str, doc: &Value, item: &Value) -> Value {
    let mut args = Map::new();
    let mut put_from = |key: &str, source: &Value, field: &str| {
        args.insert(key.into(), source.get(field).cloned().unwrap_or(Value::Null));
    };
    for field in [
        "item_code",
        "barcode",
        "serial_no",
        "batch_no",
        "warehouse",
        "stock_qty",
        "conversion_factor",
        "weight_per_unit",
        "uom",
        "weight_uom",
        "manufacturer",
        "stock_uom",
        "cost_center",
        "item_tax_template",
        "base_net_rate",
        "use_serial_batch_fields",
        "against_blanket_order",
        "blanket_order",
    ] {
        put_from(field, item, field);
    }
    for field in [
        "set_warehouse",
        "quotation_to",
        "supplier",
        "currency",
        "is_internal_supplier",
        "is_internal_customer",
        "conversion_rate",
        "price_list_currency",
        "plc_conversion_rate",
        "company",
        "order_type",
        "is_subcontracted",
        "ignore_pricing_rule",
        "coupon_code",
        "sales_partner",
        "return_against",
        "name",
        "tax_category",
    ] {
        put_from(field, doc, field);
    }
    put_from("campaign", doc, "utm_campaign");
    put_from("net_rate", item, "rate");
    put_from("child_doctype", item, "doctype");
    put_from("child_docname", item, "name");
    let either = |a: &str, b: &str| {
        let first = doc.get(a).filter(|v| truthy(Some(v)));
        first.or_else(|| doc.get(b)).cloned().unwrap_or(Value::Null)
    };
    args.insert("customer".into(), either("customer", "party_name"));
    args.insert(
        "price_list".into(),
        either("selling_price_list", "buying_price_list"),
    );
    let update_stock = matches!(doctype, "Purchase Invoice" | "Sales Invoice") && flag(doc, "update_stock");
    args.insert("update_stock".into(), json!(i32::from(update_stock)));
    args.insert("is_pos".into(), json!(int(doc, "is_pos")));
    args.insert("is_return".into(), json!(int(doc, "is_return")));
    args.insert(
        "pos_profile".into(),
        if flag(doc, "is_pos") {
            doc.get("pos_profile").cloned().unwrap_or(Value::Null)
        } else {
            json!("")
        },
    );
    args.insert("doctype".into(), json!(doctype));
    args.insert(
        "project".into(),
        set(item, "project")
            .or_else(|| set(doc, "project"))
            .map_or(Value::Null, Value::from),
    );
    let qty = item.get("qty").filter(|v| truthy(Some(v))).cloned();
    args.insert("qty".into(), qty.unwrap_or_else(|| json!(1)));
    Value::Object(args)
}

/// `validate_pricing_context`: pemanggil harus boleh membaca transaksi dan memilih pihaknya.
fn validate_pricing_context(ctx: &mut Ctx<'_>, args: &Value) -> Result<()> {
    let doctype = text(args, "doctype");
    if !PRICING_DOCTYPES.contains(&doctype) {
        return Err(Error::PermissionDenied("Invalid doctype".into()));
    }
    match record(ctx, doctype, text(args, "name"))? {
        Some(Value::Object(row)) => permissions::check(ctx, doctype, Perm::Read, Some(&row))?,
        _ => permissions::check(ctx, doctype, Perm::Read, None)?,
    }
    for (party_type, field) in [("Customer", "customer"), ("Supplier", "supplier")] {
        if let Some(Value::Object(party)) = record(ctx, party_type, text(args, field))? {
            permissions::check(ctx, party_type, Perm::Select, Some(&party))?;
        }
    }
    Ok(())
}

/// `reset_pricing_rule_values`: margin dari Pricing Rule item sebelumnya dikosongkan.
fn reset_pricing_rule_margin(ctx: &mut Ctx<'_>, item: &mut Value) -> Result<()> {
    let applied = text(item, "pricing_rules").to_string();
    let names: Vec<String> = if applied.starts_with('[') {
        serde_json::from_str(&applied).unwrap_or_default()
    } else {
        applied.split(',').map(str::to_string).collect()
    };
    for name in names {
        let Some(rule) = record(ctx, "Pricing Rule", &name)? else {
            continue;
        };
        if text(&rule, "price_or_product_discount") == "Price"
            && matches!(text(&rule, "margin_type"), "Percentage" | "Amount")
        {
            put(item, "margin_rate_or_amount", 0.0);
            put(item, "margin_type", Value::Null);
        }
    }
    Ok(())
}

/// `set_item_rate_and_discounts`: rate blanket order atau price list, lalu margin dan diskon.
fn set_item_rate(ctx: &Ctx<'_>, doctype: &str, child: &str, doc: &Value, item: &mut Value, details: &Value) {
    let list_places = precision(ctx, child, "price_list_rate");
    let blanket = float(item, "blanket_order_rate");
    let base = if BLANKET_RATE_DOCTYPES.contains(&doctype) && blanket != 0.0 {
        let conversion = float(item, "conversion_factor");
        let conversion = if conversion == 0.0 { 1.0 } else { conversion };
        round(ctx, blanket * conversion, list_places)
    } else {
        float(details, "price_list_rate")
    };
    let margin = float(item, "margin_rate_or_amount");
    let with_margin = if text(item, "margin_type") == "Percentage" {
        base + base * (margin / 100.0)
    } else {
        base + margin
    };
    put(item, "rate_with_margin", with_margin);
    put(
        item,
        "base_rate_with_margin",
        with_margin * float(doc, "conversion_rate"),
    );
    let places = precision(ctx, child, "rate");
    let mut rate = round(ctx, with_margin, places);
    let percent = float(item, "discount_percentage");
    if percent != 0.0 {
        put(item, "discount_amount", with_margin * percent / 100.0);
    }
    let discount = float(item, "discount_amount");
    if discount != 0.0 {
        rate = round(ctx, with_margin - discount, places);
    }
    put(item, "rate", rate);
}

/// `handle_internal_parties`: transaksi antar perusahaan memakai rate valuasi bila diatur, selain itu price list.
fn handle_internal_parties(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    child: &str,
    doc: &Value,
    item: &mut Value,
) -> Result<()> {
    let internal = flag(doc, "is_internal_customer") || flag(doc, "is_internal_supplier");
    if internal
        && setting_flag(
            ctx,
            "Accounts Settings",
            "fetch_valuation_rate_for_internal_transaction",
        )?
    {
        let conversion = float(item, "conversion_factor");
        let stock_qty = float(item, "qty") * conversion;
        let outgoing = flag(doc, "is_internal_customer") && !flag(doc, "is_return");
        let warehouse_field = if matches!(doctype, "Purchase Receipt" | "Purchase Invoice") {
            "from_warehouse"
        } else {
            "warehouse"
        };
        let (date_field, time_field) = if matches!(doctype, "Purchase Order" | "Sales Order") {
            ("transaction_date", "transaction_time")
        } else {
            ("posting_date", "posting_time")
        };
        let day = date(doc, date_field).unwrap_or_else(|| ctx.now().date());
        let time = NaiveTime::parse_from_str(text(doc, time_field), "%H:%M:%S%.f").ok();
        let qty = if outgoing { -stock_qty } else { stock_qty };
        let warehouse = text(item, warehouse_field).to_string();
        let code = text(item, "item_code").to_string();
        let rate = outgoing_rate(
            ctx,
            &code,
            &warehouse,
            text(doc, "company"),
            posting_datetime(day, time),
            qty,
        )?;
        put(item, "rate", rate * conversion);
        return Ok(());
    }
    let list_rate = float(item, "price_list_rate");
    let percent = float(item, "discount_percentage");
    if list_rate != 0.0 && percent != 0.0 {
        let places = precision(ctx, child, "rate");
        put(
            item,
            "rate",
            round(ctx, list_rate * (1.0 - percent / 100.0), places),
        );
    }
    Ok(())
}

/// `add_taxes_from_item_template`: akun pajak template item yang belum ada ditambahkan dengan rate 0.
fn add_taxes_from_template(ctx: &mut Ctx<'_>, doc: &mut Value, details: &Value) -> Result<()> {
    let raw = text(details, "item_tax_rate");
    if raw.is_empty() || !setting_flag(ctx, "Accounts Settings", "add_taxes_from_item_tax_template")? {
        return Ok(());
    }
    let taxes: Map<String, Value> = serde_json::from_str(raw)?;
    for (head, rate) in taxes {
        if rate.as_str() == Some(NOT_APPLICABLE_TAX)
            || rows(doc, "taxes").iter().any(|t| text(t, "account_head") == head)
        {
            continue;
        }
        let description =
            record(ctx, "Account", &head)?.map_or_else(String::new, |a| text(&a, "account_name").to_string());
        let mut row = Map::new();
        row.insert("charge_type".into(), json!("On Net Total"));
        row.insert("account_head".into(), json!(head));
        row.insert("description".into(), json!(description));
        row.insert("rate".into(), json!(0));
        append(doc, "taxes", row);
    }
    Ok(())
}

/// `add_free_item`: baris gratis diperbarui atau ditambahkan.
fn add_free_items(ctx: &mut Ctx<'_>, doc: &mut Value, parentfield: &str, details: &Value) {
    let free = rows(details, "free_item_data");
    if free.is_empty() {
        return;
    }
    let mut shared = vec!["expense_account".to_string(), "income_account".to_string()];
    if ctx.registry.has("Accounting Dimension") {
        if let Ok(found) = ctx.store.find("Accounting Dimension", &[]) {
            shared.extend(
                found
                    .iter()
                    .filter_map(|r| r.get("fieldname").and_then(Value::as_str).map(str::to_string)),
            );
        }
    }
    let first = rows(doc, parentfield).first().cloned().unwrap_or(Value::Null);
    for item in free {
        let Some(item) = item.as_object() else {
            continue;
        };
        let same = |r: &Value| {
            flag(r, "is_free_item")
                && r.get("item_code") == item.get("item_code")
                && r.get("pricing_rules") == item.get("pricing_rules")
        };
        if !rows(doc, parentfield).iter().any(same) {
            append(doc, parentfield, Map::new());
            if let Some(row) = rows_mut(doc, parentfield).and_then(|r| r.last_mut()) {
                for (k, v) in item {
                    put(row, k, v.clone());
                }
                for field in &shared {
                    if let Some(v) = first.get(field) {
                        put(row, field, v.clone());
                    }
                }
            }
            continue;
        }
        if let Some(row) = rows_mut(doc, parentfield).and_then(|r| r.iter_mut().find(|r| same(r))) {
            for (k, v) in item {
                put(row, k, v.clone());
            }
            for field in &shared {
                if let Some(v) = first.get(field) {
                    put(row, field, v.clone());
                }
            }
        }
    }
}

/// `conversion_factor`: qty satuan stok, berat, dan rate per satuan stok.
fn apply_conversion(ctx: &Ctx<'_>, doctype: &str, child: &str, doc: &mut Value, item: &mut Value) {
    if !has_field(ctx, child, "stock_qty") {
        return;
    }
    let conversion = float(item, "conversion_factor");
    let places = precision(ctx, child, "stock_qty");
    let stock_qty = round(ctx, float(item, "qty") * conversion, places);
    put(item, "stock_qty", stock_qty);
    if doctype != "Material Request" {
        let weight = stock_qty * float(item, "weight_per_unit");
        put(item, "total_weight", weight);
        let idx = int(item, "idx");
        let others: f64 = rows(doc, "items")
            .iter()
            .filter(|r| int(r, "idx") != idx)
            .map(|r| float(r, "total_weight"))
            .sum();
        put(doc, "total_net_weight", others + weight);
    }
    let rate = float(item, "rate");
    if rate != 0.0 && conversion != 0.0 {
        put(item, "stock_uom_rate", rate / conversion);
    }
}

fn replace_row(doc: &mut Value, parentfield: &str, idx: i64, item: Value) {
    if let Some(row) =
        rows_mut(doc, parentfield).and_then(|rows| rows.iter_mut().find(|r| int(r, "idx") == idx))
    {
        *row = item;
    }
}

/// `TransactionBase.process_item_selection(item_idx, reset_item_details, parentfield)`: mengisi baris item
/// terpilih di `doc` (detail item, harga, pajak, barang gratis) lalu menghitung ulang total.
pub fn process_item_selection(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value, args: &Value) -> Result<()> {
    let idx = int(args, "item_idx");
    let parentfield = set(args, "parentfield").unwrap_or("items");
    let Some(child) = child_doctype(ctx, doctype, parentfield) else {
        return throw(format!("{parentfield} is not a child table of {doctype}"));
    };
    let Some(mut item) = rows(doc, parentfield)
        .iter()
        .find(|r| int(r, "idx") == idx)
        .cloned()
    else {
        return Ok(());
    };
    if text(&item, "item_code").is_empty() {
        return Ok(());
    }
    if flag(args, "reset_item_details") {
        reset_pricing_rule_margin(ctx, &mut item)?;
        for field in [
            "weight_per_unit",
            "weight_uom",
            "uom",
            "conversion_factor",
            "barcode",
            "pricing_rules",
        ] {
            put(&mut item, field, Value::Null);
        }
    }
    let request = item_args(doctype, doc, &item);
    validate_pricing_context(ctx, &request)?;
    let details = get_item_details(ctx, &request, Some(&*doc), true)?;
    if let Some(values) = details.as_object() {
        for (key, value) in values {
            if has_field(ctx, &child, key) {
                put(&mut item, key, value.clone());
            }
        }
    }
    replace_row(doc, parentfield, idx, item.clone());
    if doctype == "Request for Quotation" {
        return Ok(());
    }
    set_item_rate(ctx, doctype, &child, doc, &mut item, &details);
    add_taxes_from_template(ctx, doc, &details)?;
    replace_row(doc, parentfield, idx, item.clone());
    add_free_items(ctx, doc, parentfield, &details);
    // Barang gratis bisa memperbarui baris terpilih; ambil lagi sebelum diubah.
    let Some(mut item) = rows(doc, parentfield)
        .iter()
        .find(|r| int(r, "idx") == idx)
        .cloned()
    else {
        return Ok(());
    };
    handle_internal_parties(ctx, doctype, &child, doc, &mut item)?;
    apply_conversion(ctx, doctype, &child, doc, &mut item);
    replace_row(doc, parentfield, idx, item);
    let currency = record(ctx, "Company", text(doc, "company"))?
        .map_or_else(String::new, |c| text(&c, "default_currency").to_string());
    crate::apply::calculate_value(ctx, doctype, &currency, doc)
}

/// Mendaftarkan `run_doc_method(..., "process_item_selection")` untuk DocType transaksi yang dilayani Rust;
/// selain itu permintaan tetap diteruskan ke Python.
pub fn register(reg: &mut Registry) -> &mut Registry {
    for doctype in PRICING_DOCTYPES {
        if reg.resource(doctype).is_none() {
            continue;
        }
        reg.doc_method(
            doctype,
            "process_item_selection",
            DocMethod::new(move |ctx: &mut Ctx<'_>, row: &mut Row, args: Value| {
                let mut doc = Value::Object(std::mem::take(row));
                let result = process_item_selection(ctx, doctype, &mut doc, &args);
                if let Value::Object(doc) = doc {
                    *row = doc;
                }
                result.map(|()| Value::Null)
            }),
        );
    }
    reg
}
