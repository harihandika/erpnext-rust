//! Transfer internal (`stock/services/internal_transfer.py`): Delivery Note dan Purchase Receipt untuk pihak
//! internal yang mewakili company dokumen. Barang pindah gudang pada nilai keluarnya.

use std::collections::HashMap;

use erp_stock_core::StockLedgerEntry;
use erp_stock_core::ledger::{make_sl_entries, outgoing_rate};
use erp_transactions::value::{float as float_of, put, text as text_of};
use frappe_core::meta::chrono::NaiveDateTime;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::flt;
use frappe_core::single;
use frappe_core::{Ctx, Result};

use crate::common::{Precision, decimal, flag, float, row_of, text, throw};
use crate::tracking::attach_bundles;

/// `fetch_from` pihak: (apakah internal, company yang diwakili).
pub(crate) fn party_flags(
    ctx: &mut Ctx<'_>,
    party_type: &str,
    party: &str,
) -> Result<(bool, Option<String>)> {
    if !ctx.registry.has(party_type) {
        return Ok((false, None));
    }
    let row = row_of(ctx, party_type, party)?;
    let field = if party_type == "Customer" {
        "is_internal_customer"
    } else {
        "is_internal_supplier"
    };
    let company = Some(text(&row, "represents_company"))
        .filter(|c| !c.is_empty())
        .map(str::to_string);
    Ok((flag(&row, field), company))
}

/// Penerimaan transfer internal: rate baris mengikuti nilai keluar pengiriman
/// (`set_sales_incoming_rate_for_internal_transfer`).
pub(crate) fn set_incoming_rate(
    ctx: &mut Ctx<'_>,
    row: &mut Value,
    company: &str,
    at: NaiveDateTime,
) -> Result<()> {
    let detail = text_of(row, "delivery_note_item").to_string();
    let per_unit = if detail.is_empty() {
        let item = text_of(row, "item_code").to_string();
        let from = text_of(row, "from_warehouse").to_string();
        outgoing_rate(ctx, &item, &from, company, at, float_of(row, "stock_qty"))?
    } else {
        float(
            row_of(ctx, "Delivery Note Item", &detail)?
                .get("incoming_rate")
                .map_or_else(Default::default, flt),
        )
    };
    let rate = Precision::of(ctx).money(per_unit * float_of(row, "conversion_factor"));
    put(row, "sales_incoming_rate", rate);
    let arms_length = ctx.registry.has("Stock Settings")
        && frappe_core::num::cint(
            &single::get_value(
                ctx,
                "Stock Settings",
                "allow_internal_transfer_at_arms_length_price",
            )?,
            0,
        ) != 0;
    if !arms_length {
        put(row, "rate", rate);
        for field in ["discount_percentage", "discount_amount", "margin_rate_or_amount"] {
            put(row, field, 0);
        }
    }
    Ok(())
}

/// `validate_posting_datetime`: penerimaan tidak boleh mendahului pengirimannya.
pub(crate) fn validate_posting_datetime(
    ctx: &mut Ctx<'_>,
    delivery_note: &str,
    at: NaiveDateTime,
) -> Result<()> {
    let filters = [
        ("voucher_type", Value::from("Delivery Note")),
        ("voucher_no", Value::from(delivery_note)),
        ("is_cancelled", Value::from(0)),
    ];
    let at = at.format("%Y-%m-%d %H:%M:%S%.6f").to_string();
    let sent = ctx
        .store
        .find("Stock Ledger Entry", &filters)?
        .iter()
        .map(|e| text(e, "posting_datetime").replace('T', " "))
        .max();
    if let Some(sent) = sent.filter(|sent| at < *sent) {
        return throw(format!(
            "Posting Date and Time {at} cannot be before {sent}, when Delivery Note {delivery_note} sent this \
             material."
        ));
    }
    Ok(())
}

/// `validate_internal_transfer_qty`: total diterima tidak melebihi yang dikirim (plus toleransi).
pub(crate) fn validate_received_qty(ctx: &mut Ctx<'_>, delivery_note: &str) -> Result<()> {
    let mut received: HashMap<(String, String), f64> = HashMap::new();
    let filters = [
        ("inter_company_reference", Value::from(delivery_note)),
        ("docstatus", Value::from(1)),
    ];
    for receipt in ctx.store.find("Purchase Receipt", &filters)? {
        let filters = [("parent", Value::from(text(&receipt, "name")))];
        for row in ctx.store.find("Purchase Receipt Item", &filters)? {
            let key = (
                text(&row, "delivery_note_item").to_string(),
                text(&row, "item_code").to_string(),
            );
            *received.entry(key).or_default() += float(row.get("qty").map_or_else(Default::default, flt));
        }
    }
    let allowance = if ctx.registry.has("Stock Settings") {
        float(flt(&single::get_value(
            ctx,
            "Stock Settings",
            "over_delivery_receipt_allowance",
        )?))
    } else {
        0.0
    };
    let precision = Precision::of(ctx);
    let filters = [("parent", Value::from(delivery_note))];
    for row in ctx.store.find("Delivery Note Item", &filters)? {
        let value = |key: &str| float(row.get(key).map_or_else(Default::default, flt));
        let factor = Some(value("conversion_factor"))
            .filter(|f| *f != 0.0)
            .unwrap_or(1.0);
        let sent = value("qty") - value("returned_qty") / factor;
        let limit = precision.qty(sent + sent * allowance / 100.0);
        let key = (
            text(&row, "name").to_string(),
            text(&row, "item_code").to_string(),
        );
        if precision.qty(received.get(&key).copied().unwrap_or(0.0)) > limit {
            return throw(format!(
                "Item {} cannot be received in more than {limit} qty against the Delivery Note {delivery_note}",
                key.1
            ));
        }
    }
    Ok(())
}

/// Posting transfer: kaki keluar dulu, lalu kaki masuk pada nilai keluarnya dengan salinan bundle-nya.
/// `incoming_rate` kaki masuk semula berisi biaya tambahan per unit (landed cost).
pub(crate) fn post(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
    mut outward: Vec<StockLedgerEntry>,
    mut inward: Vec<StockLedgerEntry>,
) -> Result<Vec<(String, String)>> {
    let child = format!("{doctype} Item");
    let bundles = attach_bundles(ctx, &child, &mut outward, &HashMap::new())?;
    let mut revalued = make_sl_entries(ctx, outward, false)?;
    let filters = [
        ("voucher_type", Value::from(doctype)),
        ("voucher_no", Value::from(name)),
        ("is_cancelled", Value::from(0)),
    ];
    let posted = ctx.store.find("Stock Ledger Entry", &filters)?;
    for sle in &mut inward {
        let detail = sle.voucher_detail_no.as_deref().unwrap_or("");
        let Some(entry) = posted.iter().find(|e| text(e, "voucher_detail_no") == detail) else {
            continue;
        };
        let value = |key: &str| float(entry.get(key).map_or_else(Default::default, flt));
        let qty = value("actual_qty");
        if qty != 0.0 {
            sle.incoming_rate =
                decimal((value("stock_value_difference") / qty).abs() + float(sle.incoming_rate));
        }
    }
    attach_bundles(ctx, &child, &mut inward, &bundles)?;
    revalued.extend(make_sl_entries(ctx, inward, false)?);
    Ok(revalued)
}
