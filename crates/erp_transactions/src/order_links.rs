//! Tautan order -> pengiriman/penerimaan -> invoice: validasi rujukan, jumlah terpenuhi dan tertagih di dokumen
//! sumber (lewat [`crate::status_updater`]), dan batas kelebihan (`validate_qty`/`check_overflow_with_allowance`).
//!
//! Belum: retur, order `Closed` per baris, pembagian tagihan FIFO ke beberapa Delivery Note / Purchase Receipt
//! (invoice harus menunjuk baris pengiriman/penerimaan bila sudah ada).

use frappe_core::meta::serde::Serialize;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::num::{cint, flt};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, single};

use crate::status_updater::{UpdateRule, check_overflow, set_status, update_qty};

/// Satu jenis tautan dari baris dokumen ke baris dokumen sumber.
#[derive(Debug, Clone, Copy)]
pub struct Relation {
    /// DocType baris yang sedang diproses, mis. `Delivery Note Item`.
    pub source_dt: &'static str,
    /// Field nama dokumen sumber di baris, mis. `against_sales_order`.
    pub parent_field: &'static str,
    /// Field nama baris sumber, mis. `so_detail`.
    pub detail_field: &'static str,
    /// Dokumen sumber, mis. `Sales Order`.
    pub target: &'static str,
    /// Baris dokumen sumber, mis. `Sales Order Item`.
    pub target_item: &'static str,
    /// `customer` atau `supplier`.
    pub party: &'static str,
    /// `qty` (pengiriman/penerimaan) atau `amount` (penagihan).
    pub measure: &'static str,
    /// Field di baris sumber yang diisi, mis. `delivered_qty`, `billed_amt`.
    pub done_field: &'static str,
    /// Field persen di dokumen sumber.
    pub percent_field: &'static str,
    /// Field status turunan dan kata kuncinya.
    pub status_field: Option<(&'static str, &'static str)>,
}

macro_rules! relation {
    ($source:literal, $parent:literal, $detail:literal, $target:literal, $party:literal, $measure:literal,
     $done:literal, $percent:literal, $status:expr) => {
        Relation {
            source_dt: $source,
            parent_field: $parent,
            detail_field: $detail,
            target: $target,
            target_item: concat!($target, " Item"),
            party: $party,
            measure: $measure,
            done_field: $done,
            percent_field: $percent,
            status_field: $status,
        }
    };
}

/// Delivery Note -> Sales Order.
pub const DN_SO: Relation = relation!(
    "Delivery Note Item",
    "against_sales_order",
    "so_detail",
    "Sales Order",
    "customer",
    "qty",
    "delivered_qty",
    "per_delivered",
    Some(("delivery_status", "Delivered"))
);
/// Sales Invoice -> Sales Order.
pub const SI_SO: Relation = relation!(
    "Sales Invoice Item",
    "sales_order",
    "so_detail",
    "Sales Order",
    "customer",
    "amount",
    "billed_amt",
    "per_billed",
    Some(("billing_status", "Billed"))
);
/// Sales Invoice -> Delivery Note.
pub const SI_DN: Relation = relation!(
    "Sales Invoice Item",
    "delivery_note",
    "dn_detail",
    "Delivery Note",
    "customer",
    "amount",
    "billed_amt",
    "per_billed",
    None
);
/// Purchase Receipt -> Purchase Order.
pub const PR_PO: Relation = relation!(
    "Purchase Receipt Item",
    "purchase_order",
    "purchase_order_item",
    "Purchase Order",
    "supplier",
    "qty",
    "received_qty",
    "per_received",
    None
);
/// Purchase Invoice -> Purchase Order.
pub const PI_PO: Relation = relation!(
    "Purchase Invoice Item",
    "purchase_order",
    "po_detail",
    "Purchase Order",
    "supplier",
    "amount",
    "billed_amt",
    "per_billed",
    None
);
/// Purchase Invoice -> Purchase Receipt.
pub const PI_PR: Relation = relation!(
    "Purchase Invoice Item",
    "purchase_receipt",
    "pr_detail",
    "Purchase Receipt",
    "supplier",
    "amount",
    "billed_amt",
    "per_billed",
    None
);

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn number(row: &Row, key: &str) -> f64 {
    row.get(key)
        .map_or(0.0, |v| flt(v).to_string().parse().unwrap_or(0.0))
}

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

/// Baris dokumen dalam bentuk [`Row`].
pub fn to_rows<T: Serialize>(items: &[T]) -> Result<Vec<Row>> {
    items
        .iter()
        .map(|item| match serde_json::to_value(item)? {
            Value::Object(row) => Ok(row),
            _ => throw("row must serialize to an object"),
        })
        .collect()
}

/// Dokumen lain (mis. dibuat Python di database bersama) yang menyumbang jumlah dengan cara yang belum dihitung di
/// sini. Menghitung ulang akan menimpa nilainya, jadi ditolak.
fn reject_uncounted(ctx: &mut Ctx<'_>, relation: &Relation, idx: usize, detail: &str) -> Result<()> {
    // (baris, dokumen, field penunjuk, flag dokumen yang membuat baris itu ikut atau tidak ikut dijumlah)
    let checks: &[(&str, &str, &str, &str)] = match (relation.target, relation.measure) {
        ("Sales Order", "qty") => &[("Sales Invoice Item", "Sales Invoice", "so_detail", "update_stock")],
        ("Purchase Order", "qty") => &[(
            "Purchase Invoice Item",
            "Purchase Invoice",
            "po_detail",
            "update_stock",
        )],
        ("Sales Order", _) => &[("Sales Invoice Item", "Sales Invoice", "so_detail", "is_return")],
        ("Delivery Note", _) => &[("Sales Invoice Item", "Sales Invoice", "dn_detail", "is_return")],
        ("Purchase Order", _) => &[(
            "Purchase Invoice Item",
            "Purchase Invoice",
            "po_detail",
            "is_return",
        )],
        ("Purchase Receipt", _) => &[(
            "Purchase Invoice Item",
            "Purchase Invoice",
            "pr_detail",
            "is_return",
        )],
        _ => &[],
    };
    for (item, parent, field, flag) in checks {
        if !ctx.registry.has(item) || !ctx.registry.has(parent) {
            continue;
        }
        let filters = [(*field, Value::from(detail)), ("docstatus", Value::from(1))];
        for row in ctx.store.find(item, &filters)? {
            let document = store::get(ctx.store, parent, text(&row, "parent"))?.unwrap_or_default();
            if document.get(*flag).is_some_and(|v| cint(v, 0) != 0) {
                return throw(format!(
                    "Row #{idx}: {parent} {} ({flag}) also counts against this line, which is not supported yet",
                    text(&row, "parent")
                ));
            }
        }
    }
    // Tagihan Delivery Note / Purchase Receipt: bagian dari invoice yang hanya menunjuk order dibagi FIFO di Python.
    let shared: Option<(&str, &str, &str, &str)> = match relation.target {
        "Delivery Note" => Some((
            "Delivery Note Item",
            "so_detail",
            "Sales Invoice Item",
            "dn_detail",
        )),
        "Purchase Receipt" => Some((
            "Purchase Receipt Item",
            "purchase_order_item",
            "Purchase Invoice Item",
            "pr_detail",
        )),
        _ => None,
    };
    if let Some((fulfilment, order_field, invoice, link)) = shared {
        let line = store::get(ctx.store, fulfilment, detail)?.unwrap_or_default();
        let order = text(&line, order_field);
        if !order.is_empty() && ctx.registry.has(invoice) {
            let field = if relation.target == "Delivery Note" {
                "so_detail"
            } else {
                "po_detail"
            };
            let filters = [(field, Value::from(order)), ("docstatus", Value::from(1))];
            if ctx
                .store
                .find(invoice, &filters)?
                .iter()
                .any(|r| text(r, link).is_empty())
            {
                return throw(format!(
                    "Row #{idx}: this order line was also billed without {link}, which is not supported yet"
                ));
            }
        }
    }
    Ok(())
}

/// Rujukan tiap baris harus menunjuk dokumen sumber submit yang cocok. `header` = company, currency, dan pihak.
pub fn validate(
    ctx: &mut Ctx<'_>,
    header: (&str, &str, &str),
    rows: &[Row],
    relations: &[Relation],
) -> Result<()> {
    let (company, currency, party) = header;
    for relation in relations {
        for (i, row) in rows.iter().enumerate() {
            let idx = i + 1;
            let (parent, detail) = (text(row, relation.parent_field), text(row, relation.detail_field));
            if parent.is_empty() && detail.is_empty() {
                continue;
            }
            let target = relation.target;
            if parent.is_empty() || detail.is_empty() {
                return throw(format!(
                    "Row #{idx}: {} and {} must be set together",
                    relation.parent_field, relation.detail_field
                ));
            }
            if !ctx.registry.has(target) {
                return throw(format!("Row #{idx}: Linking to {target} is not available"));
            }
            let Some(document) = store::get(ctx.store, target, parent)? else {
                return throw(format!("Row #{idx}: {target} {parent} does not exist"));
            };
            if document.get("docstatus").map_or(0, |v| cint(v, 0)) != 1 {
                return throw(format!("Row #{idx}: {target} {parent} is not submitted"));
            }
            if text(&document, "status") == "Closed" {
                return throw(format!("Row #{idx}: {target} {parent} is Closed"));
            }
            for (field, mine) in [
                ("company", company),
                ("currency", currency),
                (relation.party, party),
            ] {
                if text(&document, field) != mine {
                    return throw(format!("Row #{idx}: {field} does not match {target} {parent}"));
                }
            }
            let line = store::get(ctx.store, relation.target_item, detail)?.unwrap_or_default();
            if text(&line, "parent") != parent {
                return throw(format!(
                    "Row #{idx}: Row {detail} is not part of {target} {parent}"
                ));
            }
            if text(&line, "item_code") != text(row, "item_code") {
                return throw(format!("Row #{idx}: Item does not match {target} {parent}"));
            }
            reject_uncounted(ctx, relation, idx, detail)?;
            if relation.measure == "qty"
                && number(&line, "conversion_factor") != number(row, "conversion_factor")
            {
                return throw(format!(
                    "Row #{idx}: a different UOM from {target} {parent} is not supported yet"
                ));
            }
        }
    }
    Ok(())
}

/// Persen kelebihan yang diizinkan: milik Item, atau dari Settings.
fn allowance(ctx: &mut Ctx<'_>, item: &str, measure: &str) -> Result<f64> {
    let (field, settings) = if measure == "qty" {
        ("over_delivery_receipt_allowance", "Stock Settings")
    } else {
        ("over_billing_allowance", "Accounts Settings")
    };
    if ctx.registry.has("Item") {
        if let Some(row) = store::get(ctx.store, "Item", item)? {
            if number(&row, field) != 0.0 {
                return Ok(number(&row, field));
            }
        }
    }
    if !ctx.registry.has(settings) {
        return Ok(0.0);
    }
    let value = single::get_value(ctx, settings, field)?;
    Ok(flt(&value).to_string().parse().unwrap_or(0.0))
}

/// Saat submit (`submitting`) atau cancel: perbarui jumlah, persen, dan status dokumen sumber, lalu (saat
/// submit) tolak kelebihan.
pub fn apply(
    ctx: &mut Ctx<'_>,
    name: &str,
    submitting: bool,
    rows: &[Row],
    relations: &[Relation],
) -> Result<()> {
    for relation in relations {
        let linked: Vec<Row> = rows
            .iter()
            .filter(|r| !text(r, relation.detail_field).is_empty())
            .cloned()
            .collect();
        if linked.is_empty() {
            continue;
        }
        let rule = UpdateRule {
            source_dt: relation.source_dt,
            join_field: relation.detail_field,
            source_field: relation.measure,
            target_dt: relation.target_item,
            target_field: relation.done_field,
            target_parent_dt: relation.target,
            target_parent_field: relation.percent_field,
            target_ref_field: relation.measure,
            percent_join_field: relation.parent_field,
            second_source: None,
            status_field: relation.status_field,
            include: None,
        };
        update_qty(ctx, name, submitting, &linked, &[rule], &|_| false)?;
        if !submitting {
            continue;
        }
        for row in &linked {
            let detail = text(row, relation.detail_field);
            let line = store::get(ctx.store, relation.target_item, detail)?.unwrap_or_default();
            let item = text(&line, "item_code").to_string();
            let allowed = allowance(ctx, &item, relation.measure)?;
            check_overflow(
                number(&line, relation.done_field),
                number(&line, relation.measure),
                allowed,
                relation.measure,
                &item,
            )?;
        }
    }
    Ok(())
}

/// Invoice yang hanya menunjuk order padahal barisnya sudah dikirim/diterima: tagihan di dokumen pengiriman tidak
/// akan terisi (Python membaginya FIFO, belum diport), jadi ditolak.
pub fn require_fulfilment_link(
    ctx: &mut Ctx<'_>,
    rows: &[Row],
    order: Relation,
    fulfilment_item: &str,
    fulfilment_detail: &str,
    order_detail_on_fulfilment: &str,
) -> Result<()> {
    if !ctx.registry.has(fulfilment_item) {
        return Ok(());
    }
    for (i, row) in rows.iter().enumerate() {
        let detail = text(row, order.detail_field);
        if detail.is_empty() || !text(row, fulfilment_detail).is_empty() {
            continue;
        }
        let filters = [
            (order_detail_on_fulfilment, Value::from(detail)),
            ("docstatus", Value::from(1)),
        ];
        if let Some(done) = ctx.store.find(fulfilment_item, &filters)?.first() {
            return throw(format!(
                "Row #{}: this order line was already fulfilled by {}; link the invoice row to it ({fulfilment_detail})",
                i + 1,
                text(done, "parent")
            ));
        }
    }
    Ok(())
}

/// Hitung ulang `status` dokumen dari `status_map`.
pub fn refresh(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<()> {
    set_status(ctx, doctype, name, &|_| false, false)
}
