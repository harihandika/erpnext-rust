//! Subkontrak masuk (`erpnext/controllers/subcontracting_inward_controller.py`, TRX-04-009, TRX-09-010): validasi
//! Stock Entry terkait Subcontracting Inward Order, pembaruan qty order, dan `get_fg_reference_names`.
//! `doc` adalah Stock Entry dalam bentuk JSON; pemiliknya (erp_stock) memanggil fungsi ini pada siklus dokumen.
//!
//! Belum: serial/batch retur dan pengiriman (Serial and Batch Bundle), Stock Reservation Entry, pembaruan item
//! sekunder dan bahan terpakai saat Manufacture, dan status order.

use std::collections::BTreeMap;

use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::method::Method;
use frappe_core::permissions::{self, Perm};
use frappe_core::query::{Filter, ListQuery, get_all};
use frappe_core::{Ctx, Error, Registry, Result, store};

use crate::value::{
    flag, float, int, precision, put, record, round, rows, rows_mut, set, setting_flag, text, throw,
};

/// Path `get_fg_reference_names`.
pub const GET_FG_REFERENCE_NAMES: &str =
    "erpnext.controllers.subcontracting_inward_controller.get_fg_reference_names";

const ORDER: &str = "Subcontracting Inward Order";
const ORDER_ITEM: &str = "Subcontracting Inward Order Item";
const RECEIVED_ITEM: &str = "Subcontracting Inward Order Received Item";
const SECONDARY_ITEM: &str = "Subcontracting Inward Order Secondary Item";

const INWARD_PURPOSES: [&str; 6] = [
    "Receive from Customer",
    "Return Raw Material to Customer",
    "Manufacture",
    "Subcontracting Delivery",
    "Subcontracting Return",
    "Material Transfer for Manufacture",
];

fn get(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Value> {
    record(ctx, doctype, name)?.ok_or_else(|| Error::not_found(doctype, name))
}

fn customer_provided(ctx: &mut Ctx<'_>, item_code: &str) -> Result<bool> {
    Ok(record(ctx, "Item", item_code)?.is_some_and(|i| flag(&i, "is_customer_provided_item")))
}

fn secondary(item: &Value) -> bool {
    set(item, "secondary_item_type").is_some() || set(item, "valuation_type").is_some()
}

fn row_no(item: &Value) -> i64 {
    int(item, "idx")
}

/// `flt(a, p) > flt(b, p)` dengan presisi `transfer_qty`.
fn exceeds(ctx: &Ctx<'_>, a: f64, b: f64) -> bool {
    let digits = precision(ctx, "Stock Entry Detail", "transfer_qty");
    round(ctx, a, digits) > round(ctx, b, digits)
}

/// `validate_purpose`: purpose lain tidak boleh menautkan order inward.
pub fn validate_purpose(doc: &mut Value) {
    if set(doc, "subcontracting_inward_order").is_some() && !INWARD_PURPOSES.contains(&text(doc, "purpose")) {
        put(doc, "subcontracting_inward_order", Value::Null);
    }
}

/// `set_scio_detail_for_received_items`: baris tambahan memakai baris order untuk item dan barang jadi yang sama.
fn set_scio_detail_for_received_items(ctx: &mut Ctx<'_>, doc: &mut Value) -> Result<()> {
    let references: Vec<Value> = rows(doc, "items")
        .iter()
        .filter(|i| set(i, "scio_detail").is_none())
        .filter_map(|i| set(i, "against_fg").map(Value::from))
        .collect();
    if references.is_empty() {
        return Ok(());
    }
    let query = ListQuery::filtered(vec![
        Filter::eq("parent", text(doc, "subcontracting_inward_order")),
        Filter::eq("docstatus", 1),
        Filter::new("reference_name", "in", Value::Array(references)),
    ])
    .fields(&["name", "rm_item_code", "reference_name"]);
    let names: BTreeMap<(String, String), String> = get_all(ctx, RECEIVED_ITEM, &query)?
        .into_iter()
        .map(Value::Object)
        .map(|r| {
            (
                (
                    text(&r, "rm_item_code").to_string(),
                    text(&r, "reference_name").to_string(),
                ),
                text(&r, "name").to_string(),
            )
        })
        .collect();
    if let Some(items) = rows_mut(doc, "items") {
        for item in items.iter_mut().filter(|i| set(i, "scio_detail").is_none()) {
            let key = (
                text(item, "item_code").to_string(),
                text(item, "against_fg").to_string(),
            );
            if let Some(name) = names.get(&key) {
                put(item, "scio_detail", name.as_str());
            }
        }
    }
    Ok(())
}

/// `validate_material_receipt`.
fn validate_material_receipt(ctx: &mut Ctx<'_>, doc: &mut Value) -> Result<()> {
    set_scio_detail_for_received_items(ctx, doc)?;
    let mut combos: Vec<(String, String)> = Vec::new();
    let mut details: Vec<String> = Vec::new();
    for item in rows(doc, "items").to_vec() {
        let idx = row_no(&item);
        let code = text(&item, "item_code").to_string();
        if !customer_provided(ctx, &code)? {
            return throw(format!(
                "Row #{idx}: Item {code} is not a Customer Provided Item."
            ));
        }
        if let Some(detail) = set(&item, "scio_detail") {
            if details.iter().any(|d| d == detail) {
                return throw(format!(
                    "Row #{idx}: Customer Provided Item {code} cannot be added multiple times in the Subcontracting Inward process."
                ));
            }
            details.push(detail.to_string());
            if text(&get(ctx, RECEIVED_ITEM, detail)?, "rm_item_code") != code {
                return throw(format!(
                    "Row #{idx}: Item {code} mismatch. Changing the item code is not permitted, add another row instead."
                ));
            }
        } else {
            let Some(against) = set(&item, "against_fg") else {
                return throw(format!(
                    "Row #{idx}: Please select the Finished Good Item against which this Customer Provided Item will be used."
                ));
            };
            let key = (code.clone(), against.to_string());
            if combos.contains(&key) {
                return throw(format!(
                    "Row #{idx}: Customer Provided Item {code} against Subcontracting Inward Order Item {against} cannot be added multiple times."
                ));
            }
            combos.push(key);
        }
    }
    Ok(())
}

/// `validate_returns`: retur bahan ke customer atau retur barang jadi dari customer.
fn validate_returns(ctx: &mut Ctx<'_>, doc: &Value) -> Result<()> {
    let order = text(doc, "subcontracting_inward_order");
    let raw = text(doc, "purpose") == "Return Raw Material to Customer";
    let mut by_row: BTreeMap<String, f64> = BTreeMap::new();
    for item in rows(doc, "items") {
        let idx = row_no(item);
        let code = text(item, "item_code");
        let Some(detail) = set(item, "scio_detail") else {
            return throw(format!(
                "Row #{idx}: Item {code} is not a part of Subcontracting Inward Order {order}"
            ));
        };
        let mut expected = record(ctx, RECEIVED_ITEM, detail)?
            .map(|r| text(&r, "rm_item_code").to_string())
            .unwrap_or_default();
        if expected.is_empty() {
            expected = record(ctx, ORDER_ITEM, detail)?
                .map(|r| text(&r, "item_code").to_string())
                .unwrap_or_default();
        }
        if code != expected {
            return throw(format!(
                "Row #{idx}: Item {code} mismatch. Changing the item code is not permitted."
            ));
        }
        let total = by_row.entry(detail.to_string()).or_insert(0.0);
        *total += float(item, "transfer_qty");
        let total = *total;
        if raw {
            let data = get(ctx, RECEIVED_ITEM, detail)?;
            let returned = float(&data, "returned_qty") + total;
            let available = float(&data, "received_qty") - float(&data, "work_order_qty");
            if exceeds(ctx, returned, available) {
                return throw(format!(
                    "Row #{idx}: Returned quantity cannot be greater than available quantity for Item {code}"
                ));
            }
        } else {
            let data = get(ctx, ORDER_ITEM, detail)?;
            let available = float(&data, "delivered_qty") - float(&data, "returned_qty");
            if exceeds(ctx, total, available) {
                return throw(format!(
                    "Row #{idx}: Returned quantity cannot be greater than available quantity to return for Item {code}"
                ));
            }
        }
    }
    Ok(())
}

fn work_order_items(ctx: &mut Ctx<'_>, work_order: &str) -> Result<BTreeMap<String, Value>> {
    let query = ListQuery::filtered(vec![
        Filter::eq("parent", work_order),
        Filter::eq("docstatus", 1),
        Filter::eq("is_customer_provided_item", 1),
    ])
    .fields(&["*"]);
    Ok(get_all(ctx, "Work Order Item", &query)?
        .into_iter()
        .map(Value::Object)
        .map(|r| (text(&r, "item_code").to_string(), r))
        .collect())
}

fn customer_warehouse(ctx: &mut Ctx<'_>, order: &str) -> Result<String> {
    Ok(text(&get(ctx, ORDER, order)?, "customer_warehouse").to_string())
}

/// `validate_material_transfer`.
fn validate_material_transfer(ctx: &mut Ctx<'_>, doc: &Value) -> Result<()> {
    let warehouse = customer_warehouse(ctx, text(doc, "subcontracting_inward_order"))?;
    let work_order = text(doc, "work_order");
    let wanted = work_order_items(ctx, work_order)?;
    let mut by_item: BTreeMap<String, f64> = BTreeMap::new();
    for item in rows(doc, "items") {
        let code = text(item, "item_code");
        if !customer_provided(ctx, code)? {
            continue;
        }
        let idx = row_no(item);
        if text(item, "s_warehouse") != warehouse {
            return throw(format!(
                "Row #{idx}: For Customer Provided Item {code}, Source Warehouse must be {warehouse}"
            ));
        }
        let Some(wo_item) = wanted.get(code) else {
            return throw(format!(
                "Row #{idx}: Customer Provided Item {code} is not a part of Work Order {work_order}"
            ));
        };
        let total = by_item.entry(code.to_string()).or_insert(0.0);
        *total += float(item, "transfer_qty");
        let used = float(wo_item, "transferred_qty") + *total;
        let limit = float(wo_item, "required_qty").max(float(wo_item, "stock_reserved_qty"));
        if exceeds(ctx, used, limit) {
            return throw(format!(
                "Row #{idx}: Overconsumption of Customer Provided Item {code} against Work Order {work_order} is not allowed in the Subcontracting Inward process."
            ));
        }
    }
    Ok(())
}

/// `validate_manufacture`: gudang barang jadi dan batas konsumsi bahan milik customer.
fn validate_manufacture(ctx: &mut Ctx<'_>, doc: &Value) -> Result<()> {
    let work_order_name = text(doc, "work_order").to_string();
    let work_order = get(ctx, "Work Order", &work_order_name)?;
    let fg_warehouse = text(&work_order, "fg_warehouse");
    if rows(doc, "items")
        .iter()
        .find(|i| flag(i, "is_finished_item"))
        .is_some_and(|i| text(i, "t_warehouse") != fg_warehouse)
    {
        return throw(format!(
            "Target Warehouse for Finished Good must be same as Finished Good Warehouse {fg_warehouse} in Work Order {work_order_name} linked to the Subcontracting Inward Order."
        ));
    }
    let skip_transfer = flag(&work_order, "skip_transfer");
    let order = text(doc, "subcontracting_inward_order").to_string();
    // item_code -> (sudah dikonsumsi, tersedia)
    let mut lookup: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    if skip_transfer {
        let query = ListQuery::filtered(vec![
            Filter::eq("docstatus", 1),
            Filter::eq("parent", order.as_str()),
            Filter::eq(
                "reference_name",
                text(&work_order, "subcontracting_inward_order_item"),
            ),
        ])
        .fields(&["*"]);
        for row in get_all(ctx, RECEIVED_ITEM, &query)? {
            let row = Value::Object(row);
            lookup.insert(
                text(&row, "rm_item_code").to_string(),
                (
                    float(&row, "consumed_qty"),
                    float(&row, "received_qty") - float(&row, "returned_qty"),
                ),
            );
        }
    } else {
        for (code, row) in work_order_items(ctx, &work_order_name)? {
            lookup.insert(
                code,
                (float(&row, "consumed_qty"), float(&row, "transferred_qty")),
            );
        }
    }
    let warehouse = if skip_transfer {
        Some(customer_warehouse(ctx, &order)?)
    } else {
        None
    };
    let mut by_item: BTreeMap<String, f64> = BTreeMap::new();
    for item in rows(doc, "items") {
        let code = text(item, "item_code");
        if flag(item, "is_finished_item") || secondary(item) || !customer_provided(ctx, code)? {
            continue;
        }
        let idx = row_no(item);
        let Some(&(consumed, available)) = lookup.get(code) else {
            return throw(if skip_transfer {
                format!("Row #{idx}: Customer Provided Item {code} is not a part of {ORDER} {order}")
            } else {
                format!(
                    "Row #{idx}: Customer Provided Item {code} is not a part of Work Order {work_order_name}"
                )
            });
        };
        let total = by_item.entry(code.to_string()).or_insert(0.0);
        *total += float(item, "transfer_qty");
        if exceeds(ctx, consumed + *total, available) {
            return throw(if skip_transfer {
                format!(
                    "Row #{idx}: Customer Provided Item {code} exceeds quantity available through Subcontracting Inward Order"
                )
            } else {
                format!(
                    "Row #{idx}: Overconsumption of Customer Provided Item {code} against Work Order {work_order_name} is not allowed in the Subcontracting Inward process."
                )
            });
        }
        if let Some(warehouse) = &warehouse {
            if text(item, "s_warehouse") != warehouse {
                return throw(format!(
                    "Row #{idx}: For Customer Provided Item {code}, Source Warehouse must be {warehouse}"
                ));
            }
        }
    }
    Ok(())
}

/// `validate_delivery_on_save`: qty kirim dibatasi qty yang diproduksi (dan dipesan) dikurangi yang terkirim.
fn validate_delivery_on_save(ctx: &mut Ctx<'_>, doc: &Value) -> Result<()> {
    let order = text(doc, "subcontracting_inward_order");
    let overproduced = setting_flag(ctx, "Selling Settings", "allow_delivery_of_overproduced_qty")?;
    let mut by_row: BTreeMap<String, f64> = BTreeMap::new();
    for item in rows(doc, "items") {
        let idx = row_no(item);
        let code = text(item, "item_code");
        let Some(detail) = set(item, "scio_detail") else {
            return throw(format!(
                "Row #{idx}: Item {code} is not a part of Subcontracting Inward Order {order}"
            ));
        };
        let total = by_row.entry(detail.to_string()).or_insert(0.0);
        *total += float(item, "transfer_qty");
        let total = *total;
        let (row, allowed) = match record(ctx, ORDER_ITEM, detail)?.filter(|r| int(r, "docstatus") == 1) {
            Some(row) => {
                let produced = float(&row, "produced_qty");
                let allowed = if overproduced {
                    produced
                } else {
                    produced.min(float(&row, "qty"))
                };
                let allowed = allowed - float(&row, "delivered_qty");
                (row, allowed)
            }
            None => {
                let row = get(ctx, SECONDARY_ITEM, detail)?;
                let allowed = float(&row, "produced_qty") - float(&row, "delivered_qty");
                (row, allowed)
            }
        };
        if exceeds(ctx, total, allowed) {
            return throw(format!(
                "Row #{idx}: Quantity of Item {code} cannot be more than {} {} against Subcontracting Inward Order {order}",
                frappe_core::float::py_repr(allowed),
                text(&row, "stock_uom")
            ));
        }
    }
    Ok(())
}

/// `validate_subcontracting_inward`: dijalankan pada validate Stock Entry.
pub fn validate(ctx: &mut Ctx<'_>, doc: &mut Value) -> Result<()> {
    let order = text(doc, "subcontracting_inward_order").to_string();
    let purpose = text(doc, "purpose").to_string();
    if order.is_empty() {
        return Ok(());
    }
    match purpose.as_str() {
        "Receive from Customer" => validate_material_receipt(ctx, doc)?,
        "Return Raw Material to Customer" | "Subcontracting Return" => validate_returns(ctx, doc)?,
        "Material Transfer for Manufacture" => validate_material_transfer(ctx, doc)?,
        "Manufacture" => validate_manufacture(ctx, doc)?,
        _ => {}
    }
    // `set_allow_zero_valuation_rate`.
    if matches!(
        purpose.as_str(),
        "Subcontracting Delivery" | "Subcontracting Return" | "Manufacture"
    ) {
        if let Some(items) = rows_mut(doc, "items") {
            for item in items {
                if (flag(item, "is_finished_item") || secondary(item)) && float(item, "valuation_rate") == 0.0
                {
                    put(item, "allow_zero_valuation_rate", 1);
                }
            }
        }
    }
    // `validate_warehouse_`.
    if matches!(
        purpose.as_str(),
        "Receive from Customer" | "Return Raw Material to Customer" | "Material Transfer for Manufacture"
    ) {
        let warehouse = customer_warehouse(ctx, &order)?;
        for item in rows(doc, "items") {
            if purpose == "Material Transfer for Manufacture"
                && !customer_provided(ctx, text(item, "item_code"))?
            {
                continue;
            }
            let actual = set(item, "s_warehouse").unwrap_or_else(|| text(item, "t_warehouse"));
            if actual != warehouse {
                let side = if set(item, "t_warehouse").is_some() {
                    "Target"
                } else {
                    "Source"
                };
                return throw(format!(
                    "Row #{}: {side} Warehouse must be same as Customer Warehouse {warehouse} from the linked Subcontracting Inward Order",
                    row_no(item)
                ));
            }
        }
    }
    if purpose == "Subcontracting Delivery" {
        validate_delivery_on_save(ctx, doc)?;
    }
    // `update_customer_provided_item_cost`.
    if purpose == "Receive from Customer" {
        let digits = precision(ctx, "Stock Entry Detail", "basic_rate");
        if let Some(items) = rows_mut(doc, "items") {
            for item in items {
                let qty = float(item, "transfer_qty");
                if qty == 0.0 {
                    continue;
                }
                let cost = float(item, "basic_rate") + float(item, "additional_cost") / qty;
                put(item, "valuation_rate", 0);
                put(item, "customer_provided_item_cost", round(ctx, cost, digits));
            }
        }
    }
    Ok(())
}

/// Validasi sebelum pembatalan (`validate_subcontracting_inward_cancel` dan bagian cancel).
pub fn validate_cancel(ctx: &mut Ctx<'_>, doc: &Value) -> Result<()> {
    if set(doc, "subcontracting_inward_order").is_none() {
        return Ok(());
    }
    match text(doc, "purpose") {
        "Receive from Customer" => {
            for item in rows(doc, "items") {
                let data = get(ctx, RECEIVED_ITEM, text(item, "scio_detail"))?;
                let remaining =
                    float(&data, "received_qty") - float(&data, "returned_qty") - float(item, "transfer_qty");
                if remaining < float(&data, "work_order_qty") {
                    return throw(format!(
                        "Row #{}: Work Order exists against full or partial quantity of Item {}",
                        row_no(item),
                        text(item, "item_code")
                    ));
                }
            }
        }
        "Manufacture" => {
            let work_order = get(ctx, "Work Order", text(doc, "work_order"))?;
            let fg = get(
                ctx,
                ORDER_ITEM,
                text(&work_order, "subcontracting_inward_order_item"),
            )?;
            if float(&fg, "produced_qty") < float(&fg, "delivered_qty") {
                return throw(
                    "Cannot cancel this Manufacturing Stock Entry as quantity of Finished Good produced cannot be less than quantity delivered in the linked Subcontracting Inward Order.",
                );
            }
        }
        "Subcontracting Delivery" => {
            for item in rows(doc, "items").iter().filter(|i| !secondary(i)) {
                let data = get(ctx, ORDER_ITEM, text(item, "scio_detail"))?;
                if float(&data, "returned_qty") > float(&data, "delivered_qty") {
                    return throw(format!(
                        "Row #{}: Cannot cancel this Stock Entry as returned quantity cannot be greater than delivered quantity for Item {} in the linked Subcontracting Inward Order",
                        row_no(item),
                        text(item, "item_code")
                    ));
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn add_qty(ctx: &mut Ctx<'_>, doctype: &str, name: &str, field: &str, qty: f64) -> Result<()> {
    let row = get(ctx, doctype, name)?;
    let value = float(&row, field) + qty;
    store::set_value(ctx.store, doctype, name, &[(field, Value::from(value))])
}

/// `update_inward_order_item` dan retur bahan: qty terkirim, diretur, atau bahan diretur (negatif saat batal).
pub fn update_order_quantities(ctx: &mut Ctx<'_>, doc: &Value, submit: bool) -> Result<()> {
    if set(doc, "subcontracting_inward_order").is_none() {
        return Ok(());
    }
    let sign = if submit { 1.0 } else { -1.0 };
    let field = match text(doc, "purpose") {
        "Subcontracting Delivery" => "delivered_qty",
        "Subcontracting Return" | "Return Raw Material to Customer" => "returned_qty",
        _ => return Ok(()),
    };
    let raw = text(doc, "purpose") == "Return Raw Material to Customer";
    for item in rows(doc, "items") {
        let doctype = if raw {
            RECEIVED_ITEM
        } else if secondary(item) {
            SECONDARY_ITEM
        } else {
            ORDER_ITEM
        };
        add_qty(
            ctx,
            doctype,
            text(item, "scio_detail"),
            field,
            sign * float(item, "transfer_qty"),
        )?;
    }
    Ok(())
}

/// `update_inward_order_received_items_for_raw_materials_receipt` untuk baris yang sudah ada di order: qty diterima
/// dan rate rata-rata tertimbang atas saldo di tangan. Baris tambahan (tanpa `scio_detail`) belum dibuat.
pub fn update_received_items(ctx: &mut Ctx<'_>, doc: &Value, submit: bool) -> Result<()> {
    if set(doc, "subcontracting_inward_order").is_none() || text(doc, "purpose") != "Receive from Customer" {
        return Ok(());
    }
    let digits = precision(ctx, "Stock Entry Detail", "customer_provided_item_cost");
    for item in rows(doc, "items") {
        let Some(detail) = set(item, "scio_detail") else {
            return throw(format!(
                "Row #{}: Adding new items to {ORDER} is not supported yet",
                row_no(item)
            ));
        };
        let row = get(ctx, RECEIVED_ITEM, detail)?;
        let qty = float(item, "transfer_qty") * if submit { 1.0 } else { -1.0 };
        let balance = float(&row, "received_qty") - float(&row, "returned_qty") - float(&row, "consumed_qty");
        let new_balance = balance + qty;
        let rate = if new_balance > 0.0 {
            let total = float(&row, "rate") * balance + float(item, "customer_provided_item_cost") * qty;
            round(ctx, total / new_balance, digits)
        } else {
            0.0
        };
        store::set_value(
            ctx.store,
            RECEIVED_ITEM,
            detail,
            &[
                ("received_qty", Value::from(float(&row, "received_qty") + qty)),
                ("rate", Value::from(rate)),
            ],
        )?;
    }
    Ok(())
}

/// `get_fg_reference_names`: `[name, item_code, delivery_warehouse]` barang jadi order.
pub fn get_fg_reference_names(
    ctx: &mut Ctx<'_>,
    txt: &str,
    start: usize,
    page_len: usize,
    parent: &str,
) -> Result<Vec<Value>> {
    if parent.is_empty() {
        return Ok(Vec::new());
    }
    let order = store::get(ctx.store, ORDER, parent)?;
    permissions::check(ctx, ORDER, Perm::Read, order.as_ref())?;
    let mut query = ListQuery::filtered(vec![Filter::eq("parent", parent), Filter::eq("docstatus", 1)])
        .fields(&["name", "item_code", "delivery_warehouse"])
        .order_by("idx asc");
    query.or_filters = vec![
        Filter::new("name", "like", format!("%{txt}%")),
        Filter::new("item_code", "like", format!("%{txt}%")),
    ];
    query.limit_start = start;
    query.limit = Some(page_len);
    Ok(get_all(ctx, ORDER_ITEM, &query)?
        .into_iter()
        .map(Value::Object)
        .map(|r| json!([r.get("name"), r.get("item_code"), r.get("delivery_warehouse")]))
        .collect())
}

#[derive(Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct SearchArgs {
    #[serde(default)]
    txt: Option<String>,
    #[serde(default)]
    start: Option<usize>,
    #[serde(default)]
    page_len: Option<usize>,
    #[serde(default)]
    filters: Option<Value>,
}

/// Daftarkan endpoint pencarian bila order inward terdaftar.
pub fn register(reg: &mut Registry) -> &mut Registry {
    if reg.has(ORDER_ITEM) {
        reg.whitelist(
            GET_FG_REFERENCE_NAMES,
            Method::new(|ctx: &mut Ctx<'_>, a: SearchArgs| {
                let filters = match a.filters {
                    Some(Value::String(raw)) => frappe_core::meta::serde_json::from_str(&raw)?,
                    Some(other) => other,
                    None => Value::Null,
                };
                get_fg_reference_names(
                    ctx,
                    a.txt.as_deref().unwrap_or(""),
                    a.start.unwrap_or(0),
                    a.page_len.unwrap_or(20),
                    text(&filters, "parent"),
                )
            }),
        );
    }
    reg
}
