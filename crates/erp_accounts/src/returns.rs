//! Retur (credit note dan debit note) invoice tanpa stok: `sales_and_purchase_return.py` untuk Sales dan
//! Purchase Invoice.
//!
//! Belum: retur POS, retur dengan Loyalty Program, baris tangguhan, dan pembaruan nilai tertagih order.

use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Registry, Result, document};

use crate::common::{float, json as number, require, row_of, text, throw};
use crate::{PurchaseInvoice, SalesInvoice};

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

fn day(row: &Row, key: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text(row, key).get(..10)?, "%Y-%m-%d").ok()
}

fn party_field(doctype: &str) -> &'static str {
    if doctype == "Sales Invoice" {
        "customer"
    } else {
        "supplier"
    }
}

/// Field baris retur yang menunjuk baris asal.
fn reference_field(doctype: &str) -> &'static str {
    if doctype == "Sales Invoice" {
        "sales_invoice_item"
    } else {
        "purchase_invoice_item"
    }
}

/// Satu baris retur: (nomor baris, item, baris asal, qty, faktor UOM).
pub(crate) type Line = (usize, String, String, f64, f64);

/// Header dokumen retur.
pub(crate) struct Return<'a> {
    pub doctype: &'a str,
    pub name: &'a str,
    pub against: &'a str,
    pub company: &'a str,
    pub party: &'a str,
    pub posting_date: Option<NaiveDate>,
    pub currency: &'a str,
    pub conversion_rate: f64,
}

/// `validate_return_against` dan `validate_returned_items`.
pub(crate) fn validate(ctx: &mut Ctx<'_>, doc: &Return<'_>, lines: &[Line]) -> Result<()> {
    let (doctype, against) = (doc.doctype, doc.against);
    let original = row_of(ctx, doctype, against)?;
    if original.is_empty() || num(&original, "docstatus") != 1.0 {
        return throw(format!("Invalid Return Against: {against}"));
    }
    let party = party_field(doctype);
    if text(&original, party) != doc.party {
        return throw(format!(
            "The {party} {} does not match with the {party} {} in the {doctype} {against}",
            doc.party,
            text(&original, party)
        ));
    }
    if text(&original, "company") == doc.company {
        let posted = day(&original, "posting_date");
        if doc.posting_date.is_some() && doc.posting_date < posted {
            return throw(format!(
                "Posting timestamp must be after {}",
                text(&original, "posting_date")
            ));
        }
        if text(&original, "currency") != doc.currency {
            return throw(format!(
                "Currency must be same as {doctype} {against} ({})",
                text(&original, "currency")
            ));
        }
        if (num(&original, "conversion_rate") - doc.conversion_rate).abs() > 1e-9 {
            return throw(format!(
                "Exchange Rate must be same as {doctype} {against} ({})",
                num(&original, "conversion_rate")
            ));
        }
    }
    let child = format!("{doctype} Item");
    let originals = ctx.store.find(&child, &[("parent", Value::from(against))])?;
    let mut returned: Vec<Row> = Vec::new();
    let filters = [
        ("return_against", Value::from(against)),
        ("is_return", Value::from(1)),
        ("docstatus", Value::from(1)),
    ];
    for other in ctx.store.find(doctype, &filters)? {
        if text(&other, "name") != doc.name {
            let filters = [("parent", Value::from(text(&other, "name")))];
            returned.extend(ctx.store.find(&child, &filters)?);
        }
    }
    let field = reference_field(doctype);
    let factor = |row: &Row| {
        let f = num(row, "conversion_factor");
        if f == 0.0 { 1.0 } else { f }
    };
    let mut any_negative = false;
    let mut pending: Vec<(&str, &str, f64)> = Vec::new();
    for (idx, code, reference, qty, uom) in lines {
        if *qty < 0.0 {
            any_negative = true;
        }
        if code.is_empty() {
            continue;
        }
        let matches = |row: &Row, key: &str| {
            text(row, "item_code") == code && (reference.is_empty() || text(row, key) == reference)
        };
        let found: Vec<&Row> = originals.iter().filter(|r| matches(r, "name")).collect();
        if found.is_empty() {
            if reference.is_empty() {
                continue;
            }
            return throw(format!(
                "Row # {idx}: Returned Item {code} does not exist in {doctype} {against}"
            ));
        }
        if *qty > 0.0 {
            return throw(format!("Row # {idx}: Qty must be negative in return document"));
        }
        let billed: f64 = found.iter().map(|r| num(r, "qty") * factor(r)).sum();
        let mut done: f64 = returned
            .iter()
            .filter(|r| matches(r, field))
            .map(|r| (num(r, "qty") * factor(r)).abs())
            .sum();
        done += pending
            .iter()
            .filter(|(c, r, _)| c == code && r == reference)
            .map(|p| p.2)
            .sum::<f64>();
        let current = (qty * if *uom == 0.0 { 1.0 } else { *uom }).abs();
        if done >= billed - 1e-6 && current == 0.0 {
            return throw(format!("Item {code} has already been returned"));
        }
        if done + current > billed + 1e-6 {
            return throw(format!(
                "Row # {idx}: Cannot return more than {} for Item {code}",
                billed - done
            ));
        }
        pending.push((code, reference, current));
    }
    if !any_negative {
        return throw("At least one item should be entered with negative quantity in return document");
    }
    Ok(())
}

/// Nota yang nilainya melebihi sisa tagihan asal memperbarui outstanding-nya sendiri.
pub(crate) fn exceeds_outstanding(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    against: &str,
    total: f64,
) -> Result<bool> {
    let original = row_of(ctx, doctype, against)?;
    Ok(total.abs() > num(&original, "outstanding_amount"))
}

/// Status invoice lunas yang berasal dari atau mempunyai retur.
pub(crate) fn settled_status(ctx: &mut Ctx<'_>, doctype: &str, row: &Row) -> Result<Option<&'static str>> {
    if crate::common::flag(row, "is_return") {
        return Ok(Some("Return"));
    }
    let filters = [
        ("return_against", Value::from(text(row, "name"))),
        ("is_return", Value::from(1)),
        ("docstatus", Value::from(1)),
    ];
    if ctx.store.find(doctype, &filters)?.is_empty() {
        return Ok(None);
    }
    Ok(Some(if doctype == "Sales Invoice" {
        "Credit Note Issued"
    } else {
        "Debit Note Issued"
    }))
}

/// `make_return_doc`: draft retur atas qty yang belum diretur.
pub fn make_return(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Value> {
    require(ctx, doctype, Perm::Read, name)?;
    let mut doc = if doctype == "Sales Invoice" {
        serde_json::to_value(document::get::<SalesInvoice>(ctx, name)?)?
    } else {
        serde_json::to_value(document::get::<PurchaseInvoice>(ctx, name)?)?
    };
    let Some(head) = doc.as_object_mut() else {
        return throw("Invalid document");
    };
    if head.get("docstatus").map_or(0, |v| frappe_core::num::cint(v, 0)) != 1 {
        return throw("Cannot map because following condition fails: docstatus=1");
    }
    if head.get("is_return").map_or(0, |v| frappe_core::num::cint(v, 0)) != 0 {
        return throw("Cannot map because following condition fails: is_return=0");
    }
    for key in [
        "name",
        "creation",
        "modified",
        "owner",
        "modified_by",
        "amended_from",
        "status",
        "outstanding_amount",
        "paid_amount",
        "base_paid_amount",
        "payment_schedule",
        "payment_terms_template",
        "due_date",
        "payments",
        "advances",
        "total_advance",
        "write_off_amount",
        "base_write_off_amount",
        "is_paid",
        "is_pos",
        "loyalty_program",
        "redeem_loyalty_points",
        "loyalty_points",
        "loyalty_amount",
        "in_words",
        "base_in_words",
        "posting_date",
        "posting_time",
        "set_posting_time",
        "__islocal",
    ] {
        head.remove(key);
    }
    head.insert("docstatus".into(), Value::from(0));
    head.insert("is_return".into(), Value::from(1));
    head.insert("return_against".into(), Value::from(name));
    let discount = head
        .get("discount_amount")
        .map_or(0.0, |v| float(frappe_core::num::flt(v)));
    head.insert("discount_amount".into(), number(-discount));

    let child = format!("{doctype} Item");
    let field = reference_field(doctype);
    let filters = [
        ("return_against", Value::from(name)),
        ("is_return", Value::from(1)),
        ("docstatus", Value::from(1)),
    ];
    let mut returned: Vec<Row> = Vec::new();
    for other in ctx.store.find(doctype, &filters)? {
        let filters = [("parent", Value::from(text(&other, "name")))];
        returned.extend(ctx.store.find(&child, &filters)?);
    }
    if let Some(Value::Array(items)) = head.get_mut("items") {
        items.retain_mut(|item| {
            let Some(line) = item.as_object_mut() else {
                return false;
            };
            let row = line.get("name").and_then(Value::as_str).unwrap_or("").to_string();
            let done: f64 = returned
                .iter()
                .filter(|r| text(r, field) == row)
                .map(|r| num(r, "qty").abs())
                .sum();
            let get = |key: &str| line.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)));
            let left = get("qty") - done;
            let factor = get("conversion_factor");
            if left <= 0.0 {
                return false;
            }
            for key in [
                "name",
                "parent",
                "parenttype",
                "parentfield",
                "creation",
                "modified",
                "idx",
            ] {
                line.remove(key);
            }
            line.insert("qty".into(), number(-left));
            line.insert(
                "stock_qty".into(),
                number(-left * if factor == 0.0 { 1.0 } else { factor }),
            );
            line.insert(field.into(), Value::from(row));
            true
        });
        if items.is_empty() {
            return throw("All items have already been returned");
        }
    }
    if let Some(Value::Array(taxes)) = head.get_mut("taxes") {
        for tax in taxes.iter_mut().filter_map(Value::as_object_mut) {
            for key in [
                "name",
                "parent",
                "parenttype",
                "parentfield",
                "creation",
                "modified",
            ] {
                tax.remove(key);
            }
            if tax.get("charge_type").and_then(Value::as_str) == Some("Actual") {
                let amount = tax
                    .get("tax_amount")
                    .map_or(0.0, |v| float(frappe_core::num::flt(v)));
                tax.insert("tax_amount".into(), number(-amount));
            }
        }
    }
    head.insert("doctype".into(), json!(doctype));
    Ok(doc)
}

pub fn register(reg: &mut Registry) {
    for (path, doctype) in [
        (
            "erpnext.accounts.doctype.sales_invoice.mapper.make_sales_return",
            "Sales Invoice",
        ),
        (
            "erpnext.accounts.doctype.purchase_invoice.mapper.make_debit_note",
            "Purchase Invoice",
        ),
    ] {
        reg.whitelist(
            path,
            Method::new(move |ctx: &mut Ctx<'_>, args: Row| {
                require(ctx, doctype, Perm::Create, "")?;
                make_return(ctx, doctype, text(&args, "source_name"))
            }),
        );
    }
}
