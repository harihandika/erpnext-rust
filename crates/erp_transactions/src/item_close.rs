//! Tutup dan buka kembali baris item (`erpnext/controllers/item_close.py`).
//!
//! Endpoint hanya didaftarkan bila controller Sales Order dan Purchase Order dilayani Rust. Belum: validasi dan
//! efek milik modul (stok reserved, qty di Bin, Blanket Order, subcontracting); persen tagihan dihitung dari
//! `billed_amt`/`amount`.

use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::method::Method;
use frappe_core::permissions::{self, Perm};
use frappe_core::{Ctx, Registry, Result, Row, collab, num, store};

use crate::status_updater::{determine_status, row_percentage, set_status};
use crate::value::throw;

/// Path `update_closed_status`.
pub const UPDATE_CLOSED_STATUS: &str = "erpnext.controllers.item_close.update_closed_status";

/// DocType yang barisnya bisa ditutup, beserta status yang dipakai tombol Re-open-nya (`REOPEN_STATUS`).
const REOPEN_STATUS: [(&str, &str); 5] = [
    ("Purchase Order", "Submitted"),
    ("Sales Order", "Draft"),
    ("Delivery Note", "Submitted"),
    ("Purchase Receipt", "Submitted"),
    ("Blanket Order", "Submitted"),
];

/// Field persen yang menganggap baris tertutup sudah tuntas.
const SETTLED_BY_CLOSE: [&str; 4] = ["per_ordered", "per_received", "per_delivered", "per_billed"];

/// `has_closable_items`.
pub fn has_closable_items(doctype: &str) -> bool {
    REOPEN_STATUS.iter().any(|(d, _)| *d == doctype)
}

/// `closed_rows_settle`: baris tertutup dianggap tuntas untuk field persen ini.
pub fn closed_rows_settle(ctx: &Ctx<'_>, parent: &str, item_doctype: &str, percentage_field: &str) -> bool {
    SETTLED_BY_CLOSE.contains(&percentage_field)
        && has_closable_items(parent)
        && ctx
            .doctype(item_doctype)
            .is_ok_and(|m| m.field("closed").is_some())
}

fn number(row: &Row, key: &str) -> f64 {
    num::flt(row.get(key).unwrap_or(&Value::Null))
        .to_string()
        .parse()
        .unwrap_or(0.0)
}

fn closed(row: &Row) -> bool {
    num::cint(row.get("closed").unwrap_or(&Value::Null), 0) != 0
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// `is_item_closable`: masih ada yang belum selesai di baris ini.
pub fn is_item_closable(doctype: &str, row: &Row) -> bool {
    let unbilled = number(row, "billed_amt").abs() < number(row, "amount").abs();
    let pending = match doctype {
        "Sales Order" => number(row, "delivered_qty") < number(row, "qty"),
        "Purchase Order" => number(row, "received_qty") < number(row, "qty"),
        "Blanket Order" => number(row, "ordered_qty") < number(row, "qty"),
        _ => false,
    };
    pending || unbilled
}

/// `validate_parent_reopen`: induk yang semua barisnya tertutup tidak boleh dibuka langsung.
pub fn validate_parent_reopen(name: &str, rows: &[Row]) -> Result<()> {
    if !rows.is_empty() && rows.iter().all(closed) {
        return throw(format!(
            "Every row of <strong>{name}</strong> is closed. Reopen the rows you need instead, using \
             <strong>Reopen Items</strong>."
        ));
    }
    Ok(())
}

/// `clear_closed_rows_on_amend`: dokumen amend mulai tanpa baris tertutup.
pub fn clear_closed_rows_on_amend(doctype: &str, is_new: bool, doc: &mut Value) {
    let amended = doc
        .get("amended_from")
        .and_then(Value::as_str)
        .is_some_and(|a| !a.is_empty());
    if !is_new || !amended || !has_closable_items(doctype) {
        return;
    }
    if let Some(rows) = crate::value::rows_mut(doc, "items") {
        for row in rows {
            crate::value::put(row, "closed", 0);
        }
    }
}

/// `is_bundle_of_closed_row`: baris Packed Item mengikuti baris induk yang membundelnya.
pub fn is_bundle_of_closed_row(ctx: &mut Ctx<'_>, packed_item: &Row) -> Result<bool> {
    let detail = text(packed_item, "parent_detail_docname");
    let parent = text(packed_item, "parenttype");
    let child = format!("{parent} Item");
    if detail.is_empty() || parent.is_empty() || !ctx.registry.has(&child) {
        return Ok(false);
    }
    Ok(store::get(ctx.store, &child, detail)?.is_some_and(|row| closed(&row)))
}

/// Argumen `update_closed_status`.
#[derive(Debug, Clone, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct CloseArgs {
    /// DocType induk.
    pub doctype: String,
    /// Nama dokumen.
    pub name: String,
    /// Daftar nama baris, atau teks JSON-nya.
    pub item_names: Value,
    /// 1 = tutup, 0 = buka.
    #[serde(default)]
    pub closed: Value,
}

fn items_of(ctx: &mut Ctx<'_>, child: &str, doctype: &str, name: &str) -> Result<Vec<Row>> {
    let mut rows = ctx.store.find(
        child,
        &[
            ("parent", Value::from(name)),
            ("parenttype", Value::from(doctype)),
        ],
    )?;
    rows.sort_by_key(|r| num::cint(r.get("idx").unwrap_or(&Value::Null), 0));
    Ok(rows)
}

fn set_parent(ctx: &mut Ctx<'_>, doctype: &str, name: &str, values: &[(&str, Value)]) -> Result<()> {
    let mut values = values.to_vec();
    let now = ctx.now().format("%Y-%m-%d %H:%M:%S%.6f").to_string();
    values.push(("modified", Value::from(now)));
    values.push(("modified_by", Value::from(ctx.user.clone())));
    store::set_value(ctx.store, doctype, name, &values)
}

/// Persen progres induk dari baris-barisnya (`on_item_close_status_change`).
fn recalculate(ctx: &mut Ctx<'_>, doctype: &str, name: &str, rows: &[Row]) -> Result<()> {
    type Progress = (
        &'static str,
        &'static str,
        &'static str,
        Option<(&'static str, &'static str)>,
    );
    let delivered: Progress = (
        "per_delivered",
        "qty",
        "delivered_qty",
        Some(("delivery_status", "Delivered")),
    );
    let billed: Progress = (
        "per_billed",
        "amount",
        "billed_amt",
        Some(("billing_status", "Billed")),
    );
    let rules: Vec<Progress> = match doctype {
        "Sales Order" => vec![delivered, billed],
        "Purchase Order" => vec![("per_received", "qty", "received_qty", None), billed],
        "Delivery Note" | "Purchase Receipt" => vec![billed],
        _ => Vec::new(),
    };
    let meta = ctx.doctype(doctype)?;
    for (percent, reference, field, status) in rules {
        if meta.field(percent).is_none() {
            continue;
        }
        let counted: Vec<Row> = rows
            .iter()
            .filter(|r| {
                percent != "per_delivered"
                    || num::cint(r.get("skip_delivery").unwrap_or(&Value::Null), 0) == 0
            })
            .cloned()
            .collect();
        // Semua baris dikecualikan (`exclude_field`): dianggap penuh.
        let value = if counted.is_empty() {
            100.0
        } else {
            row_percentage(&counted, reference, field, true)
        };
        let mut values = vec![(percent, serde_json::to_value(value)?)];
        if let Some((status_field, keyword)) = status.filter(|(f, _)| meta.field(f).is_some()) {
            values.push((status_field, Value::from(determine_status(value, keyword))));
        }
        set_parent(ctx, doctype, name, &values)?;
    }
    Ok(())
}

/// `update_closed_status`: tutup atau buka baris, hitung ulang progres, lalu tutup/buka induknya.
pub fn update_closed_status(ctx: &mut Ctx<'_>, args: CloseArgs) -> Result<()> {
    let doctype = args.doctype.as_str();
    let Some((_, reopen)) = REOPEN_STATUS.iter().find(|(d, _)| *d == doctype) else {
        return throw(format!("Rows of {doctype} cannot be closed individually"));
    };
    let close = i64::from(num::cint(&args.closed, 0) != 0);
    let names: Vec<String> = match &args.item_names {
        Value::String(json) => serde_json::from_str(json).unwrap_or_default(),
        other => serde_json::from_value(other.clone()).unwrap_or_default(),
    };
    if names.is_empty() {
        return throw("Select at least one row");
    }
    let name = args.name.as_str();
    let meta = ctx.doctype(doctype)?;
    let Some(doc) = store::get(ctx.store, doctype, name)? else {
        return Err(frappe_core::Error::not_found(doctype, name));
    };
    permissions::check(ctx, doctype, Perm::Submit, Some(&doc))?;
    if num::cint(doc.get("docstatus").unwrap_or(&Value::Null), 0) != 1 {
        return throw(format!("{doctype} {name} is not submitted"));
    }
    let Some(child) = meta.field("items").and_then(|f| f.options.clone()) else {
        return throw(format!("{doctype} has no items table"));
    };
    let rows = items_of(ctx, &child, doctype, name)?;
    let changed: Vec<&Row> = rows
        .iter()
        .filter(|r| names.iter().any(|n| n == text(r, "name")) && i64::from(closed(r)) != close)
        .collect();
    if changed.is_empty() {
        return Ok(());
    }
    if close == 1 {
        if let Some(row) = changed.iter().find(|r| !is_item_closable(doctype, r)) {
            return throw(format!(
                "Row #{}: <strong>{}</strong> is already completed in full, so there is nothing to close",
                num::cint(row.get("idx").unwrap_or(&Value::Null), 0),
                text(row, "item_code")
            ));
        }
    }
    for row in &changed {
        store::set_value(
            ctx.store,
            &child,
            text(row, "name"),
            &[("closed", Value::from(close))],
        )?;
    }
    let rows = items_of(ctx, &child, doctype, name)?;
    recalculate(ctx, doctype, name, &rows)?;
    let status = text(&doc, "status");
    // Sales Order dan kawan-kawan tidak punya aturan status berbasis method di jalur ini.
    let method = |_: &str| false;
    if close == 1 {
        if status != "Closed" && rows.iter().all(closed) {
            set_parent(ctx, doctype, name, &[("status", Value::from("Closed"))])?;
            if ctx.registry.has("Comment") {
                collab::add_comment(ctx, doctype, name, "Label", "Closed")?;
            }
        }
    } else if status == "Closed" {
        set_parent(ctx, doctype, name, &[("status", Value::from(*reopen))])?;
    }
    set_status(ctx, doctype, name, &method, true)
}

/// Mendaftarkan endpoint bila CRUD Sales Order dan Purchase Order dilayani Rust.
pub fn register(reg: &mut Registry) -> &mut Registry {
    if reg.resource("Sales Order").is_some() && reg.resource("Purchase Order").is_some() {
        reg.whitelist(
            UPDATE_CLOSED_STATUS,
            Method::new(update_closed_status).methods(&["POST"]),
        );
    }
    reg
}
