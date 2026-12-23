//! Bahan baku subkontrak (`erpnext/controllers/subcontracting_controller.py`, TRX-04-002, TRX-06-002,
//! TRX-06-003, TRX-09-009): kebutuhan dari BOM, bahan yang sudah dikirim ke supplier dikurangi konsumsi,
//! penerimaan, biaya tambahan, dan pemetaan Stock Entry kirim/retur.
//!
//! Belum: Serial and Batch Bundle (field `serial_no`/`batch_no` dipakai), rate konsumsi dan valuasi (milik stock
//! ledger), retur Subcontracting Receipt, material Job Card, dan posting stok supplier warehouse. Pemanggil
//! (erp_subcontracting) yang menyambungkannya ke siklus dokumen.

use std::collections::BTreeMap;

use frappe_core::mapper::{TableMap, get_mapped_doc};
use frappe_core::meta::FieldType;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{Map, Value, json};
use frappe_core::method::{DocMethod, Method};
use frappe_core::query::{Filter, ListQuery, get_all};
use frappe_core::{Ctx, Error, Registry, Result, Row};

use crate::value::{
    append, flag, float, int, precision, put, record, round, rows, rows_mut, set, setting, text, throw,
};

/// Path `make_rm_stock_entry`.
pub const MAKE_RM_STOCK_ENTRY: &str = "erpnext.controllers.subcontracting_controller.make_rm_stock_entry";
/// Path `get_materials_from_supplier`.
pub const GET_MATERIALS_FROM_SUPPLIER: &str =
    "erpnext.controllers.subcontracting_controller.get_materials_from_supplier";

const ORDER: &str = "Subcontracting Order";

/// Nama field subkontrak menurut jenis order.
#[derive(Debug, Clone, Copy)]
pub struct SubcontractData {
    /// DocType order.
    pub order_doctype: &'static str,
    /// Field order di Stock Entry dan item penerimaan.
    pub order_field: &'static str,
    /// Field baris bahan di Stock Entry Detail.
    pub rm_detail_field: &'static str,
    /// Tabel bahan di order.
    pub order_supplied_items: &'static str,
}

/// `subcontract_data` controller menurut DocType dokumen.
#[must_use]
pub fn subcontract_data(doctype: &str) -> SubcontractData {
    if doctype == "Subcontracting Inward Order" {
        SubcontractData {
            order_doctype: "Subcontracting Inward Order",
            order_field: "subcontracting_inward_order",
            rm_detail_field: "scio_detail",
            order_supplied_items: "Subcontracting Inward Order Received Item",
        }
    } else {
        SubcontractData {
            order_doctype: ORDER,
            order_field: "subcontracting_order",
            rm_detail_field: "sco_rm_detail",
            order_supplied_items: "Subcontracting Order Supplied Item",
        }
    }
}

fn strings<S: AsRef<str>>(values: &[S]) -> Value {
    Value::Array(values.iter().map(|v| Value::from(v.as_ref())).collect())
}

fn all(ctx: &mut Ctx<'_>, doctype: &str, query: &ListQuery) -> Result<Vec<Value>> {
    Ok(get_all(ctx, doctype, query)?
        .into_iter()
        .map(Value::Object)
        .collect())
}

fn row_index(v: &Value) -> Value {
    v.get("idx").cloned().unwrap_or(Value::Null)
}

/// `before_validate`: buang baris kosong dan isi `conversion_factor` 1.
pub fn before_validate(doc: &mut Value) {
    for table in ["service_items", "items", "supplied_items", "received_items"] {
        if let Some(rows) = rows_mut(doc, table) {
            if rows.is_empty() {
                continue;
            }
            rows.retain(|r| set(r, "item_code").is_some() || set(r, "main_item_code").is_some());
            for (i, row) in rows.iter_mut().enumerate() {
                put(row, "idx", i + 1);
            }
        }
    }
    if let Some(items) = rows_mut(doc, "items") {
        for item in items {
            if float(item, "conversion_factor") == 0.0 {
                put(item, "conversion_factor", 1);
            }
        }
    }
}

/// `validate_additional_cost_accounts`: biaya tambahan hanya dalam mata uang company.
pub fn validate_additional_cost_accounts(ctx: &mut Ctx<'_>, doc: &Value) -> Result<()> {
    let company = record(ctx, "Company", text(doc, "company"))?;
    let currency = company
        .as_ref()
        .map(|c| text(c, "default_currency"))
        .unwrap_or_default();
    for row in rows(doc, "additional_costs") {
        let Some(account) = set(row, "expense_account") else {
            continue;
        };
        let account_currency = record(ctx, "Account", account)?
            .map(|a| text(&a, "account_currency").to_string())
            .unwrap_or_default();
        if !account_currency.is_empty() && account_currency != currency {
            return throw(format!(
                "Row #{}: Additional Costs account {account} is not in the company currency {currency}. Select an account in {currency}.",
                row_index(row)
            ));
        }
    }
    Ok(())
}

fn warehouse_fields(ctx: &Ctx<'_>, doctype: &str) -> Vec<String> {
    ctx.doctype(doctype).map_or_else(
        |_| Vec::new(),
        |meta| {
            meta.fields
                .iter()
                .filter(|f| f.fieldtype == FieldType::Link && f.options.as_deref() == Some("Warehouse"))
                .map(|f| f.fieldname.clone())
                .collect()
        },
    )
}

/// `validate_company_of_warehouses`: semua gudang dokumen milik company-nya.
pub fn validate_company_of_warehouses(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<()> {
    let mut warehouses: Vec<String> = warehouse_fields(ctx, doctype)
        .iter()
        .filter_map(|f| set(doc, f).map(str::to_string))
        .collect();
    let tables: Vec<(String, String)> = ctx
        .doctype(doctype)?
        .table_fields()
        .map(|(f, child)| (f.fieldname.clone(), child.to_string()))
        .collect();
    for (table, child) in tables {
        let fields = warehouse_fields(ctx, &child);
        for row in rows(doc, &table) {
            warehouses.extend(fields.iter().filter_map(|f| set(row, f).map(str::to_string)));
        }
    }
    warehouses.sort_unstable();
    warehouses.dedup();
    let company = text(doc, "company");
    for warehouse in warehouses {
        let owner = record(ctx, "Warehouse", &warehouse)?
            .map(|w| text(&w, "company").to_string())
            .unwrap_or_default();
        if !owner.is_empty() && owner != company {
            return throw(format!(
                "Warehouse {warehouse} does not belong to Company {company}"
            ));
        }
    }
    Ok(())
}

/// `get_applicable_bom_items`: item dan templatnya.
fn applicable_bom_items(ctx: &mut Ctx<'_>, item_code: &str) -> Result<Vec<String>> {
    let mut items = vec![item_code.to_string()];
    if let Some(template) =
        record(ctx, "Item", item_code)?.and_then(|i| set(&i, "variant_of").map(str::to_string))
    {
        items.push(template);
    }
    Ok(items)
}

/// `get_pending_subcontracted_quantity`: sisa qty belum disubkontrakkan per baris order pembelian/penjualan.
fn pending_subcontracted_quantity(
    ctx: &mut Ctx<'_>,
    item_doctype: &str,
    parent: &str,
) -> Result<BTreeMap<String, f64>> {
    let qty_field = if item_doctype == "Purchase Order Item" {
        "qty"
    } else {
        "stock_qty"
    };
    let query = ListQuery::filtered(vec![Filter::eq("parent", parent)]).fields(&[
        "name",
        qty_field,
        "subcontracted_qty",
    ]);
    Ok(all(ctx, item_doctype, &query)?
        .iter()
        .map(|r| {
            (
                text(r, "name").to_string(),
                float(r, qty_field) - float(r, "subcontracted_qty"),
            )
        })
        .collect())
}

/// `validate_items` untuk order dan penerimaan subkontrak.
pub fn validate_items(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value) -> Result<()> {
    let receipt = doctype == "Subcontracting Receipt";
    let (order_item_doctype, order_name) = if doctype == ORDER {
        ("Purchase Order Item", text(doc, "purchase_order").to_string())
    } else {
        ("Sales Order Item", text(doc, "sales_order").to_string())
    };
    let order_item_field = if doctype == ORDER {
        "purchase_order_item"
    } else {
        "sales_order_item"
    };
    let pending = if receipt {
        BTreeMap::new()
    } else {
        pending_subcontracted_quantity(ctx, order_item_doctype, &order_name)?
    };
    let customer_warehouse = text(doc, "customer_warehouse").to_string();
    let Some(mut items) = rows_mut(doc, "items").map(std::mem::take) else {
        return Ok(());
    };
    let result = items.iter_mut().try_for_each(|item| {
        let idx = row_index(item);
        let item_code = text(item, "item_code").to_string();
        let name = text(item, "item_name").to_string();
        let master = record(ctx, "Item", &item_code)?.ok_or_else(|| Error::not_found("Item", &item_code))?;
        if !flag(&master, "is_stock_item") {
            return throw(format!("Row {idx}: Item {name} must be a stock item."));
        }
        if doctype == "Subcontracting Inward Order" && text(item, "delivery_warehouse") == customer_warehouse
        {
            return throw(format!(
                "Row {idx}: Delivery Warehouse cannot be same as Customer Warehouse for Item {item_code}."
            ));
        }
        if set(item, "secondary_item_type").is_some() || set(item, "valuation_type").is_some() {
            put(item, "bom", Value::Null);
            return Ok(());
        }
        if !flag(&master, "is_sub_contracted_item") {
            return throw(format!("Row {idx}: Item {name} must be a subcontracted item."));
        }
        if !receipt {
            let Some(order_row) = set(item, order_item_field) else {
                return throw(format!(
                    "Row {idx}: Item {name} must be linked to a {order_item_doctype}."
                ));
            };
            let factor = float(item, "subcontracting_conversion_factor");
            let available = pending.get(order_row).copied().unwrap_or(0.0);
            let available = if factor == 0.0 {
                available
            } else {
                available / factor
            };
            let available = round(ctx, available, precision(ctx, order_item_doctype, "qty"));
            if float(item, "qty") > available {
                return throw(format!(
                    "Row {idx}: Item {name}'s quantity cannot be higher than the available quantity."
                ));
            }
        }
        if doctype == ORDER {
            let amount = float(item, "qty") * float(item, "rate");
            put(item, "amount", amount);
        }
        let Some(bom) = set(item, "bom").map(str::to_string) else {
            return throw(format!("Row {idx}: Please select a BOM for Item {name}."));
        };
        let bom = record(ctx, "BOM", &bom)?.ok_or_else(|| Error::not_found("BOM", &bom))?;
        if !flag(&bom, "is_active") || int(&bom, "docstatus") != 1 {
            return throw(format!(
                "Row {idx}: Please select an active and submitted BOM for Item {name}."
            ));
        }
        if !applicable_bom_items(ctx, &item_code)?
            .iter()
            .any(|i| i == text(&bom, "item"))
        {
            return throw(format!("Row {idx}: Please select a valid BOM for Item {name}."));
        }
        Ok(())
    });
    put(doc, "items", Value::Array(items));
    result
}

/// Bahan baku satu baris BOM.
#[derive(Debug, Clone, Default)]
pub struct BomMaterial {
    /// `item_code` bahan.
    pub rm_item_code: String,
    /// Kebutuhan per unit barang jadi.
    pub qty_per_unit: f64,
    /// Nama baris BOM.
    pub bom_detail_no: String,
    /// `source_warehouse` baris BOM.
    pub reserve_warehouse: String,
    /// Satuan stok.
    pub stock_uom: String,
    /// Deskripsi.
    pub description: String,
    /// Nama item.
    pub item_name: String,
    /// Rate dalam mata uang company per satuan stok.
    pub rate: f64,
}

/// `_get_materials_from_bom`: bahan BOM milik `item_code` (atau templatnya), phantom diurai.
pub fn materials_from_bom(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    bom_no: &str,
    exploded: bool,
) -> Result<Vec<BomMaterial>> {
    let Some(bom) = record(ctx, "BOM", bom_no)? else {
        return Ok(Vec::new());
    };
    if !applicable_bom_items(ctx, item_code)?
        .iter()
        .any(|i| i == text(&bom, "item"))
    {
        return Ok(Vec::new());
    }
    expand_bom(ctx, &bom, bom_no, exploded, 0)
}

fn expand_bom(
    ctx: &mut Ctx<'_>,
    bom: &Value,
    bom_no: &str,
    exploded: bool,
    depth: usize,
) -> Result<Vec<BomMaterial>> {
    if depth > 30 {
        return throw(format!("BOM recursion at {bom_no}"));
    }
    let child = if exploded {
        "BOM Explosion Item"
    } else {
        "BOM Item"
    };
    let query = ListQuery::filtered(vec![
        Filter::eq("parent", bom_no),
        Filter::eq("docstatus", 1),
        Filter::eq("sourced_by_supplier", 0),
    ])
    .fields(&["*"])
    .order_by("idx asc");
    let quantity = float(bom, "quantity");
    let quantity = if quantity == 0.0 { 1.0 } else { quantity };
    let mut materials = Vec::new();
    let mut phantoms = Vec::new();
    for row in all(ctx, child, &query)? {
        let per_unit = float(&row, "stock_qty") / quantity;
        if !exploded && flag(&row, "is_phantom_item") {
            phantoms.push((text(&row, "bom_no").to_string(), per_unit));
            continue;
        }
        let rate = if exploded {
            float(&row, "rate")
        } else {
            let factor = float(&row, "conversion_factor");
            float(&row, "base_rate") / if factor == 0.0 { 1.0 } else { factor }
        };
        materials.push(BomMaterial {
            rm_item_code: text(&row, "item_code").to_string(),
            qty_per_unit: per_unit,
            bom_detail_no: text(&row, "name").to_string(),
            reserve_warehouse: text(&row, "source_warehouse").to_string(),
            stock_uom: text(&row, "stock_uom").to_string(),
            description: text(&row, "description").to_string(),
            item_name: text(&row, "item_name").to_string(),
            rate,
        });
    }
    for (phantom, factor) in phantoms {
        let Some(inner) = record(ctx, "BOM", &phantom)? else {
            continue;
        };
        for mut material in expand_bom(ctx, &inner, &phantom, exploded, depth + 1)? {
            material.qty_per_unit *= factor;
            materials.push(material);
        }
    }
    Ok(materials)
}

/// `set_materials_for_subcontracted_items` untuk order: tabel `supplied_items` (atau `received_items` pada order
/// inward) dibangun ulang dari BOM item. `received_items` inward mencatat satu baris per bahan per barang jadi.
pub fn set_supplied_items_from_bom(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value) -> Result<()> {
    let inward = doctype == "Subcontracting Inward Order";
    let table = if inward {
        "received_items"
    } else {
        "supplied_items"
    };
    let child = subcontract_data(doctype).order_supplied_items;
    let items = rows(doc, "items").to_vec();
    let reserve = text(doc, "set_reserve_warehouse").to_string();
    let customer_warehouse = text(doc, "customer_warehouse").to_string();
    let mut supplied: Vec<Value> = Vec::new();
    for item in &items {
        let exploded = flag(item, "include_exploded_items");
        let received = float(item, "received_qty");
        let base = if received != 0.0 {
            received
        } else {
            float(item, "qty") + float(item, "rejected_qty")
        };
        let materials = materials_from_bom(ctx, text(item, "item_code"), text(item, "bom"), exploded)?;
        for material in materials {
            let qty = material.qty_per_unit * base * float(item, "conversion_factor");
            let name = text(item, "name");
            if inward {
                let same = supplied.iter_mut().find(|r| {
                    text(r, "reference_name") == name && text(r, "rm_item_code") == material.rm_item_code
                });
                if let Some(row) = same {
                    let total = float(row, "required_qty") + qty;
                    let total = round(ctx, total, precision(ctx, child, "required_qty"));
                    put(row, "required_qty", total);
                    continue;
                }
            }
            let mut row = Map::new();
            row.insert("idx".into(), Value::from(supplied.len() + 1));
            row.insert("main_item_code".into(), Value::from(text(item, "item_code")));
            row.insert("rm_item_code".into(), Value::from(material.rm_item_code.as_str()));
            row.insert("item_name".into(), Value::from(material.item_name));
            row.insert("description".into(), Value::from(material.description));
            row.insert("stock_uom".into(), Value::from(material.stock_uom));
            row.insert("bom_detail_no".into(), Value::from(material.bom_detail_no));
            row.insert("reference_name".into(), Value::from(name));
            row.insert(
                "conversion_factor".into(),
                Value::from(float(item, "conversion_factor")),
            );
            let required = round(ctx, qty, precision(ctx, child, "required_qty"));
            row.insert("required_qty".into(), Value::from(required));
            if inward {
                let provided = record(ctx, "Item", &material.rm_item_code)?
                    .is_some_and(|i| flag(&i, "is_customer_provided_item"));
                if provided && !customer_warehouse.is_empty() {
                    row.insert("warehouse".into(), Value::from(customer_warehouse.as_str()));
                }
            } else {
                let warehouse = [reserve.as_str(), text(item, "warehouse")]
                    .into_iter()
                    .find(|w| !w.is_empty())
                    .unwrap_or_default();
                row.insert("reserve_warehouse".into(), Value::from(warehouse));
                let amount = round(ctx, required * material.rate, precision(ctx, child, "amount"));
                row.insert("amount".into(), Value::from(amount));
                let rate = round(ctx, material.rate, precision(ctx, child, "rate"));
                row.insert("rate".into(), Value::from(rate));
            }
            supplied.push(Value::Object(row));
        }
    }
    put(doc, table, Value::Array(supplied));
    Ok(())
}

/// `validate` untuk Subcontracting Order, Subcontracting Receipt, dan Subcontracting Inward Order. Tabel bahan
/// penerimaan diisi pemanggil (butuh rate dari stock ledger).
pub fn validate(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value) -> Result<()> {
    validate_items(ctx, doctype, doc)?;
    if let Some(warehouse) = set(doc, "supplier_warehouse").map(str::to_string) {
        let owner = record(ctx, "Warehouse", &warehouse)?
            .map(|w| text(&w, "company").to_string())
            .unwrap_or_default();
        if !owner.is_empty() && owner != text(doc, "company") {
            return throw(format!(
                "Warehouse {warehouse} does not belong to Company {}",
                text(doc, "company")
            ));
        }
    }
    if doctype != "Subcontracting Receipt" {
        set_supplied_items_from_bom(ctx, doctype, doc)?;
    }
    validate_company_of_warehouses(ctx, doctype, doc)
}

/// Bahan satu barang jadi dari satu order yang masih berada di supplier.
#[derive(Debug, Clone, Default)]
pub struct Material {
    /// `(rm_item_code, barang jadi, order)`.
    pub key: (String, String, String),
    /// Qty tersisa.
    pub qty: f64,
    /// Serial no tersisa.
    pub serial_no: Vec<String>,
    /// Qty tersisa per batch.
    pub batch_no: Vec<(String, f64)>,
    /// Baris Stock Entry Detail terakhir.
    pub item_details: Value,
    /// Sisa per baris bahan order.
    pub order_rows: Vec<(String, f64)>,
    /// Qty yang dikirim (sebelum dikurangi konsumsi).
    pub sent_qty: f64,
    sent_rows: Vec<(String, f64)>,
}

fn add_to(list: &mut Vec<(String, f64)>, key: &str, qty: f64) {
    match list.iter_mut().find(|(k, _)| k == key) {
        Some((_, total)) => *total += qty,
        None => list.push((key.to_string(), qty)),
    }
}

fn serial_numbers(value: &str) -> Vec<String> {
    value
        .split(['\n', ','])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// `__get_transferred_items`: Stock Entry kirim (dan retur, negatif) untuk order.
fn transferred_materials(
    ctx: &mut Ctx<'_>,
    data: SubcontractData,
    orders: &[String],
) -> Result<Vec<Material>> {
    let query = ListQuery::filtered(vec![
        Filter::eq("docstatus", 1),
        Filter::new(data.order_field, "in", strings(orders)),
    ])
    .fields(&["name", data.order_field, "purpose", "is_return"])
    .order_by("posting_date asc, posting_time asc, creation asc");
    let mut materials: Vec<Material> = Vec::new();
    for entry in all(ctx, "Stock Entry", &query)? {
        let returned = text(&entry, "purpose") == "Material Transfer" && flag(&entry, "is_return");
        if !(returned || text(&entry, "purpose") == "Send to Subcontractor") {
            continue;
        }
        let order = text(&entry, data.order_field).to_string();
        let details = ListQuery::filtered(vec![Filter::eq("parent", text(&entry, "name"))])
            .fields(&["*"])
            .order_by("idx asc");
        for row in all(ctx, "Stock Entry Detail", &details)? {
            let qty = float(&row, "transfer_qty") * if returned { -1.0 } else { 1.0 };
            let key = (
                text(&row, "item_code").to_string(),
                text(&row, "subcontracted_item").to_string(),
                order.clone(),
            );
            let at = materials.iter().position(|m| m.key == key).unwrap_or_else(|| {
                materials.push(Material {
                    key: key.clone(),
                    item_details: row.clone(),
                    ..Material::default()
                });
                materials.len() - 1
            });
            let material = &mut materials[at];
            material.qty += qty;
            add_to(&mut material.order_rows, text(&row, data.rm_detail_field), qty);
            for serial in serial_numbers(text(&row, "serial_no")) {
                if returned {
                    material.serial_no.retain(|s| *s != serial);
                } else if !material.serial_no.contains(&serial) {
                    material.serial_no.push(serial);
                }
            }
            if let Some(batch) = set(&row, "batch_no") {
                add_to(&mut material.batch_no, batch, qty);
            }
        }
    }
    for material in &mut materials {
        material.sent_qty = material.qty;
        material.sent_rows = material.order_rows.clone();
    }
    Ok(materials)
}

/// Konsumsi Subcontracting Receipt per `(kunci, batch)`.
type Consumption = Vec<((String, String, String), Option<String>, f64)>;

fn consumption(ctx: &mut Ctx<'_>, orders: &[String], materials: &mut [Material]) -> Result<Consumption> {
    let query = ListQuery::filtered(vec![
        Filter::eq("docstatus", 1),
        Filter::new("subcontracting_order", "in", strings(orders)),
    ])
    .fields(&["name", "parent", "subcontracting_order"]);
    let received: BTreeMap<String, String> = all(ctx, "Subcontracting Receipt Item", &query)?
        .iter()
        .map(|r| {
            (
                text(r, "name").to_string(),
                text(r, "subcontracting_order").to_string(),
            )
        })
        .collect();
    let mut consumed: Consumption = Vec::new();
    if received.is_empty() {
        return Ok(consumed);
    }
    let names: Vec<&String> = received.keys().collect();
    let query = ListQuery::filtered(vec![
        Filter::eq("docstatus", 1),
        Filter::eq("parenttype", "Subcontracting Receipt"),
        Filter::new("reference_name", "in", strings(&names)),
    ])
    .fields(&["*"])
    .order_by("creation asc, idx asc");
    for row in all(ctx, "Subcontracting Receipt Supplied Item", &query)? {
        let order = received
            .get(text(&row, "reference_name"))
            .cloned()
            .unwrap_or_default();
        let key = (
            text(&row, "rm_item_code").to_string(),
            text(&row, "main_item_code").to_string(),
            order,
        );
        for serial in serial_numbers(text(&row, "serial_no")) {
            if let Some(material) = materials.iter_mut().find(|m| m.key == key) {
                material.serial_no.retain(|s| *s != serial);
            }
        }
        let batch = set(&row, "batch_no").map(str::to_string);
        let qty = float(&row, "consumed_qty");
        match consumed.iter_mut().find(|(k, b, _)| *k == key && *b == batch) {
            Some((_, _, total)) => *total += qty,
            None => consumed.push((key, batch, qty)),
        }
    }
    Ok(consumed)
}

fn batch_left(material: &Material, batch: &str) -> f64 {
    material
        .batch_no
        .iter()
        .find(|(b, _)| b == batch)
        .map_or(0.0, |(_, q)| *q)
}

fn deduct(material: &mut Material, batch: Option<&str>, qty: f64) {
    material.qty -= qty;
    if let Some(batch) = batch {
        add_to(&mut material.batch_no, batch, -qty);
    }
}

/// Transfer bahan yang sama untuk order, milik barang jadinya lebih dulu.
fn transfer_keys(materials: &[Material], key: &(String, String, String)) -> Vec<usize> {
    let mut keys: Vec<usize> = (0..materials.len())
        .filter(|&i| {
            let k = &materials[i].key;
            k.0 == key.0 && k.2 == key.2
        })
        .collect();
    keys.sort_by_key(|&i| materials[i].key != *key);
    keys
}

/// `deduct_consumed_qty`: dari transfer sendiri dulu, lalu transfer lain; sisanya kembali ke transfer sendiri.
fn deduct_consumed(materials: &mut [Material], mut consumed: Consumption) {
    for own in [true, false] {
        for (key, batch, qty) in &mut consumed {
            for i in transfer_keys(materials, key) {
                if own != (materials[i].key == *key) {
                    continue;
                }
                let left = match batch {
                    Some(batch) => batch_left(&materials[i], batch),
                    None => materials[i].qty,
                };
                let taken = qty.min(left.max(0.0));
                if taken > 0.0 {
                    deduct(&mut materials[i], batch.as_deref(), taken);
                    *qty -= taken;
                }
            }
        }
    }
    for (key, batch, qty) in consumed {
        if let Some(material) = materials.iter_mut().find(|m| m.key == key) {
            deduct(material, batch.as_deref(), qty);
        }
    }
}

/// `set_qty_left_on_order_rows`: konsumsi tiap transfer dibagi ke baris bahan order tempat ia dikirim.
fn spread_over_order_rows(ctx: &Ctx<'_>, materials: &mut [Material]) {
    let digits = precision(ctx, "Stock Entry Detail", "transfer_qty");
    for material in materials {
        let mut consumed = (material.sent_qty - material.qty).max(0.0);
        for (_, left) in &mut material.order_rows {
            let taken = consumed.min(left.max(0.0));
            *left -= taken;
            consumed -= taken;
        }
        material.qty = round(ctx, material.qty, digits);
        for (_, qty) in &mut material.batch_no {
            *qty = round(ctx, *qty, digits);
        }
    }
}

/// `get_available_materials`: bahan yang sudah dikirim untuk `orders` dikurangi yang dikonsumsi penerimaan.
pub fn get_available_materials(
    ctx: &mut Ctx<'_>,
    data: SubcontractData,
    orders: &[String],
) -> Result<Vec<Material>> {
    if orders.is_empty() {
        return Ok(Vec::new());
    }
    let mut materials = transferred_materials(ctx, data, orders)?;
    if data.order_doctype == ORDER && ctx.registry.has("Subcontracting Receipt Supplied Item") {
        let consumed = consumption(ctx, orders, &mut materials)?;
        deduct_consumed(&mut materials, consumed);
    }
    spread_over_order_rows(ctx, &mut materials);
    Ok(materials)
}

/// `set_consumed_qty_in_subcontract_order`: isi `consumed_qty` baris bahan order dari transfer dan konsumsi.
pub fn update_consumed_qty_in_order(ctx: &mut Ctx<'_>, orders: &[String]) -> Result<()> {
    if orders.is_empty() {
        return Ok(());
    }
    let data = subcontract_data(ORDER);
    let materials = get_available_materials(ctx, data, orders)?;
    let mut consumed: BTreeMap<String, f64> = BTreeMap::new();
    for material in &materials {
        for ((order_row, sent), (_, left)) in material.sent_rows.iter().zip(&material.order_rows) {
            *consumed.entry(order_row.clone()).or_default() += sent - left;
        }
    }
    let child = data.order_supplied_items;
    let digits = precision(ctx, child, "consumed_qty");
    let query = ListQuery::filtered(vec![
        Filter::eq("docstatus", 1),
        Filter::new("parent", "in", strings(orders)),
    ])
    .fields(&["name", "consumed_qty"]);
    for row in all(ctx, child, &query)? {
        let name = text(&row, "name");
        let qty = round(ctx, consumed.get(name).copied().unwrap_or(0.0), digits);
        if qty != float(&row, "consumed_qty") {
            frappe_core::store::set_value(ctx.store, child, name, &[("consumed_qty", Value::from(qty))])?;
        }
    }
    Ok(())
}

/// `get_supplied_items_cost`: biaya bahan baris penerimaan, sekaligus mengisi `amount` baris bahan.
pub fn get_supplied_items_cost(ctx: &Ctx<'_>, doc: &mut Value, item_row: &str) -> f64 {
    let digits = precision(ctx, "Subcontracting Receipt Supplied Item", "amount");
    let mut cost = 0.0;
    if let Some(supplied) = rows_mut(doc, "supplied_items") {
        for row in supplied {
            if text(row, "reference_name") == item_row {
                let amount = round(ctx, float(row, "consumed_qty") * float(row, "rate"), digits);
                put(row, "amount", amount);
                cost += amount;
            }
        }
    }
    cost
}

/// Qty yang memikul biaya: diterima, ditolak, dan process loss.
fn qty_for_costing(item: &Value) -> f64 {
    float(item, "qty") + float(item, "rejected_qty") + float(item, "process_loss_qty")
}

/// `calculate_additional_costs`: biaya yang menyasar baris tertentu, sisanya disebar menurut qty atau amount.
pub fn calculate_additional_costs(ctx: &Ctx<'_>, doctype: &str, doc: &mut Value) -> Result<()> {
    let total: f64 = rows(doc, "additional_costs")
        .iter()
        .map(|r| float(r, "amount"))
        .sum();
    put(doc, "total_additional_costs", total);
    let digits = precision(ctx, doctype, "total_additional_costs");
    let items = rows(doc, "items").to_vec();
    let finished: Vec<usize> = (0..items.len())
        .filter(|&i| {
            set(&items[i], "secondary_item_type").is_none() && set(&items[i], "valuation_type").is_none()
        })
        .collect();
    let mut costs = vec![0.0; finished.len()];
    for row in rows(doc, "additional_costs") {
        let Some(target) = set(row, "item_row") else {
            continue;
        };
        let Some(at) = finished.iter().position(|&i| text(&items[i], "name") == target) else {
            return throw(format!(
                "Row #{}: Additional Costs row targets an item row that is not a finished good.",
                row_index(row)
            ));
        };
        costs[at] += float(row, "amount");
    }
    let spread = round(ctx, total - costs.iter().sum::<f64>(), digits);
    if spread != 0.0 {
        let basis = text(doc, "distribute_additional_costs_based_on").to_string();
        let weights: Vec<f64> = finished
            .iter()
            .map(|&i| {
                if basis == "Amount" {
                    float(&items[i], "amount")
                } else {
                    qty_for_costing(&items[i])
                }
            })
            .collect();
        let total_weight: f64 = weights.iter().sum();
        if total_weight == 0.0 {
            return throw(format!(
                "Cannot distribute Additional Costs based on {basis}, as the finished goods have zero {basis}."
            ));
        }
        // Total berjalan yang dibulatkan, agar tidak ada bagian negatif dan jumlahnya tepat.
        let (mut allocated, mut cumulative) = (0.0, 0.0);
        for (cost, weight) in costs.iter_mut().zip(weights) {
            cumulative += weight;
            let share = round(ctx, spread * cumulative / total_weight, digits);
            *cost += round(ctx, share - allocated, digits);
            allocated = share;
        }
    }
    if let Some(rows) = rows_mut(doc, "items") {
        for (&i, cost) in finished.iter().zip(costs) {
            let qty = qty_for_costing(&items[i]);
            if let Some(row) = rows.get_mut(i) {
                put(
                    row,
                    "additional_cost_per_qty",
                    if qty == 0.0 { 0.0 } else { cost / qty },
                );
            }
        }
    }
    Ok(())
}

/// `get_current_stock`: stok bahan di supplier warehouse.
pub fn get_current_stock(ctx: &mut Ctx<'_>, doc: &mut Value) -> Result<()> {
    let warehouse = text(doc, "supplier_warehouse").to_string();
    if warehouse.is_empty() || rows(doc, "supplied_items").is_empty() {
        return Ok(());
    }
    let owner = record(ctx, "Warehouse", &warehouse)?
        .map(|w| text(&w, "company").to_string())
        .unwrap_or_default();
    if !owner.is_empty() && owner != text(doc, "company") {
        return throw(format!(
            "Warehouse {warehouse} does not belong to Company {}",
            text(doc, "company")
        ));
    }
    let Some(mut supplied) = rows_mut(doc, "supplied_items").map(std::mem::take) else {
        return Ok(());
    };
    let result = supplied.iter_mut().try_for_each(|row| {
        let filters = [
            ("item_code", Value::from(text(row, "rm_item_code"))),
            ("warehouse", Value::from(warehouse.as_str())),
        ];
        let actual = ctx
            .store
            .find("Bin", &filters)?
            .first()
            .map_or(0.0, |b| float(&Value::Object(b.clone()), "actual_qty"));
        put(row, "current_stock", actual);
        Ok(())
    });
    put(doc, "supplied_items", Value::Array(supplied));
    result
}

/// `set_stock_entry_type`: Stock Entry Type standar untuk `purpose`.
fn set_stock_entry_type(ctx: &mut Ctx<'_>, doc: &mut Value) -> Result<()> {
    if !ctx.registry.has("Stock Entry Type") {
        return Ok(());
    }
    let filters = [
        ("purpose", Value::from(text(doc, "purpose"))),
        ("is_standard", Value::from(1)),
    ];
    let found = ctx.store.find("Stock Entry Type", &filters)?;
    if let Some(name) = found.first().and_then(|r| r.get("name")) {
        put(doc, "stock_entry_type", name.clone());
    }
    Ok(())
}

/// Stock Entry dari order: hanya header, tabel anak diisi pemanggil.
fn stock_entry_from_order(
    ctx: &mut Ctx<'_>,
    order_doctype: &str,
    order: &str,
    field_map: &[(&str, &str)],
    field_no_map: &[&str],
    target: Option<Row>,
) -> Result<Value> {
    let mut maps = [TableMap::new(order_doctype, "Stock Entry")
        .fields(field_map)
        .skip(field_no_map)
        .require("docstatus", 1)];
    let mapped = get_mapped_doc(ctx, order_doctype, order, &mut maps, target)?;
    let mut doc = Value::Object(mapped.target);
    let tables: Vec<String> = ctx
        .doctype("Stock Entry")?
        .table_fields()
        .map(|(f, _)| f.fieldname.clone())
        .collect();
    for table in tables {
        put(&mut doc, &table, Value::Array(Vec::new()));
    }
    Ok(doc)
}

/// Qty bahan yang masih harus dikirim, dikelompokkan seperti penerimaan mengonsumsinya.
fn pending_by_material(supplied: &[Value], per_finished_good: bool) -> BTreeMap<(String, String), f64> {
    let mut pending = BTreeMap::new();
    for row in supplied {
        let finished = if per_finished_good {
            text(row, "main_item_code")
        } else {
            ""
        };
        *pending
            .entry((text(row, "rm_item_code").to_string(), finished.to_string()))
            .or_insert(0.0) += float(row, "required_qty") - float(row, "total_supplied_qty");
    }
    pending
}

/// `make_rm_stock_entry`: Stock Entry "Send to Subcontractor" untuk bahan order (`rm_items` kosong = semua).
pub fn make_rm_stock_entry(
    ctx: &mut Ctx<'_>,
    order_doctype: &str,
    order: &str,
    rm_items: &[Value],
    target: Option<Row>,
) -> Result<Value> {
    if !matches!(order_doctype, ORDER | "Purchase Order") {
        return throw(format!("Invalid order type {order_doctype}"));
    }
    let source = crate::value::document(ctx, order_doctype, order)?
        .ok_or_else(|| Error::not_found(order_doctype, order))?;
    let supplied = rows(&source, "supplied_items").to_vec();
    let items = if rm_items.is_empty() {
        if supplied.is_empty() {
            return throw("No item available for transfer.");
        }
        supplied.clone()
    } else {
        rm_items.to_vec()
    };
    let main = |row: &Value| {
        set(row, "main_item_code")
            .or_else(|| set(row, "item_code"))
            .unwrap_or_default()
            .to_string()
    };
    let mut finished: Vec<String> = Vec::new();
    for item in &items {
        let code = main(item);
        if !finished.contains(&code) {
            finished.push(code);
        }
    }
    let (no_map, detail_field) = if order_doctype == ORDER {
        ("purchase_order", "sco_rm_detail")
    } else {
        ("subcontracting_order", "po_detail")
    };
    let mut entry = stock_entry_from_order(
        ctx,
        order_doctype,
        order,
        &[("supplier_warehouse", "to_warehouse")],
        &[no_map],
        target,
    )?;
    put(&mut entry, "purpose", "Send to Subcontractor");
    let link = if order_doctype == ORDER {
        "subcontracting_order"
    } else {
        "purchase_order"
    };
    put(&mut entry, link, order);
    set_stock_entry_type(ctx, &mut entry)?;

    let backflush = setting(
        ctx,
        "Buying Settings",
        "backflush_raw_materials_of_subcontract_based_on",
    )?;
    let per_finished = order_doctype != ORDER || backflush.as_str() != Some("BOM");
    let mut pending = pending_by_material(&supplied, per_finished);
    let digits = precision(ctx, "Stock Entry Detail", "qty");
    let supplier_warehouse = text(&source, "supplier_warehouse").to_string();
    for code in &finished {
        for item in items.iter().filter(|i| main(i) == *code) {
            let rm = text(item, "rm_item_code").to_string();
            let key = (
                rm.clone(),
                if per_finished { code.clone() } else { String::new() },
            );
            let mut qty = float(item, "qty");
            if qty == 0.0 {
                let wanted = float(item, "required_qty") - float(item, "total_supplied_qty");
                let left = pending.get(&key).copied().unwrap_or(0.0);
                qty = round(ctx, wanted.min(left), digits);
            }
            if qty <= 0.0 {
                continue;
            }
            *pending.entry(key).or_insert(0.0) -= qty;
            let master = record(ctx, "Item", &rm)?.unwrap_or_default();
            let mut row = Map::new();
            row.insert(detail_field.into(), Value::from(text(item, "name")));
            row.insert("item_code".into(), Value::from(rm.as_str()));
            let item_name = set(item, "item_name").unwrap_or_else(|| text(&master, "item_name"));
            row.insert("item_name".into(), Value::from(item_name));
            row.insert("description".into(), Value::from(text(&master, "description")));
            row.insert("qty".into(), Value::from(qty));
            let source_warehouse = set(item, "warehouse").unwrap_or_else(|| text(item, "reserve_warehouse"));
            row.insert("s_warehouse".into(), Value::from(source_warehouse));
            row.insert("t_warehouse".into(), Value::from(supplier_warehouse.as_str()));
            row.insert("stock_uom".into(), Value::from(text(item, "stock_uom")));
            row.insert("subcontracted_item".into(), Value::from(code.as_str()));
            row.insert(
                "allow_alternative_item".into(),
                Value::from(i64::from(flag(&master, "allow_alternative_item"))),
            );
            if flag(item, "use_serial_batch_fields") {
                row.insert("use_serial_batch_fields".into(), Value::from(1));
                row.insert("serial_no".into(), Value::from(text(item, "serial_no")));
                row.insert("batch_no".into(), Value::from(text(item, "batch_no")));
            }
            append(&mut entry, "items", row);
        }
    }
    Ok(entry)
}

/// Baris Stock Entry retur satu bahan.
fn return_row(
    material: &Material,
    qty: f64,
    order_row: &str,
    batch: Option<&str>,
    detail_field: &str,
) -> Map<String, Value> {
    let details = &material.item_details;
    let mut row = Map::new();
    row.insert("item_code".into(), Value::from(material.key.0.as_str()));
    row.insert("item_name".into(), Value::from(text(details, "item_name")));
    row.insert("description".into(), Value::from(text(details, "description")));
    row.insert("qty".into(), Value::from(qty));
    row.insert("uom".into(), Value::from(text(details, "stock_uom")));
    row.insert("stock_uom".into(), Value::from(text(details, "stock_uom")));
    row.insert("conversion_factor".into(), Value::from(1));
    row.insert("batch_no".into(), batch.map_or(Value::Null, Value::from));
    row.insert("basic_rate".into(), Value::from(float(details, "basic_rate")));
    row.insert(detail_field.into(), Value::from(order_row));
    row.insert("s_warehouse".into(), Value::from(text(details, "t_warehouse")));
    row.insert("t_warehouse".into(), Value::from(text(details, "s_warehouse")));
    row.insert("subcontracted_item".into(), Value::from(material.key.1.as_str()));
    row.insert("use_serial_batch_fields".into(), Value::from(1));
    row
}

/// `add_return_items`: qty retur dibagi ke baris order yang diminta, masing-masing sebatas sisanya.
fn add_return_items(
    ctx: &Ctx<'_>,
    entry: &mut Value,
    material: &mut Material,
    qty: f64,
    wanted: &[String],
    batch: Option<&str>,
    detail_field: &str,
) {
    let positions: Vec<usize> = (0..material.order_rows.len())
        .filter(|&i| wanted.contains(&material.order_rows[i].0))
        .collect();
    let mut serial = material.serial_no.clone();
    let push = |entry: &mut Value, material: &Material, qty: f64, order_row: &str, serial: Vec<String>| {
        let mut row = return_row(material, qty, order_row, batch, detail_field);
        row.insert("serial_no".into(), Value::from(serial.join("\n")));
        append(entry, "items", row);
    };
    if positions.is_empty() {
        push(entry, material, qty, "", serial);
        return;
    }
    let digits = precision(ctx, "Stock Entry Detail", "qty");
    let mut remaining = qty;
    let last = positions.len() - 1;
    for (n, &i) in positions.iter().enumerate() {
        let (order_row, left) = material.order_rows[i].clone();
        let row_qty = round(
            ctx,
            if n == last { remaining } else { remaining.min(left) },
            digits,
        );
        if row_qty <= 0.0 {
            continue;
        }
        material.order_rows[i].1 -= row_qty;
        remaining -= row_qty;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let count = (row_qty.max(0.0) as usize).min(serial.len());
        let rest = serial.split_off(count);
        push(
            entry,
            material,
            row_qty,
            &order_row,
            std::mem::replace(&mut serial, rest),
        );
    }
}

/// `get_materials_from_supplier` + `make_return_stock_entry_for_subcontract`: Stock Entry pengembalian bahan yang
/// masih di supplier.
pub fn get_materials_from_supplier(
    ctx: &mut Ctx<'_>,
    order_doctype: &str,
    order: &str,
    rm_details: &[String],
) -> Result<Value> {
    let data = subcontract_data(order_doctype);
    let data = SubcontractData {
        order_field: if order_doctype == "Purchase Order" {
            "purchase_order"
        } else {
            data.order_field
        },
        rm_detail_field: if order_doctype == "Purchase Order" {
            "po_detail"
        } else {
            data.rm_detail_field
        },
        ..data
    };
    let orders = [order.to_string()];
    let materials = get_available_materials(ctx, data, &orders)?;
    if materials.is_empty() {
        return throw(format!(
            "Materials are already received against the {order_doctype} {order}"
        ));
    }
    let mut entry = stock_entry_from_order(
        ctx,
        order_doctype,
        order,
        &[],
        &["purchase_order", "subcontracting_order"],
        None,
    )?;
    put(&mut entry, "purpose", "Material Transfer");
    put(&mut entry, data.order_field, order);
    put(&mut entry, "is_return", 1);
    for mut material in materials {
        if material.qty <= 0.0 {
            continue;
        }
        if material.batch_no.is_empty() {
            let qty = material.qty;
            add_return_items(
                ctx,
                &mut entry,
                &mut material,
                qty,
                rm_details,
                None,
                data.rm_detail_field,
            );
        } else {
            for (batch, qty) in material.batch_no.clone() {
                if qty > 0.0 {
                    add_return_items(
                        ctx,
                        &mut entry,
                        &mut material,
                        qty,
                        rm_details,
                        Some(&batch),
                        data.rm_detail_field,
                    );
                }
            }
        }
    }
    set_stock_entry_type(ctx, &mut entry)?;
    Ok(entry)
}

#[derive(Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct RmStockEntryArgs {
    subcontract_order: String,
    #[serde(default)]
    rm_items: Option<Value>,
    #[serde(default)]
    order_doctype: Option<String>,
    #[serde(default)]
    target_doc: Option<Value>,
}

#[derive(Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct MaterialsArgs {
    source_name: String,
    #[serde(default)]
    args: Option<Value>,
    #[serde(default)]
    subcontract_order: Option<String>,
    #[serde(default)]
    rm_details: Option<Value>,
    #[serde(default)]
    order_doctype: Option<String>,
}

/// JSON yang boleh dikirim sebagai teks.
fn decoded(value: Option<Value>) -> Result<Value> {
    Ok(match value {
        Some(Value::String(raw)) if !raw.is_empty() => frappe_core::meta::serde_json::from_str(&raw)?,
        Some(other) => other,
        None => Value::Null,
    })
}

/// Daftarkan endpoint pemetaan bila Stock Entry dan Subcontracting Order terdaftar.
pub fn register(reg: &mut Registry) -> &mut Registry {
    if !(reg.has("Stock Entry") && reg.has(ORDER)) {
        return reg;
    }
    reg.whitelist(
        MAKE_RM_STOCK_ENTRY,
        Method::new(|ctx: &mut Ctx<'_>, a: RmStockEntryArgs| {
            let items = decoded(a.rm_items)?;
            let target = decoded(a.target_doc)?.as_object().cloned();
            make_rm_stock_entry(
                ctx,
                a.order_doctype.as_deref().unwrap_or(ORDER),
                &a.subcontract_order,
                items.as_array().map_or(&[][..], Vec::as_slice),
                target,
            )
        }),
    );
    reg.whitelist(
        GET_MATERIALS_FROM_SUPPLIER,
        Method::new(|ctx: &mut Ctx<'_>, a: MaterialsArgs| {
            let extra = decoded(a.args)?;
            let order = a
                .subcontract_order
                .or_else(|| set(&extra, "subcontract_order").map(str::to_string))
                .unwrap_or(a.source_name);
            let doctype = a
                .order_doctype
                .or_else(|| set(&extra, "order_doctype").map(str::to_string))
                .unwrap_or_else(|| ORDER.to_string());
            let rm_details = decoded(a.rm_details.or_else(|| extra.get("rm_details").cloned()))?;
            let rm_details: Vec<String> = rm_details
                .as_array()
                .map(|r| r.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            get_materials_from_supplier(ctx, &doctype, &order, &rm_details)
        }),
    );
    for doctype in ["Subcontracting Receipt", "Purchase Receipt"] {
        if reg.resource(doctype).is_none() {
            continue;
        }
        reg.doc_method(
            doctype,
            "get_current_stock",
            DocMethod::new(|ctx: &mut Ctx<'_>, row: &mut Row, _args: Value| {
                let mut doc = Value::Object(std::mem::take(row));
                let result = get_current_stock(ctx, &mut doc);
                if let Value::Object(doc) = doc {
                    *row = doc;
                }
                result.map(|()| json!(null))
            }),
        );
    }
    reg
}
