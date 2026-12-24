//! Mapper dokumen Stock (STK-06-002 sampai STK-06-015): dokumen sumber dipetakan menjadi draf dokumen tujuan yang
//! belum disimpan, sebagai JSON. Port `get_mapped_doc` di `delivery_note/mapper.py`, `material_request/mapper.py`,
//! `purchase_receipt/mapper.py`, `stock_entry.make_stock_in_entry`, dan
//! `quality_inspection.make_quality_inspection`.
//!
//! Belum: `target_doc` (menggabungkan beberapa sumber), `filtered_children`, payment terms, transaksi antar
//! perusahaan (STK-06-001), nomor seri retur pada Installation Note, dan bundle beberapa batch pada Stock Entry
//! dari Purchase Receipt.

use std::collections::HashMap;

use erp_transactions::set_missing::set_missing_values;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::method::Method;
use frappe_core::num::{cint, flt};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Perm, Registry, Result, permissions};

use crate::common::{decimal, flag, float, number, row_of, text, throw};
use crate::{PickList, packing_slip};

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(flt(v)))
}

fn value(qty: f64) -> Value {
    number(decimal(qty))
}

fn put(row: &mut Row, key: &str, v: impl Into<Value>) {
    row.insert(key.to_string(), v.into());
}

fn copy(row: &mut Row, source: &Row, from: &str, to: &str) {
    match source.get(from) {
        Some(v) if !v.is_null() && v.as_str() != Some("") => {
            row.insert(to.to_string(), v.clone());
        }
        _ => {}
    }
}

fn require(ctx: &mut Ctx<'_>, doctype: &str, ptype: Perm, doc: Option<&Row>) -> Result<()> {
    if ctx.flags.ignore_permissions {
        return Ok(());
    }
    permissions::check(ctx, doctype, ptype, doc)
}

/// Dokumen sumber (dengan izin baca) dan izin membuat tujuan.
fn source(ctx: &mut Ctx<'_>, doctype: &str, name: &str, target: &str) -> Result<Row> {
    let Some(row) = store::get(ctx.store, doctype, name)? else {
        return throw(format!("{doctype} {name} not found"));
    };
    require(ctx, doctype, Perm::Read, Some(&row))?;
    require(ctx, target, Perm::Create, None)?;
    Ok(row)
}

fn submitted(doc: &Row, doctype: &str) -> Result<()> {
    if doc.get("docstatus").map_or(0, |v| cint(v, 0)) == 1 {
        return Ok(());
    }
    throw(format!("{doctype} {} must be submitted", text(doc, "name")))
}

fn children(ctx: &mut Ctx<'_>, child: &str, parent: &str, parentfield: &str) -> Result<Vec<Row>> {
    if !ctx.registry.has(child) {
        return Ok(Vec::new());
    }
    let filters = [
        ("parent", Value::from(parent)),
        ("parentfield", Value::from(parentfield)),
    ];
    let mut rows = ctx.store.find(child, &filters)?;
    rows.sort_by_key(|r| r.get("idx").map_or(0, |v| cint(v, 0)));
    Ok(rows)
}

/// Field bernama sama yang boleh disalin (bukan `no_copy`, bukan tabel), lalu `field_map`.
fn mapped(ctx: &Ctx<'_>, from: &Row, target: &str, field_map: &[(&str, &str)]) -> Result<Row> {
    let meta = ctx.registry.get(target)?;
    let mut row = Row::new();
    put(&mut row, "doctype", target);
    for field in &meta.fields {
        if field.no_copy || field.fieldtype.is_table() || !field.fieldtype.stores_value() {
            continue;
        }
        copy(&mut row, from, &field.fieldname, &field.fieldname);
    }
    for (source_field, target_field) in field_map {
        copy(&mut row, from, source_field, target_field);
    }
    put(&mut row, "docstatus", 0);
    Ok(row)
}

fn with_table(mut doc: Row, field: &str, mut rows: Vec<Row>) -> Row {
    for (idx, row) in (1_i64..).zip(rows.iter_mut()) {
        put(row, "idx", idx);
    }
    put(
        &mut doc,
        field,
        Value::Array(rows.into_iter().map(Value::Object).collect()),
    );
    doc
}

fn require_items(rows: &[Row], message: &str) -> Result<()> {
    if rows.is_empty() {
        return throw(message);
    }
    Ok(())
}

/// `set_missing_values` mesin transaksi, bila pihaknya ada.
fn fill_party(ctx: &mut Ctx<'_>, doctype: &str, doc: Row, party_type: &str, field: &str) -> Result<Row> {
    let party = text(&doc, field).to_string();
    if !ctx.registry.has(party_type) || store::get(ctx.store, party_type, &party)?.is_none() {
        return Ok(doc);
    }
    let mut json = Value::Object(doc);
    set_missing_values(ctx, doctype, &mut json, false)?;
    match json {
        Value::Object(row) => Ok(row),
        _ => Ok(Row::new()),
    }
}

/// Qty retur per baris sumber dari dokumen retur submit, dalam UOM baris sumber.
pub(crate) fn returned_qty(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    source_name: &str,
    detail_field: &str,
) -> Result<HashMap<String, f64>> {
    let child = format!("{doctype} Item");
    let filters = [
        ("return_against", Value::from(source_name)),
        ("is_return", Value::from(1)),
        ("docstatus", Value::from(1)),
    ];
    let mut out: HashMap<String, f64> = HashMap::new();
    for doc in ctx.store.find(doctype, &filters)? {
        for row in children(ctx, &child, text(&doc, "name"), "items")? {
            let detail = text(&row, detail_field).to_string();
            if detail.is_empty() || num(&row, "qty") > 0.0 {
                continue;
            }
            let original = row_of(ctx, &child, &detail)?;
            let factor = match num(&original, "conversion_factor") {
                f if f != 0.0 => f,
                _ => 1.0,
            };
            *out.entry(detail).or_default() +=
                num(&row, "qty").abs() * num(&row, "conversion_factor") / factor;
        }
    }
    Ok(out)
}

/// `make_packing_slip`: Delivery Note draf → Packing Slip.
pub fn make_packing_slip(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    let note = source(ctx, "Delivery Note", source_name, "Packing Slip")?;
    if num(&note, "docstatus") != 0.0 {
        return throw("A Packing Slip can only be created for a Draft Delivery Note.");
    }
    let mut doc = mapped(
        ctx,
        &note,
        "Packing Slip",
        &[("name", "delivery_note"), ("letter_head", "letter_head")],
    )?;
    let mut rows = Vec::new();
    for item in children(ctx, "Delivery Note Item", source_name, "items")? {
        let pending = num(&item, "qty") - num(&item, "packed_qty");
        if flag(&item, "is_product_bundle") || flag(&item, "closed") || pending <= 0.0 {
            continue;
        }
        let mut row = mapped(
            ctx,
            &item,
            "Packing Slip Item",
            &[("uom", "stock_uom"), ("name", "dn_detail")],
        )?;
        put(&mut row, "qty", value(pending));
        rows.push(row);
    }
    require_items(&rows, "All items have already been packed")?;
    let next = packing_slip::recommended_case_no(ctx, source_name)?;
    put(&mut doc, "from_case_no", next);
    Ok(with_table(doc, "items", rows))
}

/// `make_delivery_trip`: Delivery Note → Delivery Trip berisi satu Delivery Stop.
pub fn make_delivery_trip(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    let note = source(ctx, "Delivery Note", source_name, "Delivery Trip")?;
    if num(&note, "docstatus") > 1.5 {
        return throw(format!("Delivery Note {source_name} is cancelled"));
    }
    let mut stop = mapped(
        ctx,
        &note,
        "Delivery Stop",
        &[
            ("name", "delivery_note"),
            ("contact_person", "contact"),
            ("contact_display", "customer_contact"),
        ],
    )?;
    let address = ["shipping_address_name", "customer_address"];
    if let Some(field) = address.iter().find(|f| !text(&note, f).is_empty()) {
        copy(&mut stop, &note, field, "address");
    }
    let display = ["shipping_address", "address_display"];
    if let Some(field) = display.iter().find(|f| !text(&note, f).is_empty()) {
        copy(&mut stop, &note, field, "customer_address");
    }
    let mut trip = Row::new();
    put(&mut trip, "doctype", "Delivery Trip");
    put(&mut trip, "docstatus", 0);
    copy(&mut trip, &note, "company", "company");
    Ok(with_table(trip, "delivery_stops", vec![stop]))
}

/// `make_installation_note`: Delivery Note submit → Installation Note.
pub fn make_installation_note(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    let note = source(ctx, "Delivery Note", source_name, "Installation Note")?;
    submitted(&note, "Delivery Note")?;
    let returned = returned_qty(ctx, "Delivery Note", source_name, "dn_detail")?;
    let doc = mapped(ctx, &note, "Installation Note", &[])?;
    let mut rows = Vec::new();
    for item in children(ctx, "Delivery Note Item", source_name, "items")? {
        let kept = num(&item, "qty") - returned.get(text(&item, "name")).copied().unwrap_or(0.0);
        if num(&item, "installed_qty") >= kept || flag(&item, "closed") {
            continue;
        }
        let mut row = mapped(
            ctx,
            &item,
            "Installation Note Item",
            &[
                ("name", "prevdoc_detail_docname"),
                ("parent", "prevdoc_docname"),
                ("parenttype", "prevdoc_doctype"),
            ],
        )?;
        put(&mut row, "qty", value(kept - num(&item, "installed_qty")));
        row.remove("serial_and_batch_bundle");
        let (serials, _) = bundle_contents(ctx, &item)?;
        if !serials.is_empty() {
            put(&mut row, "serial_no", serials.join("\n"));
        }
        rows.push(row);
    }
    Ok(with_table(doc, "items", rows))
}

/// Nomor seri dan batch yang dibawa satu baris (lewat bundle, atau field lamanya).
fn bundle_contents(ctx: &mut Ctx<'_>, row: &Row) -> Result<(Vec<String>, Vec<String>)> {
    let bundle = text(row, "serial_and_batch_bundle");
    let mut serials = Vec::new();
    let mut batches: Vec<String> = Vec::new();
    if bundle.is_empty() {
        serials = text(row, "serial_no")
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        if !text(row, "batch_no").is_empty() {
            batches.push(text(row, "batch_no").to_string());
        }
        return Ok((serials, batches));
    }
    for entry in children(ctx, "Serial and Batch Entry", bundle, "entries")? {
        let serial = text(&entry, "serial_no");
        if !serial.is_empty() {
            let row = row_of(ctx, "Serial No", serial)?;
            let number = text(&row, "serial_no");
            serials.push(if number.is_empty() { serial } else { number }.to_string());
        }
        let batch = text(&entry, "batch_no");
        if !batch.is_empty() && !batches.iter().any(|b| b == batch) {
            batches.push(batch.to_string());
        }
    }
    Ok((serials, batches))
}

/// `make_shipment`: Delivery Note submit (bukan retur) → Shipment.
pub fn make_shipment(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    let note = source(ctx, "Delivery Note", source_name, "Shipment")?;
    submitted(&note, "Delivery Note")?;
    if flag(&note, "is_return") {
        return throw("A Shipment cannot be created for a return Delivery Note");
    }
    let mut doc = mapped(
        ctx,
        &note,
        "Shipment",
        &[
            ("base_grand_total", "value_of_goods"),
            ("company", "pickup_company"),
            ("company_address", "pickup_address_name"),
            ("company_address_display", "pickup_address"),
            ("customer", "delivery_customer"),
            ("contact_person", "delivery_contact_name"),
            ("contact_email", "delivery_contact_email"),
        ],
    )?;
    let user = ctx.user.clone();
    let info = row_of(ctx, "User", &user)?;
    let mut pickup = text(&info, "full_name").to_string();
    let phone = text(&info, "phone");
    let mobile = if phone.is_empty() {
        text(&info, "mobile_no")
    } else {
        ""
    };
    for part in [text(&info, "email"), phone, mobile] {
        if !part.is_empty() {
            pickup.push_str("<br>");
            pickup.push_str(part);
        }
    }
    copy(&mut doc, &info, "email", "pickup_contact_email");
    put(&mut doc, "pickup_contact", pickup);
    put(&mut doc, "pickup_contact_person", user);
    let contact = text(&note, "contact_person");
    if !contact.is_empty() {
        let row = if ctx.registry.has("Contact") {
            row_of(ctx, "Contact", contact)?
        } else {
            Row::new()
        };
        let mut display = text(&note, "contact_display").to_string();
        if display.is_empty() {
            display = contact.to_string();
            let phone = text(&row, "phone");
            let mobile = if phone.is_empty() {
                text(&row, "mobile_no")
            } else {
                ""
            };
            for part in [text(&row, "email_id"), phone, mobile] {
                if !part.is_empty() {
                    display.push_str("<br>");
                    display.push_str(part);
                }
            }
        }
        put(&mut doc, "delivery_contact_name", contact);
        copy(&mut doc, &row, "email_id", "delivery_contact_email");
        put(&mut doc, "delivery_contact", display);
    }
    if !text(&note, "shipping_address_name").is_empty() {
        copy(&mut doc, &note, "shipping_address_name", "delivery_address_name");
        copy(&mut doc, &note, "shipping_address", "delivery_address");
    } else if !text(&note, "customer_address").is_empty() {
        copy(&mut doc, &note, "customer_address", "delivery_address_name");
        copy(&mut doc, &note, "address_display", "delivery_address");
    }
    let mut line = Row::new();
    put(&mut line, "delivery_note", source_name);
    copy(&mut line, &note, "base_grand_total", "grand_total");
    Ok(with_table(doc, "shipment_delivery_note", vec![line]))
}

/// Baris pajak (dan tim sales) disalin apa adanya.
fn copied_table(ctx: &mut Ctx<'_>, child: &str, parent: &str, field: &str) -> Result<Vec<Row>> {
    let rows = children(ctx, child, parent, field)?;
    rows.iter().map(|r| mapped(ctx, r, child, &[])).collect()
}

/// `make_sales_invoice`: Delivery Note submit → Sales Invoice untuk qty yang belum ditagih dan tidak diretur.
pub fn make_sales_invoice(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    let note = source(ctx, "Delivery Note", source_name, "Sales Invoice")?;
    submitted(&note, "Delivery Note")?;
    if text(&note, "status") == "Closed" {
        return throw(format!(
            "Delivery Note <strong>{source_name}</strong> is closed and cannot be invoiced"
        ));
    }
    let returned = returned_qty(ctx, "Delivery Note", source_name, "dn_detail")?;
    let is_return = flag(&note, "is_return");
    let mut doc = mapped(
        ctx,
        &note,
        "Sales Invoice",
        &[("is_return", "is_return"), ("commission_rate", "commission_rate")],
    )?;
    let mut rows = Vec::new();
    for item in children(ctx, "Delivery Note Item", source_name, "items")? {
        if flag(&item, "closed") || !text(&item, "si_detail").is_empty() {
            continue;
        }
        let name = text(&item, "name");
        let mut invoiced = 0.0;
        let filters = [("dn_detail", Value::from(name)), ("docstatus", Value::from(1))];
        for billed in ctx.store.find("Sales Invoice Item", &filters)? {
            invoiced += num(&billed, "qty") * num(&billed, "conversion_factor");
        }
        let factor = match num(&item, "conversion_factor") {
            f if f != 0.0 => f,
            _ => 1.0,
        };
        let mut pending = num(&item, "qty") - invoiced / factor;
        let back = returned.get(name).copied().unwrap_or(0.0);
        if back > 0.0 {
            pending = (pending - back).max(0.0);
        }
        if (!is_return && pending <= 0.0) || (is_return && pending >= 0.0) {
            continue;
        }
        let mut row = mapped(
            ctx,
            &item,
            "Sales Invoice Item",
            &[
                ("name", "dn_detail"),
                ("parent", "delivery_note"),
                ("so_detail", "so_detail"),
                ("against_sales_order", "sales_order"),
                ("cost_center", "cost_center"),
            ],
        )?;
        put(&mut row, "qty", value(pending));
        rows.push(row);
    }
    require_items(&rows, "All these items have already been invoiced/returned")?;
    put(&mut doc, "update_stock", 0);
    let taxes = copied_table(ctx, "Sales Taxes and Charges", source_name, "taxes")?;
    doc = with_table(doc, "taxes", taxes);
    let team = copied_table(ctx, "Sales Team", source_name, "sales_team")?;
    doc = with_table(doc, "sales_team", team);
    let doc = with_table(doc, "items", rows);
    fill_party(ctx, "Sales Invoice", doc, "Customer", "customer")
}

/// `make_inter_company_purchase_receipt`: Purchase Receipt draf milik company yang diwakili customer, berisi
/// sisa qty Delivery Note yang belum diterima.
pub fn make_inter_company_purchase_receipt(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    let note = source(ctx, "Delivery Note", source_name, "Purchase Receipt")?;
    submitted(&note, "Delivery Note")?;
    let company = text(&note, "company").to_string();
    let customer = store::get(ctx.store, "Customer", text(&note, "customer"))?.unwrap_or_default();
    let represented = text(&customer, "represents_company").to_string();
    let filters = [
        ("is_internal_supplier", Value::from(1)),
        ("represents_company", Value::from(company.as_str())),
    ];
    let Some(supplier) = ctx
        .store
        .find("Supplier", &filters)?
        .into_iter()
        .find(|s| !flag(s, "disabled"))
    else {
        return throw(format!(
            "No Supplier found for Inter Company Transactions which represents company {company}"
        ));
    };
    if represented != company {
        let filters = [
            ("name", Value::from(text(&note, "selling_price_list"))),
            ("buying", Value::from(1)),
            ("selling", Value::from(1)),
        ];
        if ctx.store.find("Price List", &filters)?.is_empty() {
            return throw("Selected Price List should have buying and selling fields checked.");
        }
    }

    let mut doc = mapped(ctx, &note, "Purchase Receipt", &[])?;
    // milik sisi penjual atau Delivery Note, tidak ikut ke penerimaan
    for field in [
        "naming_series",
        "status",
        "title",
        "set_warehouse",
        "taxes_and_charges",
        "address_display",
        "contact_person",
        "contact_display",
        "contact_mobile",
        "contact_email",
        "tc_name",
        "terms",
        "language",
    ] {
        doc.remove(field);
    }
    put(&mut doc, "company", represented.as_str());
    put(&mut doc, "supplier", text(&supplier, "name"));
    put(&mut doc, "is_internal_supplier", 1);
    put(&mut doc, "represents_company", company.as_str());
    put(&mut doc, "inter_company_reference", source_name);
    copy(&mut doc, &note, "selling_price_list", "buying_price_list");

    let mut received: HashMap<String, f64> = HashMap::new();
    let filters = [
        ("inter_company_reference", Value::from(source_name)),
        ("docstatus", Value::from(1)),
    ];
    for receipt in ctx.store.find("Purchase Receipt", &filters)? {
        for row in children(ctx, "Purchase Receipt Item", text(&receipt, "name"), "items")? {
            *received
                .entry(text(&row, "delivery_note_item").to_string())
                .or_default() += num(&row, "stock_qty");
        }
    }
    let mut rows = Vec::new();
    for item in children(ctx, "Delivery Note Item", source_name, "items")? {
        let name = text(&item, "name");
        let factor = match num(&item, "conversion_factor") {
            f if f != 0.0 => f,
            _ => 1.0,
        };
        let pending = num(&item, "qty")
            - (num(&item, "returned_qty") + received.get(name).copied().unwrap_or(0.0)) / factor;
        if pending <= 1e-9 {
            continue;
        }
        let mut row = mapped(
            ctx,
            &item,
            "Purchase Receipt Item",
            &[
                ("name", "delivery_note_item"),
                ("target_warehouse", "from_warehouse"),
                ("purchase_order", "purchase_order"),
                ("purchase_order_item", "purchase_order_item"),
                ("material_request", "material_request"),
                ("material_request_item", "material_request_item"),
            ],
        )?;
        row.remove("warehouse");
        row.remove("serial_and_batch_bundle");
        put(&mut row, "qty", value(pending));
        rows.push(row);
    }
    require_items(&rows, "All items have already been received")?;
    Ok(with_table(doc, "items", rows))
}

/// `make_return_doc` untuk Delivery Note dan Purchase Receipt: dokumen retur draf berisi sisa qty yang belum
/// diretur (negatif), merujuk baris asalnya.
fn make_return(ctx: &mut Ctx<'_>, doctype: &str, source_name: &str) -> Result<Row> {
    let original = source(ctx, doctype, source_name, doctype)?;
    submitted(&original, doctype)?;
    if flag(&original, "is_return") {
        return throw(format!("{doctype} {source_name} is already a return"));
    }
    let selling = doctype == "Delivery Note";
    let (child, link, taxes_table) = if selling {
        ("Delivery Note Item", "dn_detail", "Sales Taxes and Charges")
    } else {
        (
            "Purchase Receipt Item",
            "purchase_receipt_item",
            "Purchase Taxes and Charges",
        )
    };
    let returned = returned_qty(ctx, doctype, source_name, link)?;
    let mut doc = mapped(ctx, &original, doctype, &[("name", "return_against")])?;
    put(&mut doc, "is_return", 1);
    // waktu posting retur diisi saat disimpan, bukan disalin dari dokumen asal
    for key in [
        "posting_date",
        "posting_time",
        "set_posting_time",
        "status",
        "per_returned",
        "per_billed",
    ] {
        doc.remove(key);
    }
    let mut rows = Vec::new();
    for item in children(ctx, child, source_name, "items")? {
        let name = text(&item, "name");
        let left = num(&item, "qty") - returned.get(name).copied().unwrap_or(0.0);
        if left <= 0.0 {
            continue;
        }
        let mut row = mapped(ctx, &item, child, &[("name", link)])?;
        put(&mut row, "qty", value(-left));
        put(&mut row, "stock_qty", value(-left * factor_of(&item)));
        if !selling {
            put(&mut row, "received_qty", value(-left));
        }
        for key in ["serial_and_batch_bundle", "batch_no", "serial_no", "returned_qty"] {
            row.remove(key);
        }
        rows.push(row);
    }
    require_items(&rows, "All these items have already been returned")?;
    let mut taxes = copied_table(ctx, taxes_table, source_name, "taxes")?;
    for tax in &mut taxes {
        if text(tax, "charge_type") == "Actual" {
            let amount = -num(tax, "tax_amount");
            put(tax, "tax_amount", value(amount));
        }
    }
    doc = with_table(doc, "taxes", taxes);
    if selling {
        let team = copied_table(ctx, "Sales Team", source_name, "sales_team")?;
        doc = with_table(doc, "sales_team", team);
    }
    Ok(with_table(doc, "items", rows))
}

/// `make_sales_return`: Delivery Note submit → Delivery Note retur.
pub fn make_sales_return(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    make_return(ctx, "Delivery Note", source_name)
}

/// `make_purchase_return`: Purchase Receipt submit → Purchase Receipt retur.
pub fn make_purchase_return(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    make_return(ctx, "Purchase Receipt", source_name)
}

/// `make_purchase_invoice`: Purchase Receipt submit → Purchase Invoice.
pub fn make_purchase_invoice(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    let receipt = source(ctx, "Purchase Receipt", source_name, "Purchase Invoice")?;
    submitted(&receipt, "Purchase Receipt")?;
    if text(&receipt, "status") == "Closed" {
        return throw(format!(
            "Purchase Receipt <strong>{source_name}</strong> is closed and cannot be invoiced"
        ));
    }
    let bill_rejected = ctx.registry.has("Buying Settings")
        && cint(
            &frappe_core::single::get_value(
                ctx,
                "Buying Settings",
                "bill_for_rejected_quantity_in_purchase_invoice",
            )?,
            0,
        ) != 0;
    let returned = returned_qty(ctx, "Purchase Receipt", source_name, "purchase_receipt_item")?;
    let is_return = flag(&receipt, "is_return");
    let doc = mapped(
        ctx,
        &receipt,
        "Purchase Invoice",
        &[
            ("supplier_warehouse", "supplier_warehouse"),
            ("is_return", "is_return"),
            ("bill_date", "bill_date"),
        ],
    )?;
    let mut rows = Vec::new();
    for item in children(ctx, "Purchase Receipt Item", source_name, "items")? {
        if flag(&item, "closed") {
            continue;
        }
        let name = text(&item, "name");
        let filters = [("pr_detail", Value::from(name)), ("docstatus", Value::from(1))];
        let mut invoiced = 0.0;
        for billed in ctx.store.find("Purchase Invoice Item", &filters)? {
            let invoice = row_of(ctx, "Purchase Invoice", text(&billed, "parent"))?;
            if !flag(&invoice, "is_return") || flag(&invoice, "update_billed_amount_in_purchase_receipt") {
                invoiced += num(&billed, "qty");
            }
        }
        let qty = if bill_rejected {
            num(&item, "received_qty")
        } else {
            num(&item, "qty")
        };
        let mut pending = qty - invoiced;
        let back = returned.get(name).copied().unwrap_or(0.0);
        if !bill_rejected && back > 0.0 {
            pending = (pending - back).max(0.0);
        }
        if (!is_return && pending <= 0.0) || (is_return && pending >= 0.0) {
            continue;
        }
        let mut row = mapped(
            ctx,
            &item,
            "Purchase Invoice Item",
            &[
                ("name", "pr_detail"),
                ("parent", "purchase_receipt"),
                ("qty", "received_qty"),
                ("purchase_order_item", "po_detail"),
                ("purchase_order", "purchase_order"),
            ],
        )?;
        put(&mut row, "qty", value(pending));
        put(&mut row, "rejected_qty", 0);
        put(
            &mut row,
            "stock_qty",
            value(pending * num(&item, "conversion_factor")),
        );
        rows.push(row);
    }
    require_items(&rows, "All items have already been Invoiced/Returned")?;
    let taxes = copied_table(ctx, "Purchase Taxes and Charges", source_name, "taxes")?;
    let doc = with_table(with_table(doc, "taxes", taxes), "items", rows);
    fill_party(ctx, "Purchase Invoice", doc, "Supplier", "supplier")
}

/// `make_stock_entry` dari Purchase Receipt: transfer dari gudang penerimaan.
pub fn make_stock_entry_from_receipt(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    let receipt = source(ctx, "Purchase Receipt", source_name, "Stock Entry")?;
    let mut doc = mapped(ctx, &receipt, "Stock Entry", &[])?;
    put(&mut doc, "stock_entry_type", "Material Transfer");
    put(&mut doc, "purpose", "Material Transfer");
    let mut rows = Vec::new();
    for item in children(ctx, "Purchase Receipt Item", source_name, "items")? {
        let mut row = mapped(
            ctx,
            &item,
            "Stock Entry Detail",
            &[
                ("warehouse", "s_warehouse"),
                ("parent", "reference_purchase_receipt"),
                ("batch_no", "batch_no"),
            ],
        )?;
        row.remove("serial_and_batch_bundle");
        let (serials, batches) = bundle_contents(ctx, &item)?;
        if let [batch] = batches.as_slice() {
            put(&mut row, "batch_no", batch.as_str());
            put(&mut row, "use_serial_batch_fields", 1);
        }
        if !serials.is_empty() {
            put(&mut row, "serial_no", serials.join("\n"));
            put(&mut row, "use_serial_batch_fields", 1);
        }
        rows.push(row);
    }
    Ok(with_table(doc, "items", rows))
}

/// `validate_request_not_stopped` dan pemetaan kepala Material Request submit dengan tipe yang diizinkan.
fn request(ctx: &mut Ctx<'_>, source_name: &str, target: &str, types: &[&str]) -> Result<Row> {
    let request = source(ctx, "Material Request", source_name, target)?;
    if text(&request, "status") == "Stopped" {
        return throw(format!("Material Request {source_name} is stopped"));
    }
    submitted(&request, "Material Request")?;
    let kind = text(&request, "material_request_type");
    if !types.contains(&kind) {
        return throw(format!(
            "Material Request of type {kind} cannot be mapped to {target}"
        ));
    }
    Ok(request)
}

fn factor_of(row: &Row) -> f64 {
    match num(row, "conversion_factor") {
        f if f != 0.0 => f,
        _ => 1.0,
    }
}

/// Qty yang sudah dipesan (atau diterima) untuk satu baris Material Request.
fn fulfilled(item: &Row) -> f64 {
    match num(item, "ordered_qty") {
        q if q != 0.0 => q,
        _ => num(item, "received_qty"),
    }
}

/// Baris pembelian (Purchase Order, RFQ, Supplier Quotation) untuk sisa qty Material Request.
fn purchase_rows(
    ctx: &mut Ctx<'_>,
    source_name: &str,
    child: &str,
    field_map: &[(&str, &str)],
    keep_schedule: bool,
) -> Result<Vec<Row>> {
    let today = ctx.now().date().format("%Y-%m-%d").to_string();
    let mut rows = Vec::new();
    for item in children(ctx, "Material Request Item", source_name, "items")? {
        let done = fulfilled(&item);
        if done >= num(&item, "stock_qty") {
            continue;
        }
        let mut row = mapped(ctx, &item, child, field_map)?;
        let factor = factor_of(&item);
        let qty = (num(&item, "stock_qty") - done) / factor;
        put(&mut row, "conversion_factor", value(factor));
        put(&mut row, "qty", value(qty));
        put(&mut row, "stock_qty", value(qty * factor));
        if !keep_schedule && text(&row, "schedule_date") < today.as_str() {
            row.remove("schedule_date");
        }
        rows.push(row);
    }
    Ok(rows)
}

const REQUEST_LINK: [(&str, &str); 2] = [("name", "material_request_item"), ("parent", "material_request")];

/// `make_purchase_order`: Material Request (Purchase/Subcontracting) → Purchase Order.
pub fn make_purchase_order(ctx: &mut Ctx<'_>, source_name: &str, supplier: Option<&str>) -> Result<Row> {
    let request = request(
        ctx,
        source_name,
        "Purchase Order",
        &["Purchase", "Subcontracting"],
    )?;
    let subcontracted = text(&request, "material_request_type") == "Subcontracting";
    let mut doc = mapped(ctx, &request, "Purchase Order", &[])?;
    put(&mut doc, "is_subcontracted", i32::from(subcontracted));
    if let Some(supplier) = supplier.filter(|s| !s.is_empty()) {
        put(&mut doc, "supplier", supplier);
    }
    let mut map = REQUEST_LINK.to_vec();
    map.extend([
        ("sales_order", "sales_order"),
        ("sales_order_item", "sales_order_item"),
    ]);
    if subcontracted {
        map.extend([("item_code", "fg_item"), ("qty", "fg_item_qty")]);
    } else {
        map.extend([("uom", "stock_uom"), ("uom", "uom")]);
    }
    let mut rows = purchase_rows(ctx, source_name, "Purchase Order Item", &map, false)?;
    if subcontracted {
        for row in &mut rows {
            for field in ["item_code", "item_name", "expense_account"] {
                row.remove(field);
            }
            let qty = row.get("stock_qty").cloned().unwrap_or_default();
            put(row, "fg_item_qty", qty);
        }
    }
    let doc = with_table(doc, "items", rows);
    fill_party(ctx, "Purchase Order", doc, "Supplier", "supplier")
}

/// `make_request_for_quotation`.
pub fn make_request_for_quotation(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    let request = request(ctx, source_name, "Request for Quotation", &["Purchase"])?;
    let doc = mapped(ctx, &request, "Request for Quotation", &[])?;
    let mut map = REQUEST_LINK.to_vec();
    map.extend([("project", "project_name"), ("cost_center", "cost_center")]);
    let rows = purchase_rows(ctx, source_name, "Request for Quotation Item", &map, true)?;
    Ok(with_table(doc, "items", rows))
}

/// `make_supplier_quotation`.
pub fn make_supplier_quotation(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    let request = request(ctx, source_name, "Supplier Quotation", &["Purchase"])?;
    let doc = mapped(ctx, &request, "Supplier Quotation", &[])?;
    let mut map = REQUEST_LINK.to_vec();
    map.push(("sales_order", "sales_order"));
    let mut rows = Vec::new();
    for item in children(ctx, "Material Request Item", source_name, "items")? {
        if fulfilled(&item) < num(&item, "stock_qty") {
            rows.push(mapped(ctx, &item, "Supplier Quotation Item", &map)?);
        }
    }
    let doc = with_table(doc, "items", rows);
    fill_party(ctx, "Supplier Quotation", doc, "Supplier", "supplier")
}

/// `make_stock_entry` dari Material Request (Transfer, Issue, atau Customer Provided).
pub fn make_stock_entry(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    let types = ["Material Transfer", "Material Issue", "Customer Provided"];
    let request = request(ctx, source_name, "Stock Entry", &types)?;
    let kind = text(&request, "material_request_type").to_string();
    let mut doc = mapped(ctx, &request, "Stock Entry", &[])?;
    let purpose = if !text(&request, "work_order").is_empty() || !text(&request, "job_card").is_empty() {
        "Material Transfer for Manufacture"
    } else if kind == "Customer Provided" {
        "Material Receipt"
    } else {
        kind.as_str()
    };
    put(&mut doc, "purpose", purpose);
    put(&mut doc, "stock_entry_type", purpose);
    if kind == "Material Issue" {
        copy(&mut doc, &request, "set_warehouse", "from_warehouse");
        doc.remove("to_warehouse");
    } else {
        copy(&mut doc, &request, "set_from_warehouse", "from_warehouse");
        copy(&mut doc, &request, "set_warehouse", "to_warehouse");
    }
    let mut map = REQUEST_LINK.to_vec();
    map.extend([("uom", "stock_uom"), ("job_card_item", "job_card_item")]);
    let mut rows = Vec::new();
    for item in children(ctx, "Material Request Item", source_name, "items")? {
        let (stock, ordered) = (num(&item, "stock_qty"), num(&item, "ordered_qty"));
        if ordered >= stock {
            continue;
        }
        let mut row = mapped(ctx, &item, "Stock Entry Detail", &map)?;
        row.remove("expense_account");
        let factor = factor_of(&item);
        let qty = (stock - ordered) / factor;
        put(&mut row, "conversion_factor", value(factor));
        put(&mut row, "qty", value(qty));
        put(&mut row, "transfer_qty", value(qty * factor));
        if kind == "Material Transfer" || kind == "Customer Provided" {
            copy(&mut row, &item, "warehouse", "t_warehouse");
        } else {
            copy(&mut row, &item, "warehouse", "s_warehouse");
        }
        if kind == "Customer Provided" {
            put(&mut row, "allow_zero_valuation_rate", 1);
        }
        if kind == "Material Transfer" {
            copy(&mut row, &item, "from_warehouse", "s_warehouse");
        }
        rows.push(row);
    }
    Ok(with_table(doc, "items", rows))
}

/// `create_pick_list`: Material Request (Transfer) → Pick List beserta lokasinya.
pub fn create_pick_list(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    let request = request(ctx, source_name, PickList::DOCTYPE, &["Material Transfer"])?;
    let doc = mapped(
        ctx,
        &request,
        PickList::DOCTYPE,
        &[("material_request_type", "purpose")],
    )?;
    let mut rows = Vec::new();
    for item in children(ctx, "Material Request Item", source_name, "items")? {
        // `get_open_pick_qty`: sudah diambil di Pick List submit tetapi belum dipindah
        let filters = [
            ("material_request_item", Value::from(text(&item, "name"))),
            ("docstatus", Value::from(1)),
        ];
        let open: f64 = ctx
            .store
            .find("Pick List Item", &filters)?
            .iter()
            .map(|r| num(r, "picked_qty") - num(r, "transferred_qty"))
            .sum();
        let pending = num(&item, "stock_qty") - num(&item, "ordered_qty") - open;
        if pending <= 1e-9 {
            continue;
        }
        let mut row = mapped(
            ctx,
            &item,
            "Pick List Item",
            &[("name", "material_request_item"), ("from_warehouse", "warehouse")],
        )?;
        let factor = factor_of(&item);
        let qty = pending / factor;
        put(&mut row, "conversion_factor", value(factor));
        put(&mut row, "qty", value(qty));
        put(&mut row, "stock_qty", value(qty * factor));
        copy(&mut row, &request, "name", "material_request");
        rows.push(row);
    }
    let doc = with_table(doc, "locations", rows);
    let mut list: PickList = serde_json::from_value(Value::Object(doc))?;
    if !list.pick_manually {
        list.set_item_locations(ctx)?;
    }
    match serde_json::to_value(&list)? {
        Value::Object(mut row) => {
            put(&mut row, "doctype", PickList::DOCTYPE);
            Ok(row)
        }
        _ => Ok(Row::new()),
    }
}

/// `make_stock_in_entry`: transfer keluar ke transit → Stock Entry penerimaan.
pub fn make_stock_in_entry(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    let entry = source(ctx, "Stock Entry", source_name, "Stock Entry")?;
    submitted(&entry, "Stock Entry")?;
    if text(&entry, "purpose") != "Material Transfer" || !flag(&entry, "add_to_transit") {
        return throw(format!(
            "Stock Entry {source_name} is not a Material Transfer to transit"
        ));
    }
    let mut doc = mapped(ctx, &entry, "Stock Entry", &[("name", "outgoing_stock_entry")])?;
    put(&mut doc, "stock_entry_type", "Material Transfer");
    put(&mut doc, "add_to_transit", 0);
    let mut rows = Vec::new();
    for item in children(ctx, "Stock Entry Detail", source_name, "items")? {
        let remaining = num(&item, "transfer_qty") - num(&item, "transferred_qty");
        if remaining <= 1e-9 {
            continue;
        }
        let mut row = mapped(
            ctx,
            &item,
            "Stock Entry Detail",
            &[
                ("name", "ste_detail"),
                ("parent", "against_stock_entry"),
                ("serial_no", "serial_no"),
                ("batch_no", "batch_no"),
            ],
        )?;
        row.remove("t_warehouse");
        row.remove("serial_and_batch_bundle");
        copy(&mut row, &item, "t_warehouse", "s_warehouse");
        let request_item = text(&item, "material_request_item");
        if !request_item.is_empty() && !text(&item, "material_request").is_empty() {
            let request = row_of(ctx, "Material Request Item", request_item)?;
            copy(&mut row, &request, "warehouse", "t_warehouse");
        }
        put(&mut row, "qty", value(remaining / factor_of(&item)));
        put(&mut row, "transfer_qty", value(remaining));
        rows.push(row);
    }
    Ok(with_table(doc, "items", rows))
}

/// `make_quality_inspection`: BOM submit → Quality Inspection.
pub fn make_quality_inspection(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    let bom = source(ctx, "BOM", source_name, "Quality Inspection")?;
    submitted(&bom, "BOM")?;
    let mut doc = mapped(
        ctx,
        &bom,
        "Quality Inspection",
        &[
            ("name", "bom_no"),
            ("item", "item_code"),
            ("stock_uom", "uom"),
            ("stock_qty", "qty"),
        ],
    )?;
    let user = ctx.user.clone();
    put(&mut doc, "inspected_by", user);
    // `get_quality_inspection_template`: template BOM, kalau tidak ada milik Item
    let mut template = text(&bom, "quality_inspection_template").to_string();
    if template.is_empty() {
        let item = row_of(ctx, "Item", text(&bom, "item"))?;
        template = text(&item, "quality_inspection_template").to_string();
    }
    if !template.is_empty() {
        put(&mut doc, "quality_inspection_template", template);
    }
    Ok(doc)
}

type Mapper = fn(&mut Ctx<'_>, &str) -> Result<Row>;

/// Mendaftarkan mapper sebagai fungsi whitelist (argumen `source_name`).
pub(crate) fn register(reg: &mut Registry) {
    let mappers: [(&str, Mapper); 16] = [
        (
            "stock.doctype.delivery_note.mapper.make_packing_slip",
            make_packing_slip,
        ),
        (
            "stock.doctype.delivery_note.mapper.make_delivery_trip",
            make_delivery_trip,
        ),
        (
            "stock.doctype.delivery_note.mapper.make_installation_note",
            make_installation_note,
        ),
        ("stock.doctype.delivery_note.mapper.make_shipment", make_shipment),
        (
            "stock.doctype.delivery_note.mapper.make_sales_invoice",
            make_sales_invoice,
        ),
        (
            "stock.doctype.purchase_receipt.mapper.make_purchase_invoice",
            make_purchase_invoice,
        ),
        (
            "stock.doctype.purchase_receipt.mapper.make_stock_entry",
            make_stock_entry_from_receipt,
        ),
        (
            "stock.doctype.material_request.mapper.make_request_for_quotation",
            make_request_for_quotation,
        ),
        (
            "stock.doctype.material_request.mapper.make_supplier_quotation",
            make_supplier_quotation,
        ),
        (
            "stock.doctype.material_request.mapper.make_stock_entry",
            make_stock_entry,
        ),
        (
            "stock.doctype.material_request.mapper.create_pick_list",
            create_pick_list,
        ),
        (
            "stock.doctype.stock_entry.stock_entry.make_stock_in_entry",
            make_stock_in_entry,
        ),
        (
            "stock.doctype.quality_inspection.quality_inspection.make_quality_inspection",
            make_quality_inspection,
        ),
        (
            "stock.doctype.delivery_note.mapper.make_sales_return",
            make_sales_return,
        ),
        (
            "stock.doctype.delivery_note.mapper.make_inter_company_purchase_receipt",
            make_inter_company_purchase_receipt,
        ),
        (
            "stock.doctype.purchase_receipt.mapper.make_purchase_return",
            make_purchase_return,
        ),
        (
            "stock.doctype.material_request.mapper.make_purchase_order",
            |ctx, name| make_purchase_order(ctx, name, None),
        ),
    ];
    for (path, mapper) in mappers {
        reg.whitelist(
            &format!("erpnext.{path}"),
            Method::new(move |ctx: &mut Ctx<'_>, args: Row| {
                let name = args.get("source_name").and_then(Value::as_str).unwrap_or("");
                mapper(ctx, name)
            })
            .methods(&["POST"]),
        );
    }
}
