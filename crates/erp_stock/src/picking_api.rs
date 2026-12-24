//! Endpoint pemetaan Pick List (STK-09-021), sampel retensi (STK-09-036), batch kedaluwarsa dan pemetaan barang
//! jadi (STK-09-037).
//!
//! Pemetaan mengembalikan draf yang belum disimpan. Belum: Pick List dari Work Order dan Job Card, Product
//! Bundle, dan Sales Invoice sebagai tujuan.

use std::collections::{BTreeMap, BTreeSet};

use erp_stock_core::batch::serial_nos;
use erp_stock_core::bundle::{available_batches, entries_of};
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::num::{cint, flt};
use frappe_core::permissions::{self, Perm};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Registry, Result};

use crate::reports::{flag, text};

const PICK_ITEM: &str = "Pick List Item";

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

fn number(row: &Row, key: &str) -> f64 {
    row.get(key)
        .map(flt)
        .and_then(|v| v.to_string().parse().ok())
        .unwrap_or(0.0)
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

fn existing(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Row> {
    store::get(ctx.store, doctype, name)?.ok_or_else(|| Error::not_found(doctype, name))
}

fn rows_of(ctx: &mut Ctx<'_>, child: &str, parent: &str) -> Result<Vec<Row>> {
    let mut rows = ctx.store.find(child, &[("parent", Value::from(parent))])?;
    rows.sort_by_key(|r| r.get("idx").map_or(0, |v| cint(v, 0)));
    Ok(rows)
}

fn copy(from: &Row, to: &mut Row, keys: &[&str]) {
    for key in keys {
        if let Some(value) = from.get(*key).filter(|v| !v.is_null()) {
            to.insert((*key).to_string(), value.clone());
        }
    }
}

// ------------------------------------------------------------------------------------- pemetaan Pick List

/// Argumen pemetaan Pick List.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct PickMapArgs {
    #[serde(default)]
    source_name: String,
    #[serde(default)]
    target: String,
    #[serde(default)]
    pick_list: Value,
    #[serde(default)]
    kwargs: Value,
}

/// `get_pending_serial_nos`: nomor seri yang belum dipindahkan baris ini, dibatasi sisa qty.
fn pending_serials(ctx: &mut Ctx<'_>, row: &Row, moved_field: &str) -> Result<String> {
    let serial_text = text(row, "serial_no").to_string();
    if number(row, moved_field) == 0.0 || serial_text.is_empty() {
        return Ok(serial_text);
    }
    let link = [("pick_list_item", Value::from(text(row, "name")))];
    let child = if moved_field == "delivered_qty" {
        "Delivery Note Item"
    } else {
        "Stock Entry Detail"
    };
    let mut moved = BTreeSet::new();
    for line in ctx.store.find(child, &link)? {
        if line.get("docstatus").map_or(0, |v| cint(v, 0)) != 1 {
            continue;
        }
        for entry in entries_of(ctx, text(&line, "serial_and_batch_bundle"))? {
            if let Some(serial) = store::get(ctx.store, "Serial No", text(&entry, "serial_no"))? {
                moved.insert(text(&serial, "serial_no").to_lowercase());
            }
        }
    }
    let limit = (number(row, "picked_qty") - number(row, moved_field)).max(0.0);
    let limit: usize = limit.floor().to_string().parse().unwrap_or(0);
    let left: Vec<String> = serial_nos(&serial_text)
        .into_iter()
        .filter(|n| !moved.contains(&n.to_lowercase()))
        .take(limit)
        .collect();
    Ok(left.join("\n"))
}

/// Satu baris Delivery Note dari lokasi Pick List (dan baris Sales Order bila ada).
fn delivery_row(
    ctx: &mut Ctx<'_>,
    list: &str,
    location: &Row,
    order_row: Option<&Row>,
) -> Result<Option<Row>> {
    let mut row = Row::new();
    let source = order_row.unwrap_or(location);
    copy(
        source,
        &mut row,
        &[
            "item_code",
            "item_name",
            "description",
            "uom",
            "stock_uom",
            "conversion_factor",
            "rate",
            "price_list_rate",
            "discount_percentage",
            "item_group",
        ],
    );
    if let Some(order_row) = order_row {
        row.insert("so_detail".into(), Value::from(text(order_row, "name")));
        row.insert(
            "against_sales_order".into(),
            Value::from(text(order_row, "parent")),
        );
    }
    let factor = match number(&row, "conversion_factor") {
        0.0 => 1.0,
        factor => factor,
    };
    let qty = (number(location, "picked_qty") - number(location, "delivered_qty")) / factor;
    if qty == 0.0 {
        return Ok(None);
    }
    row.insert("qty".into(), json!(qty));
    row.insert("against_pick_list".into(), Value::from(list));
    row.insert("pick_list_item".into(), Value::from(text(location, "name")));
    copy(
        location,
        &mut row,
        &["warehouse", "batch_no", "use_serial_batch_fields"],
    );
    let serial = pending_serials(ctx, location, "delivered_qty")?;
    if !serial.is_empty() {
        row.insert("serial_no".into(), Value::from(serial));
    }
    Ok(Some(row))
}

/// Draf Delivery Note untuk baris Sales Order `orders` (kosong: baris tanpa Sales Order).
fn delivery_note(
    ctx: &mut Ctx<'_>,
    list: &Row,
    locations: &[Row],
    orders: &[String],
    selected: &BTreeSet<String>,
) -> Result<Option<Row>> {
    let name = text(list, "name").to_string();
    let mut doc = Row::new();
    doc.insert("doctype".into(), Value::from("Delivery Note"));
    copy(list, &mut doc, &["company", "customer"]);
    if let Some(first) = orders.first() {
        let order = existing(ctx, "Sales Order", first)?;
        copy(
            &order,
            &mut doc,
            &[
                "customer",
                "currency",
                "conversion_rate",
                "selling_price_list",
                "price_list_currency",
                "plc_conversion_rate",
                "taxes_and_charges",
                "customer_address",
                "shipping_address_name",
                "company_address",
                "dispatch_address_name",
            ],
        );
    }
    let mut items = Vec::new();
    for location in locations {
        let order = text(location, "sales_order");
        let wanted = if orders.is_empty() {
            order.is_empty()
        } else {
            orders.iter().any(|o| o == order)
        };
        if !wanted
            || !text(location, "product_bundle_item").is_empty()
            || (!selected.is_empty() && !selected.contains(text(location, "name")))
        {
            continue;
        }
        let order_row = if order.is_empty() {
            None
        } else {
            let found = existing(ctx, "Sales Order Item", text(location, "sales_order_item"))?;
            if number(&found, "delivered_qty").abs() >= number(&found, "qty").abs()
                || flag(&found, "delivered_by_supplier")
            {
                continue;
            }
            Some(found)
        };
        if let Some(row) = delivery_row(ctx, &name, location, order_row.as_ref())? {
            items.push(Value::Object(row));
        }
    }
    if items.is_empty() {
        return Ok(None);
    }
    doc.insert("items".into(), Value::Array(items));
    Ok(Some(doc))
}

fn pick_list(ctx: &mut Ctx<'_>, name: &str) -> Result<(Row, Vec<Row>)> {
    check(ctx, "Pick List", Perm::Read, name)?;
    let list = existing(ctx, "Pick List", name)?;
    let locations = rows_of(ctx, PICK_ITEM, name)?;
    if locations.is_empty() {
        return throw("Add items in the Item Locations table");
    }
    Ok((list, locations))
}

/// `create_delivery` / `create_delivery_note`: satu draf per kepala Sales Order, ditambah satu untuk baris tanpa
/// Sales Order.
pub fn create_delivery(ctx: &mut Ctx<'_>, args: PickMapArgs) -> Result<Vec<Row>> {
    if !matches!(args.target.as_str(), "" | "Delivery Note") {
        return throw(format!("Target {} is not supported", args.target));
    }
    let (list, locations) = pick_list(ctx, &args.source_name)?;
    check(ctx, "Delivery Note", Perm::Create, "")?;
    // kunci kepala: Sales Order dengan customer, mata uang, price list, dan template pajak yang sama digabung
    let mut groups: BTreeMap<Vec<String>, Vec<String>> = BTreeMap::new();
    let orders: BTreeSet<String> = locations
        .iter()
        .map(|l| text(l, "sales_order").to_string())
        .filter(|o| !o.is_empty())
        .collect();
    for order in orders {
        let head = existing(ctx, "Sales Order", &order)?;
        let key = [
            "customer",
            "company_address",
            "dispatch_address_name",
            "shipping_address_name",
            "customer_address",
            "currency",
            "selling_price_list",
            "taxes_and_charges",
        ]
        .map(|k| text(&head, k).to_string())
        .to_vec();
        groups.entry(key).or_default().push(order);
    }
    let mut documents = Vec::new();
    let none = BTreeSet::new();
    for orders in groups.values() {
        documents.extend(delivery_note(ctx, &list, &locations, orders, &none)?);
    }
    documents.extend(delivery_note(ctx, &list, &locations, &[], &none)?);
    if documents.is_empty() {
        return throw("Nothing picked in this Pick List is left to deliver.");
    }
    Ok(documents)
}

/// `create_dn_for_pick_lists`: baris satu customer atau satu Sales Order saja.
pub fn create_dn_for_pick_lists(ctx: &mut Ctx<'_>, args: PickMapArgs) -> Result<Option<Row>> {
    let kwargs = parsed(&args.kwargs);
    let wanted = |key: &str| kwargs.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let (order, customer) = (wanted("sales_order"), wanted("customer"));
    let selected: BTreeSet<String> = kwargs
        .get("filtered_children")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let (list, locations) = pick_list(ctx, &args.source_name)?;
    check(ctx, "Delivery Note", Perm::Create, "")?;
    let mut orders: Vec<String> = Vec::new();
    for location in &locations {
        let name = text(location, "sales_order").to_string();
        if name.is_empty() || orders.contains(&name) || (!order.is_empty() && name != order) {
            continue;
        }
        if order.is_empty() && !customer.is_empty() {
            let head = existing(ctx, "Sales Order", &name)?;
            if text(&head, "customer") != customer {
                continue;
            }
        }
        orders.push(name);
    }
    let mut doc = if orders.is_empty() {
        None
    } else {
        delivery_note(ctx, &list, &locations, &orders, &selected)?
    };
    // baris tanpa Sales Order milik customer Pick List
    let own = text(&list, "customer");
    let other = !customer.is_empty() && !own.is_empty() && customer != own;
    if order.is_empty() && !other {
        if let Some(mut plain) = delivery_note(ctx, &list, &locations, &[], &selected)? {
            doc = Some(match doc {
                Some(mut doc) => {
                    let extra = plain.remove("items").and_then(|v| v.as_array().cloned());
                    if let Some(items) = doc.get_mut("items").and_then(Value::as_array_mut) {
                        items.extend(extra.unwrap_or_default());
                    }
                    doc
                }
                None => plain,
            });
        }
    }
    Ok(doc)
}

/// `create_stock_entry`: draf Stock Entry dari sisa qty yang dipick (tanpa referensi atau Material Request).
pub fn create_stock_entry(ctx: &mut Ctx<'_>, args: PickMapArgs) -> Result<Option<Row>> {
    let given = parsed(&args.pick_list);
    let name = given
        .get("name")
        .and_then(Value::as_str)
        .or_else(|| given.as_str())
        .unwrap_or("")
        .to_string();
    let (list, locations) = pick_list(ctx, &name)?;
    if !text(&list, "work_order").is_empty() {
        return throw("Pick Lists for Work Orders need the Manufacturing module, which is not available yet");
    }
    let purpose = text(&list, "purpose").to_string();
    let mut items = Vec::new();
    for location in &locations {
        let pending = number(location, "picked_qty") - number(location, "transferred_qty");
        if pending <= 0.0 {
            continue;
        }
        let mut row = Row::new();
        copy(
            location,
            &mut row,
            &[
                "item_code",
                "item_name",
                "uom",
                "stock_uom",
                "conversion_factor",
                "material_request",
                "material_request_item",
                "batch_no",
                "use_serial_batch_fields",
            ],
        );
        let factor = match number(location, "conversion_factor") {
            0.0 => 1.0,
            factor => factor,
        };
        row.insert("s_warehouse".into(), Value::from(text(location, "warehouse")));
        row.insert("transfer_qty".into(), json!(pending));
        row.insert("qty".into(), json!(pending / factor));
        row.insert("pick_list_item".into(), Value::from(text(location, "name")));
        let serial = pending_serials(ctx, location, "transferred_qty")?;
        if !serial.is_empty() {
            row.insert("serial_no".into(), Value::from(serial));
        }
        let request = text(location, "material_request_item");
        if !text(&list, "material_request").is_empty() && !request.is_empty() {
            let target = existing(ctx, "Material Request Item", request)?;
            row.insert("t_warehouse".into(), Value::from(text(&target, "warehouse")));
        }
        items.push(Value::Object(row));
    }
    if items.is_empty() {
        return Ok(None);
    }
    let mut doc = Row::new();
    doc.insert("doctype".into(), Value::from("Stock Entry"));
    doc.insert("pick_list".into(), Value::from(name));
    doc.insert("purpose".into(), Value::from(purpose.clone()));
    doc.insert("stock_entry_type".into(), Value::from(purpose));
    copy(&list, &mut doc, &["company"]);
    doc.insert("items".into(), Value::Array(items));
    Ok(Some(doc))
}

// ------------------------------------------------------------------------------------------ sampel retensi

/// Argumen endpoint sampel dan batch.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct SampleArgs {
    #[serde(default)]
    company: String,
    #[serde(default)]
    items: Value,
    #[serde(default)]
    item_code: String,
    #[serde(default)]
    sample_quantity: Value,
    #[serde(default)]
    qty: Value,
    #[serde(default)]
    batch_no: String,
    #[serde(default)]
    stock_entry: String,
    #[serde(default)]
    mapping: Value,
}

fn retention_warehouse(ctx: &mut Ctx<'_>, company: &str) -> Result<String> {
    check(ctx, "Company", Perm::Read, company)?;
    let row = existing(ctx, "Company", company)?;
    let warehouse = text(&row, "sample_retention_warehouse");
    if warehouse.is_empty() {
        return throw(format!(
            "Please set Sample Retention Warehouse in Company {company} to retain samples."
        ));
    }
    Ok(warehouse.to_string())
}

/// `validate_sample_quantity`: sampel dibatasi sisa jatah retensi item.
pub fn validate_sample_quantity(ctx: &mut Ctx<'_>, args: SampleArgs) -> Result<i64> {
    let qty = cint(&args.qty, 0);
    let sample = cint(&args.sample_quantity, 0);
    if qty < sample {
        return throw(format!(
            "Sample quantity {sample} cannot be more than received quantity {qty}"
        ));
    }
    let warehouse = retention_warehouse(ctx, &args.company)?;
    let item = existing(ctx, "Item", &args.item_code)?;
    let maximum = item.get("sample_quantity").map_or(0, |v| cint(v, 0));
    let mut kept = 0.0;
    if !args.batch_no.is_empty() {
        let now = ctx.now();
        kept = available_batches(ctx, &args.item_code, &warehouse, now)?
            .into_iter()
            .find(|(batch, _)| *batch == args.batch_no)
            .map_or(0.0, |(_, qty)| qty);
    }
    let kept: i64 = kept.floor().to_string().parse().unwrap_or(0);
    Ok(sample.min(maximum - kept).max(0))
}

/// `move_sample_to_retention_warehouse`: draf Material Transfer sampel dari batch bundle penerimaan.
pub fn move_sample_to_retention_warehouse(ctx: &mut Ctx<'_>, args: SampleArgs) -> Result<Option<Row>> {
    check(ctx, "Stock Entry", Perm::Create, "")?;
    let warehouse = retention_warehouse(ctx, &args.company)?;
    let mut items = Vec::new();
    for item in parsed(&args.items).as_array().into_iter().flatten() {
        let Some(item) = item.as_object() else {
            continue;
        };
        let mut left = number(item, "sample_quantity");
        let bundle = text(item, "serial_and_batch_bundle");
        if left <= 0.0 || bundle.is_empty() {
            continue;
        }
        let source = match text(item, "t_warehouse") {
            "" => text(item, "warehouse"),
            found => found,
        };
        let mut batches: Vec<(String, f64)> = Vec::new();
        for entry in entries_of(ctx, bundle)? {
            if left <= 0.0 {
                break;
            }
            let batch = text(&entry, "batch_no").to_string();
            let taken = number(&entry, "qty").abs().min(left);
            left -= taken;
            match batches.iter_mut().find(|(name, _)| *name == batch) {
                Some((_, qty)) => *qty += taken,
                None => batches.push((batch, taken)),
            }
        }
        for (batch, qty) in batches {
            items.push(json!({
                "item_code": text(item, "item_code"),
                "s_warehouse": source,
                "t_warehouse": warehouse,
                "qty": qty,
                "transfer_qty": qty,
                "conversion_factor": 1,
                "uom": text(item, "stock_uom"),
                "stock_uom": text(item, "stock_uom"),
                "batch_no": batch,
                "use_serial_batch_fields": 1,
            }));
        }
    }
    if items.is_empty() {
        return Ok(None);
    }
    let mut doc = Row::new();
    doc.insert("doctype".into(), Value::from("Stock Entry"));
    doc.insert("company".into(), Value::from(args.company.as_str()));
    doc.insert("purpose".into(), Value::from("Material Transfer"));
    doc.insert("stock_entry_type".into(), Value::from("Material Transfer"));
    doc.insert("items".into(), Value::Array(items));
    Ok(Some(doc))
}

// --------------------------------------------------------------------------- batch kedaluwarsa dan mapping

/// `get_expired_batch_items`: stok batch aktif yang sudah kedaluwarsa, per gudang yang boleh dibaca.
pub fn get_expired_batch_items(ctx: &mut Ctx<'_>, _args: SampleArgs) -> Result<Vec<Value>> {
    check(ctx, "Batch", Perm::Read, "")?;
    let today = ctx.now().date().format("%Y-%m-%d").to_string();
    let permitted: BTreeSet<String> = permissions::get_list(ctx, "Warehouse", &[])?
        .iter()
        .map(|w| text(w, "name").to_string())
        .collect();
    let mut out = Vec::new();
    for batch in permissions::get_list(ctx, "Batch", &[("disabled", Value::from(0))])? {
        let expiry = text(&batch, "expiry_date");
        if expiry.is_empty() || expiry >= today.as_str() {
            continue;
        }
        let name = text(&batch, "name").to_string();
        let mut stock: BTreeMap<String, f64> = BTreeMap::new();
        for entry in ctx.store.find(
            "Serial and Batch Entry",
            &[
                ("batch_no", Value::from(name.as_str())),
                ("is_cancelled", Value::from(0)),
            ],
        )? {
            if entry.get("docstatus").map_or(0, |v| cint(v, 0)) == 1 {
                *stock.entry(text(&entry, "warehouse").to_string()).or_default() += number(&entry, "qty");
            }
        }
        for (warehouse, qty) in stock {
            if qty > 1e-9 && permitted.contains(&warehouse) {
                out.push(
                    json!({"item": text(&batch, "item"), "batch_no": name, "warehouse": warehouse,
                    "qty": qty, "stock_uom": text(&batch, "stock_uom")}),
                );
            }
        }
    }
    Ok(out)
}

fn mapping_entry(ctx: &mut Ctx<'_>, name: &str, ptype: Perm) -> Result<Row> {
    check(ctx, "Stock Entry", ptype, name)?;
    let doc = existing(ctx, "Stock Entry", name)?;
    if !matches!(text(&doc, "purpose"), "Manufacture" | "Repack") {
        return throw("Finished good mapping is only allowed for Manufacture and Repack entries");
    }
    if doc.get("docstatus").map_or(0, |v| cint(v, 0)) == 2 {
        return throw("Finished good mapping can't be changed for a cancelled entry");
    }
    Ok(doc)
}

/// Entri bundle baris Stock Entry yang memenuhi `keep`.
fn bundle_rows(ctx: &mut Ctx<'_>, name: &str, keep: impl Fn(&Row) -> bool) -> Result<Vec<(Row, Row)>> {
    let mut out = Vec::new();
    for detail in rows_of(ctx, "Stock Entry Detail", name)? {
        let bundle = text(&detail, "serial_and_batch_bundle");
        if bundle.is_empty() || !keep(&detail) {
            continue;
        }
        let mut entries = entries_of(ctx, bundle)?;
        entries.sort_by_key(|e| e.get("idx").map_or(0, |v| cint(v, 0)));
        out.extend(entries.into_iter().map(|e| (detail.clone(), e)));
    }
    Ok(out)
}

/// `(fg_field, nilai) -> (label, item)` barang jadi ber-serial/batch.
fn fg_values(ctx: &mut Ctx<'_>, name: &str) -> Result<Vec<(&'static str, String, String, String)>> {
    let finished = |d: &Row| flag(d, "is_finished_item") && !text(d, "t_warehouse").is_empty();
    let rows = bundle_rows(ctx, name, finished)?;
    let serialized: BTreeSet<String> = rows
        .iter()
        .filter(|(_, e)| !text(e, "serial_no").is_empty())
        .map(|(d, _)| text(d, "name").to_string())
        .collect();
    let mut out: Vec<(&'static str, String, String, String)> = Vec::new();
    for (detail, entry) in rows {
        let (field, value, doctype, label) = if serialized.contains(text(&detail, "name")) {
            (
                "fg_serial_no",
                text(&entry, "serial_no"),
                "Serial No",
                "serial_no",
            )
        } else {
            ("fg_batch_no", text(&entry, "batch_no"), "Batch", "batch_id")
        };
        if value.is_empty() || out.iter().any(|(f, v, _, _)| *f == field && v == value) {
            continue;
        }
        let row = store::get(ctx.store, doctype, value)?.unwrap_or_default();
        let shown = match text(&row, label) {
            "" => value,
            found => found,
        };
        out.push((
            field,
            value.to_string(),
            shown.to_string(),
            text(&detail, "item_code").to_string(),
        ));
    }
    Ok(out)
}

fn raw_materials(ctx: &mut Ctx<'_>, name: &str) -> Result<Vec<(Row, Row)>> {
    bundle_rows(ctx, name, |d| {
        !flag(d, "is_finished_item")
            && !text(d, "s_warehouse").is_empty()
            && text(d, "t_warehouse").is_empty()
    })
}

/// `get_fg_mapping`.
pub fn get_fg_mapping(ctx: &mut Ctx<'_>, args: SampleArgs) -> Result<Value> {
    mapping_entry(ctx, &args.stock_entry, Perm::Read)?;
    let values: Vec<Value> = fg_values(ctx, &args.stock_entry)?
        .into_iter()
        .map(|(field, value, label, item)| {
            json!({"value": value, "label": label, "fg_field": field, "item_code": item})
        })
        .collect();
    let materials: Vec<Value> = raw_materials(ctx, &args.stock_entry)?
        .into_iter()
        .map(|(detail, entry)| {
            json!({"name": text(&entry, "name"), "item_code": text(&detail, "item_code"),
                "item_name": text(&detail, "item_name"), "serial_no": text(&entry, "serial_no"),
                "batch_no": text(&entry, "batch_no"), "qty": number(&entry, "qty"),
                "fg_serial_no": text(&entry, "fg_serial_no"), "fg_batch_no": text(&entry, "fg_batch_no")})
        })
        .collect();
    Ok(json!({"fg_values": values, "raw_materials": materials}))
}

/// `set_fg_mapping`: kaitkan entri bahan baku ke serial/batch barang jadi.
pub fn set_fg_mapping(ctx: &mut Ctx<'_>, args: SampleArgs) -> Result<()> {
    let doc = mapping_entry(ctx, &args.stock_entry, Perm::Write)?;
    let mapping = parsed(&args.mapping);
    let Some(mapping) = mapping.as_object() else {
        return throw("Mapping must be a dictionary of raw material entries to finished goods");
    };
    let targets = fg_values(ctx, &args.stock_entry)?;
    if targets.is_empty() {
        return throw(format!(
            "{} has no serial / batch tracked finished good",
            args.stock_entry
        ));
    }
    let submitted = doc.get("docstatus").map_or(0, |v| cint(v, 0)) == 1;
    let materials = raw_materials(ctx, &args.stock_entry)?;
    for (name, target) in mapping {
        let Some((_, entry)) = materials.iter().find(|(_, e)| text(e, "name") == name) else {
            return throw(format!(
                "Row {name} is not a raw material serial / batch entry of {}",
                args.stock_entry
            ));
        };
        let (field, value) = match target.as_object() {
            Some(t) => (
                t.get("fg_field").and_then(Value::as_str),
                t.get("value").and_then(Value::as_str).unwrap_or(""),
            ),
            None => (None, target.as_str().unwrap_or("")),
        };
        let mapped = !text(entry, "fg_serial_no").is_empty() || !text(entry, "fg_batch_no").is_empty();
        if submitted && mapped {
            return throw(format!(
                "Raw material is already mapped and can't be changed after {} is submitted",
                args.stock_entry
            ));
        }
        let found: Vec<&'static str> = targets
            .iter()
            .filter(|(f, v, _, _)| v == value && field.is_none_or(|wanted| wanted == *f))
            .map(|(f, _, _, _)| *f)
            .collect();
        let values = match (value.is_empty(), found.as_slice()) {
            (true, _) if submitted => continue,
            (true, _) => [("fg_serial_no", Value::Null), ("fg_batch_no", Value::Null)],
            (false, [one]) => {
                let serial = *one == "fg_serial_no";
                [
                    (
                        "fg_serial_no",
                        if serial { Value::from(value) } else { Value::Null },
                    ),
                    (
                        "fg_batch_no",
                        if serial { Value::Null } else { Value::from(value) },
                    ),
                ]
            }
            (false, []) => {
                return throw(format!(
                    "{value} is not a finished good serial / batch produced by {}",
                    args.stock_entry
                ));
            }
            (false, _) => {
                return throw(format!(
                    "{value} is both a finished good serial no and batch no in {}, please specify which one",
                    args.stock_entry
                ));
            }
        };
        store::set_value(ctx.store, "Serial and Batch Entry", name, &values)?;
    }
    Ok(())
}

/// Mendaftarkan endpoint di berkas ini.
pub fn register(reg: &mut Registry) -> &mut Registry {
    macro_rules! endpoint {
        ($($path:literal => $function:ident),+ $(,)?) => {
            $(reg.whitelist(concat!("erpnext.stock.doctype.", $path), Method::new($function));)+
        };
    }
    endpoint!(
        "pick_list.mapper.create_delivery" => create_delivery,
        "pick_list.mapper.create_delivery_note" => create_delivery,
        "pick_list.mapper.create_dn_for_pick_lists" => create_dn_for_pick_lists,
        "pick_list.mapper.create_stock_entry" => create_stock_entry,
        "stock_entry.services.manufacturing.validate_sample_quantity" => validate_sample_quantity,
        "stock_entry.services.manufacturing.move_sample_to_retention_warehouse"
            => move_sample_to_retention_warehouse,
        "stock_entry.services.serial_batch.get_expired_batch_items" => get_expired_batch_items,
        "stock_entry.services.serial_batch.get_fg_mapping" => get_fg_mapping,
        "stock_entry.services.serial_batch.set_fg_mapping" => set_fg_mapping,
    );
    reg
}
