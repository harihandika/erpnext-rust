//! Pemetaan dokumen CRM ke dokumen modul lain (`get_mapped_doc`): CRM-06-001, 06-003 sampai 06-008.
//!
//! Hasilnya baris dokumen baru yang belum disimpan. DocType tujuan milik modul di lapisan atas, jadi dipakai
//! lewat namanya dan modul itu harus terdaftar. Belum: `set_missing_values` dan `calculate_taxes_and_totals`
//! dokumen tujuan (controller `erp_transactions`), serta template pajak bawaan.

use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::Value;
use frappe_core::permissions::{self, Perm};
use frappe_core::schema::is_dynamic_default;
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Result, defaults, document};

use crate::lead::{linked_address_and_contact, validate_lead_is_enabled};
use crate::util::{find, get_row, map_fields, text, throw};
use crate::{Lead, Opportunity, Prospect};

/// Dokumen baru `doctype` dengan default statis.
fn new_row(ctx: &Ctx<'_>, doctype: &str) -> Result<Row> {
    let meta = ctx.doctype(doctype)?;
    let mut row = Row::new();
    row.insert("doctype".into(), Value::from(doctype));
    row.insert("docstatus".into(), Value::from(0));
    for field in meta.value_fields() {
        let Some(default) = field.default.as_deref().filter(|d| !d.is_empty()) else {
            continue;
        };
        if default == "Today" || default == "today" {
            row.insert(field.fieldname.clone(), Value::from(ctx.now().date().to_string()));
        } else if !is_dynamic_default(default) {
            row.insert(field.fieldname.clone(), Value::from(default));
        }
    }
    Ok(row)
}

/// Sumber (dengan baris anak) setelah cek permission baca, dan permission buat tujuan.
fn source_row(ctx: &mut Ctx<'_>, doctype: &str, name: &str, target: &str) -> Result<Row> {
    let meta = ctx.doctype(doctype)?;
    let source = document::load(ctx, meta, name)?.ok_or_else(|| Error::not_found(doctype, name))?;
    permissions::check(ctx, doctype, Perm::Read, Some(&source))?;
    permissions::check(ctx, target, Perm::Create, None)?;
    Ok(source)
}

/// Buang kunci yang bukan field tujuan.
fn keep_fields(ctx: &Ctx<'_>, doctype: &str, row: &mut Row) -> Result<()> {
    let meta = ctx.doctype(doctype)?;
    row.retain(|key, _| key == "doctype" || key == "docstatus" || meta.field(key).is_some());
    Ok(())
}

fn mapped(
    ctx: &mut Ctx<'_>,
    source_doctype: &str,
    source: &Row,
    target: &str,
    field_map: &[(&str, &str)],
) -> Result<Row> {
    let mut row = new_row(ctx, target)?;
    map_fields(ctx, source_doctype, source, &mut row, target, field_map)?;
    keep_fields(ctx, target, &mut row)?;
    Ok(row)
}

/// Baris anak `items` sumber menjadi baris `target`.
fn mapped_items(
    ctx: &mut Ctx<'_>,
    source: &Row,
    source_doctype: &str,
    target: &str,
    field_map: &[(&str, &str)],
) -> Result<Vec<Row>> {
    let rows = source
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in rows.iter().filter_map(Value::as_object) {
        let mut row = new_row(ctx, target)?;
        map_fields(ctx, source_doctype, item, &mut row, target, field_map)?;
        keep_fields(ctx, target, &mut row)?;
        out.push(row);
    }
    Ok(out)
}

fn with_items(row: &mut Row, items: Vec<Row>) {
    row.insert(
        "items".into(),
        Value::Array(items.into_iter().map(Value::Object).collect()),
    );
}

fn set(row: &mut Row, key: &str, value: impl Into<Value>) {
    row.insert(key.into(), value.into());
}

fn default_customer_group(ctx: &mut Ctx<'_>, row: &mut Row) -> Result<()> {
    if !text(row, "customer_group").is_empty() {
        return Ok(());
    }
    if let Some(group) = defaults::get_default(ctx, "Customer Group", "__default")? {
        set(row, "customer_group", group);
    }
    Ok(())
}

/// `lead/mapper.py::make_customer` (Lead -> Customer).
pub fn lead_to_customer(ctx: &mut Ctx<'_>, lead: &str) -> Result<Row> {
    validate_lead_is_enabled(ctx, lead, "Customer")?;
    let source = source_row(ctx, Lead::DOCTYPE, lead, "Customer")?;
    let mut target = mapped(
        ctx,
        Lead::DOCTYPE,
        &source,
        "Customer",
        &[
            ("name", "lead_name"),
            ("company_name", "customer_name"),
            ("contact_no", "phone_1"),
            ("fax", "fax_1"),
        ],
    )?;
    target.remove("disabled");
    let company = text(&source, "company_name");
    if company.is_empty() {
        set(&mut target, "customer_type", "Individual");
        set(&mut target, "customer_name", text(&source, "lead_name"));
    } else {
        set(&mut target, "customer_type", "Company");
        set(&mut target, "customer_name", company);
    }
    default_customer_group(ctx, &mut target)?;
    let (address, contact) = linked_address_and_contact(ctx, Lead::DOCTYPE, lead)?;
    if let Some(address) = address {
        set(&mut target, "customer_primary_address", address);
    }
    if let Some(contact) = contact {
        set(&mut target, "customer_primary_contact", contact);
    }
    Ok(target)
}

/// `lead/mapper.py::make_quotation` (Lead -> Quotation).
pub fn lead_to_quotation(ctx: &mut Ctx<'_>, lead: &str) -> Result<Row> {
    validate_lead_is_enabled(ctx, lead, "Quotation")?;
    let source = source_row(ctx, Lead::DOCTYPE, lead, "Quotation")?;
    let mut target = mapped(
        ctx,
        Lead::DOCTYPE,
        &source,
        "Quotation",
        &[("name", "party_name")],
    )?;
    let (address, contact) = linked_address_and_contact(ctx, Lead::DOCTYPE, lead)?;
    if let Some(address) = address {
        set(&mut target, "customer_address", address);
    }
    if let Some(contact) = contact {
        set(&mut target, "contact_person", contact);
    }
    set(&mut target, "quotation_to", "Lead");
    Ok(target)
}

/// Kurs `from` ke mata uang perusahaan pada `date`; 1 bila sama atau tidak ditemukan datanya.
fn conversion_rate(ctx: &mut Ctx<'_>, company: &str, currency: &str, date: &str) -> Result<Value> {
    let base = get_row(ctx, "Company", company)?
        .map(|r| text(&r, "default_currency").to_string())
        .unwrap_or_default();
    if currency.is_empty() || base.is_empty() || currency == base {
        return Ok(Value::from(1));
    }
    let mut rates = find(
        ctx,
        "Currency Exchange",
        &[
            ("from_currency", Value::from(currency)),
            ("to_currency", Value::from(base.as_str())),
        ],
    )?;
    rates.retain(|r| date.is_empty() || text(r, "date").get(..10).unwrap_or("") <= date);
    rates.sort_by(|a, b| text(b, "date").cmp(text(a, "date")));
    Ok(rates
        .first()
        .and_then(|r| r.get("exchange_rate").cloned())
        .unwrap_or_else(|| Value::from(0)))
}

/// `opportunity/mapper.py::make_quotation` (Opportunity -> Quotation).
pub fn opportunity_to_quotation(ctx: &mut Ctx<'_>, opportunity: &str) -> Result<Row> {
    let source = source_row(ctx, Opportunity::DOCTYPE, opportunity, "Quotation")?;
    let mut target = mapped(
        ctx,
        Opportunity::DOCTYPE,
        &source,
        "Quotation",
        &[("opportunity_from", "quotation_to")],
    )?;
    let items = mapped_items(
        ctx,
        &source,
        "Opportunity Item",
        "Quotation Item",
        &[
            ("parent", "prevdoc_docname"),
            ("parenttype", "prevdoc_doctype"),
            ("uom", "stock_uom"),
        ],
    )?;
    let company = text(&target, "company").to_string();
    let currency = text(&target, "currency").to_string();
    let date = text(&target, "transaction_date").to_string();
    let rate = conversion_rate(ctx, &company, &currency, &date)?;
    set(&mut target, "conversion_rate", rate);
    if items.is_empty() {
        set(&mut target, "opportunity", opportunity);
    }
    with_items(&mut target, items);
    Ok(target)
}

/// `get_conversion_factor` sederhana: 1 untuk UOM stok, jika tidak dari `UOM Conversion Detail` item.
fn conversion_factor(ctx: &mut Ctx<'_>, item: &str, uom: &str) -> Result<Value> {
    let rows = find(
        ctx,
        "UOM Conversion Detail",
        &[("parent", Value::from(item)), ("uom", Value::from(uom))],
    )?;
    Ok(rows
        .first()
        .and_then(|r| r.get("conversion_factor").cloned())
        .unwrap_or_else(|| Value::from(1)))
}

/// `make_request_for_quotation` (Opportunity -> Request for Quotation).
pub fn opportunity_to_request_for_quotation(ctx: &mut Ctx<'_>, opportunity: &str) -> Result<Row> {
    let doctype = "Request for Quotation";
    let source = source_row(ctx, Opportunity::DOCTYPE, opportunity, doctype)?;
    let mut target = mapped(ctx, Opportunity::DOCTYPE, &source, doctype, &[])?;
    let mut items = mapped_items(
        ctx,
        &source,
        "Opportunity Item",
        "Request for Quotation Item",
        &[
            ("name", "opportunity_item"),
            ("parent", "opportunity"),
            ("uom", "uom"),
        ],
    )?;
    for item in &mut items {
        let code = text(item, "item_code").to_string();
        let uom = text(item, "uom").to_string();
        let factor = conversion_factor(ctx, &code, &uom)?;
        set(item, "conversion_factor", factor);
    }
    with_items(&mut target, items);
    Ok(target)
}

/// `make_supplier_quotation` (Opportunity -> Supplier Quotation).
pub fn opportunity_to_supplier_quotation(ctx: &mut Ctx<'_>, opportunity: &str) -> Result<Row> {
    let doctype = "Supplier Quotation";
    let source = source_row(ctx, Opportunity::DOCTYPE, opportunity, doctype)?;
    let mut target = mapped(
        ctx,
        Opportunity::DOCTYPE,
        &source,
        doctype,
        &[("name", "opportunity")],
    )?;
    let items = mapped_items(
        ctx,
        &source,
        "Opportunity Item",
        "Supplier Quotation Item",
        &[("uom", "stock_uom")],
    )?;
    with_items(&mut target, items);
    Ok(target)
}

/// `opportunity/mapper.py::make_customer` (Opportunity -> Customer).
pub fn opportunity_to_customer(ctx: &mut Ctx<'_>, opportunity: &str) -> Result<Row> {
    let source = source_row(ctx, Opportunity::DOCTYPE, opportunity, "Customer")?;
    let from = text(&source, "opportunity_from");
    let party = text(&source, "party_name");
    if from == "Customer" {
        return throw(format!(
            "Opportunity {} is already for a Customer",
            crate::util::bold(opportunity)
        ));
    }
    let mut existing = find(ctx, "Customer", &[("opportunity_name", Value::from(opportunity))])?;
    if existing.is_empty() && from == "Lead" {
        existing = find(ctx, "Customer", &[("lead_name", Value::from(party))])?;
    }
    if let Some(customer) = existing.first() {
        return throw(format!(
            "Customer {} already exists for this Opportunity",
            text(customer, "name")
        ));
    }
    let mut target = mapped(
        ctx,
        Opportunity::DOCTYPE,
        &source,
        "Customer",
        &[
            ("currency", "default_currency"),
            ("customer_name", "customer_name"),
        ],
    )?;
    set(&mut target, "opportunity_name", opportunity);
    if from == "Lead" {
        set(&mut target, "lead_name", party);
    }
    Ok(target)
}

/// `prospect.py::make_customer` (Prospect -> Customer).
pub fn prospect_to_customer(ctx: &mut Ctx<'_>, prospect: &str) -> Result<Row> {
    let source = source_row(ctx, Prospect::DOCTYPE, prospect, "Customer")?;
    if !find(ctx, "Customer", &[("prospect_name", Value::from(prospect))])?.is_empty() {
        return throw(format!(
            "Prospect {} is already converted to a Customer",
            crate::util::bold(prospect)
        ));
    }
    let mut target = mapped(
        ctx,
        Prospect::DOCTYPE,
        &source,
        "Customer",
        &[
            ("company_name", "customer_name"),
            ("currency", "default_currency"),
            ("fax", "fax"),
        ],
    )?;
    set(&mut target, "customer_type", "Company");
    set(&mut target, "prospect_name", prospect);
    let group = text(&source, "customer_group");
    if !group.is_empty() {
        set(&mut target, "customer_group", group);
    }
    default_customer_group(ctx, &mut target)?;
    // Satu-satunya Lead ikut dikonversi bersama Prospect.
    let leads = source.get("leads").and_then(Value::as_array);
    if let Some([Value::Object(only)]) = leads.map(Vec::as_slice) {
        let lead = text(only, "lead");
        if !lead.is_empty() && find(ctx, "Customer", &[("lead_name", Value::from(lead))])?.is_empty() {
            set(&mut target, "lead_name", lead);
        }
    }
    Ok(target)
}
