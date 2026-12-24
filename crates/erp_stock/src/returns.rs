//! Retur Delivery Note dan Purchase Receipt: validasi terhadap dokumen asal (`sales_and_purchase_return.py`),
//! rate masuk/keluar dari ledger asal (`get_rate_for_return`), serial/batch dari baris asal, dan jumlah retur di
//! dokumen asal serta order (status updater retur).
//!
//! Belum: retur tanpa Return Against, baris tanpa rujukan baris asal, rejected qty, Product Bundle, dan revaluasi
//! retur saat rate dokumen asal di-repost.

use std::collections::{HashMap, HashSet};

use erp_stock_core::StockLedgerEntry;
use erp_stock_core::balance::ValuationMethod;
use erp_stock_core::bundle;
use erp_stock_core::ledger::valuation_method;
use erp_transactions::value;
use frappe_core::meta::chrono::{NaiveDate, NaiveTime};
use frappe_core::meta::serde_json::Value;
use frappe_core::num::flt;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result};

use crate::common::{Precision, decimal, flag, float, number, row_of, s, text, throw};
use crate::mappers::returned_qty;

/// Field baris retur yang menunjuk baris dokumen asal.
pub(crate) fn detail_field(doctype: &str) -> &'static str {
    if doctype == "Delivery Note" {
        "dn_detail"
    } else {
        "purchase_receipt_item"
    }
}

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(flt(v)))
}

fn factor(row: &Row) -> f64 {
    match num(row, "conversion_factor") {
        f if f != 0.0 => f,
        _ => 1.0,
    }
}

fn posted_at(doc: &Row) -> Option<(NaiveDate, NaiveTime)> {
    let date = NaiveDate::parse_from_str(text(doc, "posting_date"), "%Y-%m-%d").ok()?;
    let time = NaiveTime::parse_from_str(text(doc, "posting_time"), "%H:%M:%S%.f").unwrap_or(NaiveTime::MIN);
    Some((date, time))
}

/// `validate_return_against` + `validate_returned_items`.
pub(crate) fn validate(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<()> {
    let Value::Object(doc) = doc else {
        return throw("Document must be an object");
    };
    let against = text(doc, "return_against");
    let Some(original) = store::get(ctx.store, doctype, against)? else {
        return throw(format!("Invalid Return Against: {against}"));
    };
    if num(&original, "docstatus") != 1.0 || flag(&original, "is_return") {
        return throw(format!(
            "Return Against must be a submitted {doctype} that is not a return"
        ));
    }
    let (party, label) = if doctype == "Delivery Note" {
        ("customer", "Customer")
    } else {
        ("supplier", "Supplier")
    };
    if text(&original, party) != text(doc, party) {
        return throw(format!(
            "The {label} {} does not match with the {label} {} in the {doctype} {against}",
            text(doc, party),
            text(&original, party)
        ));
    }
    if text(&original, "company") != text(doc, "company") {
        return throw(format!("Company must be same as {doctype} {against}"));
    }
    if let (Some(mine), Some(theirs)) = (posted_at(doc), posted_at(&original)) {
        if mine < theirs {
            return throw(format!(
                "Posting timestamp must be after {} {}",
                theirs.0, theirs.1
            ));
        }
    }
    if text(&original, "currency") != text(doc, "currency") {
        return throw(format!(
            "Currency must be same as {doctype} {against} ({})",
            text(&original, "currency")
        ));
    }
    if (num(&original, "conversion_rate") - num(doc, "conversion_rate")).abs() > 1e-9 {
        return throw(format!(
            "Exchange Rate must be same as {doctype} {against} ({})",
            num(&original, "conversion_rate")
        ));
    }
    validate_items(ctx, doctype, against, doc)
}

/// `ReturnChargesService.set_returned_valuation_charges`: biaya valuasi "Actual" pada retur ke supplier adalah
/// bagian yang ditanggung stok yang dikembalikan, bukan seluruh biaya dokumen asal.
pub(crate) fn set_returned_valuation_charges(ctx: &mut Ctx<'_>, doc: &mut Value) -> Result<()> {
    let is_charge = |charge_type: &str, category: &str| {
        charge_type == "Actual" && matches!(category, "Valuation" | "Valuation and Total")
    };
    let link = detail_field("Purchase Receipt");
    let against = value::text(doc, "return_against").to_string();
    // hanya baris yang tertaut ke baris asal yang bisa dilacak biayanya
    let traced = value::rows(doc, "items")
        .iter()
        .all(|r| !value::text(r, link).is_empty());
    if against.is_empty() || !traced {
        return Ok(());
    }
    let mut returned: HashMap<String, f64> = HashMap::new();
    for row in value::rows(doc, "items") {
        *returned.entry(value::text(row, link).to_string()).or_default() -=
            value::float(row, "qty") * value::float(row, "conversion_factor");
    }
    let filters = [
        ("parent", Value::from(against.as_str())),
        ("parenttype", Value::from("Purchase Receipt")),
    ];
    let mut items = ctx.store.find("Purchase Receipt Item", &filters)?;
    items.sort_by_key(|r| r.get("idx").map_or(0, |v| frappe_core::num::cint(v, 0)));
    let mut stock = Vec::new();
    for row in &items {
        stock.push(flag(
            &row_of(ctx, "Item", text(row, "item_code"))?,
            "is_stock_item",
        ));
    }
    let mut charges = ctx.store.find("Purchase Taxes and Charges", &filters)?;
    charges.sort_by_key(|r| r.get("idx").map_or(0, |v| frappe_core::num::cint(v, 0)));
    charges.retain(|t| is_charge(text(t, "charge_type"), text(t, "category")));
    let rate = value::float(doc, "conversion_rate");
    let precision = Precision::of(ctx);
    for tax in value::rows_mut(doc, "taxes").into_iter().flatten() {
        if !is_charge(value::text(tax, "charge_type"), value::text(tax, "category")) {
            continue;
        }
        // baris bisa dihapus dari retur, jadi dicocokkan lewat akun dan deskripsi
        let Some(position) = charges.iter().position(|t| {
            text(t, "account_head") == value::text(tax, "account_head")
                && text(t, "description") == value::text(tax, "description")
        }) else {
            continue;
        };
        let original = charges.remove(position);
        let full = flag(&original, "allocate_full_amount_to_stock_items");
        let spread: Vec<&Row> = items
            .iter()
            .zip(&stock)
            .filter(|(_, is_stock)| !full || **is_stock)
            .map(|(row, _)| row)
            .collect();
        let mut basis: Vec<f64> = spread.iter().map(|r| num(r, "base_net_amount")).collect();
        if basis.iter().sum::<f64>() == 0.0 {
            basis = spread.iter().map(|r| num(r, "qty")).collect();
        }
        let total: f64 = basis.iter().sum();
        let mut share = 0.0;
        for (row, basis) in spread.iter().zip(basis) {
            let carried = num(row, "qty") * factor(row);
            if total != 0.0 && carried != 0.0 {
                let charge = num(&original, "base_tax_amount") * basis / total;
                share += charge * returned.get(text(row, "name")).copied().unwrap_or(0.0) / carried;
            }
        }
        if rate != 0.0 {
            value::put(tax, "tax_amount", -precision.money(share / rate));
        }
    }
    Ok(())
}

fn validate_items(ctx: &mut Ctx<'_>, doctype: &str, against: &str, doc: &Row) -> Result<()> {
    let child = format!("{doctype} Item");
    let link = detail_field(doctype);
    let returned = returned_qty(ctx, doctype, against, link)?;
    let mut seen: HashMap<String, f64> = HashMap::new();
    let mut any = false;
    let rows = doc.get("items").and_then(Value::as_array);
    for (i, row) in rows
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .enumerate()
    {
        let idx = i + 1;
        let code = text(row, "item_code");
        let detail = text(row, link);
        if detail.is_empty() {
            return throw(format!("Row #{idx}: {link} is required in a return"));
        }
        let line = row_of(ctx, &child, detail)?;
        if text(&line, "parent") != against || text(&line, "item_code") != code {
            return throw(format!(
                "Row # {idx}: Returned Item {code} does not exist in {doctype} {against}"
            ));
        }
        let qty = num(row, "qty");
        if qty > 0.0 {
            return throw(format!("Row # {idx}: Qty must be negative in return document"));
        }
        if qty == 0.0 {
            continue;
        }
        any = true;
        let back = (qty * factor(row)).abs();
        let moved = (num(&line, "qty") * factor(&line)).abs();
        let already = returned.get(detail).copied().unwrap_or(0.0) * factor(&line)
            + seen.get(detail).copied().unwrap_or(0.0);
        if already + back > moved + 1e-6 {
            return throw(format!(
                "Row # {idx}: Cannot return more than {} for Item {code}",
                (moved - already).max(0.0)
            ));
        }
        *seen.entry(detail.to_string()).or_default() += back;
        let limit = num(&line, "rate") / factor(&line) * factor(row);
        if doctype == "Delivery Note"
            && num(row, "rate") > limit + 1e-6
            && valuation_method(ctx, code, text(doc, "company"))? != ValuationMethod::MovingAverage
        {
            return throw(format!(
                "Row # {idx}: Rate cannot be greater than the rate used in {doctype} {against}"
            ));
        }
    }
    if !any {
        return throw("At least one item should be entered with negative quantity in return document");
    }
    Ok(())
}

/// Rate ledger baris asal: nilai keluar per unit (Delivery Note) atau rate masuk (Purchase Receipt).
pub(crate) fn original_rate(ctx: &mut Ctx<'_>, doctype: &str, against: &str, detail: &str) -> Result<f64> {
    let filters = [
        ("voucher_type", Value::from(doctype)),
        ("voucher_no", Value::from(against)),
        ("voucher_detail_no", Value::from(detail)),
        ("is_cancelled", Value::from(0)),
    ];
    let Some(entry) = ctx.store.find("Stock Ledger Entry", &filters)?.into_iter().next() else {
        return Ok(0.0);
    };
    if doctype != "Delivery Note" {
        return Ok(num(&entry, "incoming_rate"));
    }
    let qty = num(&entry, "actual_qty");
    if qty == 0.0 {
        return Ok(0.0);
    }
    Ok((num(&entry, "stock_value_difference") / qty).abs())
}

/// Serial/batch retur yang tidak diisi diambil dari baris asal: seluruh isi bundle bila diretur penuh, atau
/// batch-nya bila hanya satu. Mengembalikan baris retur yang menyalin bundle utuh (untuk `attach_bundles`).
pub(crate) fn tracking(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    against: &str,
    entries: &[StockLedgerEntry],
) -> Result<HashMap<String, String>> {
    let child = format!("{doctype} Item");
    let mut copies = HashMap::new();
    for (i, sle) in entries.iter().enumerate() {
        if sle.is_cancelled || !bundle::is_tracked(&row_of(ctx, "Item", s(&sle.item_code))?) {
            continue;
        }
        let detail = s(&sle.voucher_detail_no);
        let row = row_of(ctx, &child, detail)?;
        if ["serial_and_batch_bundle", "batch_no", "serial_no"]
            .iter()
            .any(|key| !text(&row, key).is_empty())
        {
            continue;
        }
        let line = row_of(ctx, &child, text(&row, detail_field(doctype)))?;
        let source = text(&line, "serial_and_batch_bundle");
        if text(&line, "parent") != against || source.is_empty() {
            continue;
        }
        let held = bundle::entries_of(ctx, source)?;
        let total: f64 = held.iter().map(|e| num(e, "qty").abs()).sum();
        if (total - float(sle.actual_qty).abs()).abs() < 1e-6 {
            copies.insert(detail.to_string(), source.to_string());
            continue;
        }
        let batches: HashSet<&str> = held.iter().map(|e| text(e, "batch_no")).collect();
        let serial = held.iter().any(|e| !text(e, "serial_no").is_empty());
        match batches.iter().next() {
            Some(batch) if batches.len() == 1 && !batch.is_empty() && !serial => {
                store::set_value(ctx.store, &child, detail, &[("batch_no", Value::from(*batch))])?;
            }
            _ => {
                return throw(format!(
                    "Row #{}: Set the Serial No or Batch No of the returned items",
                    i + 1
                ));
            }
        }
    }
    Ok(copies)
}

/// `per_returned`/`returned_qty` dokumen asal, statusnya, dan `returned_qty` baris order.
pub(crate) fn update_original(ctx: &mut Ctx<'_>, doctype: &str, against: &str, rows: &[Row]) -> Result<()> {
    let child = format!("{doctype} Item");
    let returned = returned_qty(ctx, doctype, against, detail_field(doctype))?;
    let (mut moved, mut back) = (0.0, 0.0);
    for line in ctx.store.find(&child, &[("parent", Value::from(against))])? {
        let name = text(&line, "name");
        let stock = (num(&line, "qty") * factor(&line)).abs();
        let quantity = returned.get(name).copied().unwrap_or(0.0) * factor(&line);
        moved += stock;
        back += quantity.min(stock);
        store::set_value(
            ctx.store,
            &child,
            name,
            &[("returned_qty", number(decimal(quantity)))],
        )?;
    }
    let percent = if moved == 0.0 {
        0.0
    } else {
        (back / moved * 100.0 * 1e6).round() / 1e6
    };
    let original = row_of(ctx, doctype, against)?;
    let billed = num(&original, "per_billed");
    let status = if percent >= 100.0 {
        "Return Issued"
    } else if billed >= 100.0 {
        "Completed"
    } else if billed > 0.0 {
        if doctype == "Delivery Note" {
            "Partially Billed"
        } else {
            "Partly Billed"
        }
    } else {
        "To Bill"
    };
    store::set_value(
        ctx.store,
        doctype,
        against,
        &[
            ("per_returned", number(decimal(percent))),
            ("status", Value::from(status)),
        ],
    )?;
    update_orders(ctx, doctype, rows)
}

fn update_orders(ctx: &mut Ctx<'_>, doctype: &str, rows: &[Row]) -> Result<()> {
    let (order_item, link) = if doctype == "Delivery Note" {
        ("Sales Order Item", "so_detail")
    } else {
        ("Purchase Order Item", "purchase_order_item")
    };
    if !ctx.registry.has(order_item) {
        return Ok(());
    }
    let child = format!("{doctype} Item");
    let details: HashSet<&str> = rows
        .iter()
        .map(|r| text(r, link))
        .filter(|d| !d.is_empty())
        .collect();
    for detail in details {
        let filters = [(link, Value::from(detail)), ("docstatus", Value::from(1))];
        let mut total = 0.0;
        for row in ctx.store.find(&child, &filters)? {
            if flag(&row_of(ctx, doctype, text(&row, "parent"))?, "is_return") {
                total -= num(&row, "qty") * factor(&row);
            }
        }
        let line = row_of(ctx, order_item, detail)?;
        store::set_value(
            ctx.store,
            order_item,
            detail,
            &[("returned_qty", number(decimal(total / factor(&line))))],
        )?;
    }
    Ok(())
}
