//! Status dokumen dan pembaruan progres dokumen sumber (TRX-04-010). Port
//! `erpnext/controllers/status_updater.py`: `status_map`, `get_status`, `set_status`, `update_qty`,
//! persentase induk, dan cek kelebihan kirim/terima/tagih.
//!
//! Yang di Python berupa method controller (`has_quotation`, `is_fully_ordered`, ...) diberikan pemanggil;
//! kelonggaran per item/global (`get_allowance_for`) juga diberikan pemanggil karena masternya ada di modul lain.
//! `args` Python yang berisi SQL (`extra_cond`) menjadi filter Rust.

use frappe_core::collab;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::{cint, flt};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

/// `COMPLETE_PERCENTAGE`: persentase sebesar ini dianggap penuh.
pub const COMPLETE_PERCENTAGE: f64 = 99.999999;

fn num(doc: &Row, key: &str) -> f64 {
    let v = doc.get(key).unwrap_or(&Value::Null);
    flt(v).to_string().parse().unwrap_or(0.0)
}

fn int(doc: &Row, key: &str) -> i64 {
    doc.get(key).map_or(0, |v| cint(v, 0))
}

fn text<'r>(doc: &'r Row, key: &str) -> &'r str {
    doc.get(key).and_then(Value::as_str).unwrap_or("")
}

fn truthy(doc: &Row, key: &str) -> bool {
    match doc.get(key) {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !s.is_empty() && s != "0",
        Some(Value::Bool(b)) => *b,
        Some(v) => !flt(v).is_zero(),
    }
}

/// Jawaban method controller (`has_quotation`, `is_partially_ordered`, ...).
pub type Method<'m> = dyn Fn(&str) -> bool + 'm;

/// Satu aturan `status_map`: status dan syaratnya. Urutan penting: yang terakhir cocok menang.
type Rule = (&'static str, fn(&Row, NaiveDate, &Method<'_>) -> bool);

macro_rules! rules {
    ($( $status:literal => |$d:ident| $cond:expr ),* $(,)?) => {
        &[$( ($status, |$d: &Row, _, _| $cond) ),*]
    };
}

const LEAD: &[Rule] = &[
    ("Open", |d, _, _| {
        matches!(text(d, "status"), "Opportunity" | "Quotation" | "Lost Quotation")
    }),
    ("Lost Quotation", |_, _, m| m("has_lost_quotation")),
    ("Opportunity", |_, _, m| m("has_opportunity")),
    ("Quotation", |_, _, m| m("has_quotation")),
    ("Converted", |_, _, m| m("has_customer")),
];
const OPPORTUNITY: &[Rule] = &[
    ("Open", |d, _, _| text(d, "status") == "Quotation"),
    ("Lost", |d, _, _| text(d, "status") == "Lost"),
    ("Lost", |_, _, m| m("has_lost_quotation")),
    ("Quotation", |_, _, m| m("has_active_quotation")),
    ("Converted", |_, _, m| m("has_ordered_quotation")),
    ("Closed", |d, _, _| text(d, "status") == "Closed"),
];
const QUOTATION: &[Rule] = &[
    ("Open", |d, _, _| int(d, "docstatus") == 1),
    ("Lost", |d, _, _| text(d, "status") == "Lost"),
    ("Partially Ordered", |_, _, m| m("is_partially_ordered")),
    ("Ordered", |_, _, m| m("is_fully_ordered")),
    ("Cancelled", |d, _, _| int(d, "docstatus") == 2),
];
const SUPPLIER_QUOTATION: &[Rule] = &[
    ("Submitted", |d, _, _| int(d, "docstatus") == 1),
    ("Expired", |d, today, _| {
        int(d, "docstatus") == 1
            && NaiveDate::parse_from_str(text(d, "valid_till"), "%Y-%m-%d").is_ok_and(|v| v < today)
    }),
    ("Stopped", |d, _, _| text(d, "status") == "Stopped"),
    ("Partially Ordered", |_, _, m| m("is_partially_ordered")),
    ("Ordered", |_, _, m| m("is_fully_ordered")),
    ("Cancelled", |d, _, _| int(d, "docstatus") == 2),
];
const SALES_ORDER: &[Rule] = rules![
    "To Deliver and Bill" => |d| num(d, "per_delivered") < 100.0 && num(d, "per_billed") < 100.0 && int(d, "docstatus") == 1,
    "To Bill" => |d| (num(d, "per_delivered") >= 100.0 || truthy(d, "skip_delivery_note")) && num(d, "per_billed") < 100.0 && int(d, "docstatus") == 1,
    "To Deliver" => |d| num(d, "per_delivered") < 100.0 && num(d, "per_billed") >= 100.0 && int(d, "docstatus") == 1 && !truthy(d, "skip_delivery_note"),
    "To Pay" => |d| text(d, "advance_payment_status") == "Requested" && int(d, "docstatus") == 1,
    "Completed" => |d| (num(d, "per_delivered") >= 100.0 || truthy(d, "skip_delivery_note")) && num(d, "per_billed") >= 100.0 && int(d, "docstatus") == 1,
    "Cancelled" => |d| int(d, "docstatus") == 2,
    "Closed" => |d| text(d, "status") == "Closed" && int(d, "docstatus") != 2,
    "On Hold" => |d| text(d, "status") == "On Hold",
];
const PURCHASE_ORDER: &[Rule] = rules![
    "To Bill" => |d| num(d, "per_received") >= 100.0 && num(d, "per_billed") < 100.0 && int(d, "docstatus") == 1,
    "To Receive" => |d| num(d, "per_received") < 100.0 && num(d, "per_billed") == 100.0 && int(d, "docstatus") == 1,
    "To Receive and Bill" => |d| num(d, "per_received") < 100.0 && num(d, "per_billed") < 100.0 && int(d, "docstatus") == 1,
    "To Pay" => |d| text(d, "advance_payment_status") == "Initiated" && int(d, "docstatus") == 1,
    "Completed" => |d| num(d, "per_received") >= 100.0 && num(d, "per_billed") == 100.0 && int(d, "docstatus") == 1,
    "Delivered" => |d| text(d, "status") == "Delivered",
    "Cancelled" => |d| int(d, "docstatus") == 2,
    "On Hold" => |d| text(d, "status") == "On Hold",
    "Closed" => |d| text(d, "status") == "Closed" && int(d, "docstatus") != 2,
];
const DELIVERY_NOTE: &[Rule] = rules![
    "To Bill" => |d| num(d, "per_billed") == 0.0 && int(d, "docstatus") == 1,
    "Partially Billed" => |d| num(d, "per_billed") < 100.0 && num(d, "per_billed") > 0.0 && int(d, "docstatus") == 1,
    "Completed" => |d| num(d, "per_billed") == 100.0 && int(d, "docstatus") == 1,
    "Return Issued" => |d| num(d, "per_returned") == 100.0 && int(d, "docstatus") == 1,
    "Return" => |d| int(d, "is_return") == 1 && num(d, "per_billed") == 0.0 && int(d, "docstatus") == 1,
    "Cancelled" => |d| int(d, "docstatus") == 2,
    "Closed" => |d| text(d, "status") == "Closed" && int(d, "docstatus") != 2,
];
const PURCHASE_RECEIPT: &[Rule] = rules![
    "To Bill" => |d| num(d, "per_billed") == 0.0 && int(d, "docstatus") == 1,
    "Partly Billed" => |d| num(d, "per_billed") > 0.0 && num(d, "per_billed") < 100.0 && int(d, "docstatus") == 1,
    "Return" => |d| int(d, "is_return") == 1 && num(d, "per_billed") == 0.0 && int(d, "docstatus") == 1,
    "Return Issued" => |d| num(d, "per_returned") == 100.0 && int(d, "docstatus") == 1,
    "Completed" => |d| (num(d, "per_billed") >= 100.0 && int(d, "docstatus") == 1) || (int(d, "docstatus") == 1 && num(d, "grand_total") == 0.0 && num(d, "per_returned") != 100.0 && int(d, "is_return") == 0),
    "Cancelled" => |d| int(d, "docstatus") == 2,
    "Closed" => |d| text(d, "status") == "Closed" && int(d, "docstatus") != 2,
];
const MATERIAL_REQUEST: &[Rule] = rules![
    "Stopped" => |d| text(d, "status") == "Stopped",
    "Cancelled" => |d| int(d, "docstatus") == 2,
    "Pending" => |d| text(d, "status") != "Stopped" && num(d, "per_ordered") == 0.0 && int(d, "docstatus") == 1,
    "Ordered" => |d| text(d, "status") != "Stopped" && num(d, "per_ordered") == 100.0 && int(d, "docstatus") == 1 && matches!(text(d, "material_request_type"), "Purchase" | "Manufacture" | "Subcontracting"),
    "Transferred" => |d| text(d, "status") != "Stopped" && num(d, "per_ordered") == 100.0 && int(d, "docstatus") == 1 && text(d, "material_request_type") == "Material Transfer",
    "Issued" => |d| text(d, "status") != "Stopped" && num(d, "per_ordered") == 100.0 && int(d, "docstatus") == 1 && text(d, "material_request_type") == "Material Issue",
    "Received" => |d| text(d, "status") != "Stopped" && int(d, "docstatus") == 1 && ((num(d, "per_received") == 100.0 && text(d, "material_request_type") == "Purchase") || (num(d, "per_ordered") == 100.0 && text(d, "material_request_type") == "Customer Provided")),
    "Partially Received" => |d| text(d, "status") != "Stopped" && num(d, "per_received") > 0.0 && num(d, "per_received") < 100.0 && int(d, "docstatus") == 1 && text(d, "material_request_type") == "Purchase",
    "Partially Received" => |d| text(d, "status") != "Stopped" && num(d, "per_ordered") < 100.0 && num(d, "per_ordered") > 0.0 && int(d, "docstatus") == 1 && matches!(text(d, "material_request_type"), "Material Transfer" | "Customer Provided"),
    "Partially Ordered" => |d| text(d, "status") != "Stopped" && num(d, "per_ordered") < 100.0 && num(d, "per_ordered") > 0.0 && num(d, "per_received") < 100.0 && int(d, "docstatus") == 1 && !matches!(text(d, "material_request_type"), "Material Transfer" | "Customer Provided"),
];
const POS_OPENING: &[Rule] = rules![
    "Open" => |d| int(d, "docstatus") == 1 && !truthy(d, "pos_closing_entry"),
    "Closed" => |d| int(d, "docstatus") == 1 && truthy(d, "pos_closing_entry"),
    "Cancelled" => |d| int(d, "docstatus") == 2,
];
const POS_CLOSING: &[Rule] = rules![
    "Submitted" => |d| int(d, "docstatus") == 1,
    "Queued" => |d| text(d, "status") == "Queued",
    "Failed" => |d| text(d, "status") == "Failed",
    "Cancelled" => |d| int(d, "docstatus") == 2,
];
const DELETION_RECORD: &[Rule] = rules!["Completed" => |d| int(d, "docstatus") == 1];
const PICK_LIST: &[Rule] = &[
    ("Open", |d, _, _| int(d, "docstatus") == 1),
    ("Completed", |_, _, m| m("is_fully_transferred")),
    ("Partially Transferred", |_, _, m| m("is_partially_transferred")),
    ("Partly Delivered", |d, _, _| {
        text(d, "purpose") == "Delivery" && text(d, "delivery_status") == "Partly Delivered"
    }),
    ("Completed", |d, _, _| {
        text(d, "purpose") == "Delivery" && text(d, "delivery_status") == "Fully Delivered"
    }),
    ("Cancelled", |d, _, _| int(d, "docstatus") == 2),
];
const BLANKET_ORDER: &[Rule] = rules![
    "Submitted" => |d| int(d, "docstatus") == 1,
    "Closed" => |d| text(d, "status") == "Closed" && int(d, "docstatus") == 1,
    "Cancelled" => |d| int(d, "docstatus") == 2,
];

/// Aturan dan apakah daftar itu punya status `Draft` tanpa syarat di posisi pertama.
fn status_rules(doctype: &str) -> Option<(&'static [Rule], bool)> {
    Some(match doctype {
        "Lead" => (LEAD, false),
        "Opportunity" => (OPPORTUNITY, false),
        "Quotation" => (QUOTATION, true),
        "Supplier Quotation" => (SUPPLIER_QUOTATION, true),
        "Sales Order" => (SALES_ORDER, true),
        "Purchase Order" => (PURCHASE_ORDER, true),
        "Delivery Note" => (DELIVERY_NOTE, true),
        "Purchase Receipt" => (PURCHASE_RECEIPT, true),
        "Material Request" => (MATERIAL_REQUEST, true),
        "POS Opening Entry" => (POS_OPENING, true),
        "POS Closing Entry" => (POS_CLOSING, true),
        "Transaction Deletion Record" => (DELETION_RECORD, true),
        "Pick List" => (PICK_LIST, true),
        "Blanket Order" => (BLANKET_ORDER, true),
        _ => return None,
    })
}

/// `get_status`: status terakhir di `status_map` yang syaratnya terpenuhi. DocType di luar peta: status sekarang.
pub fn get_status(doctype: &str, doc: &Row, today: NaiveDate, method: &Method<'_>) -> String {
    let current = text(doc, "status").to_string();
    let Some((rules, has_draft)) = status_rules(doctype) else {
        return current;
    };
    rules
        .iter()
        .rev()
        .find(|(_, cond)| cond(doc, today, method))
        .map(|(status, _)| (*status).to_string())
        .or_else(|| has_draft.then(|| "Draft".to_string()))
        .unwrap_or(current)
}

/// `set_status(update=True)` untuk dokumen tersimpan: hitung ulang status, tulis, dan catat komentar `Label`.
pub fn set_status(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
    method: &Method<'_>,
    update_modified: bool,
) -> Result<()> {
    let Some(doc) = store::get(ctx.store, doctype, name)? else {
        return Err(Error::not_found(doctype, name));
    };
    if status_rules(doctype).is_none() {
        return Ok(());
    }
    let status = get_status(doctype, &doc, ctx.now().date(), method);
    if status == text(&doc, "status") {
        return Ok(());
    }
    let silent = [
        "Cancelled",
        "Partially Ordered",
        "Ordered",
        "Issued",
        "Transferred",
    ];
    if !silent.contains(&status.as_str()) && ctx.registry.has("Comment") {
        collab::add_comment(ctx, doctype, name, "Label", &status)?;
    }
    write(
        ctx,
        doctype,
        name,
        vec![("status", Value::from(status))],
        update_modified,
    )
}

fn write(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
    mut values: Vec<(&str, Value)>,
    update_modified: bool,
) -> Result<()> {
    if update_modified {
        let now = ctx.now().format("%Y-%m-%d %H:%M:%S%.6f").to_string();
        values.push(("modified", Value::from(now)));
        values.push(("modified_by", Value::from(ctx.user.clone())));
    }
    store::set_value(ctx.store, doctype, name, &values)
}

/// Satu entri `status_updater` sebuah controller.
#[derive(Debug, Clone, Copy, Default)]
pub struct UpdateRule<'a> {
    /// DocType baris sumber (baris dokumen yang sedang diproses), mis. `Delivery Note Item`.
    pub source_dt: &'a str,
    /// Field di baris sumber yang menunjuk baris tujuan, mis. `so_detail`.
    pub join_field: &'a str,
    /// Field yang dijumlah, mis. `qty`.
    pub source_field: &'a str,
    /// DocType baris tujuan, mis. `Sales Order Item`.
    pub target_dt: &'a str,
    /// Field tujuan yang diisi jumlahnya, mis. `delivered_qty`.
    pub target_field: &'a str,
    /// DocType induk tujuan, mis. `Sales Order`.
    pub target_parent_dt: &'a str,
    /// Field persen di induk, mis. `per_delivered`; kosong = tidak ada.
    pub target_parent_field: &'a str,
    /// Field pembanding di baris tujuan, mis. `qty`.
    pub target_ref_field: &'a str,
    /// Field baris sumber yang menunjuk induk tujuan, mis. `against_sales_order`.
    pub percent_join_field: &'a str,
    /// Sumber kedua (mis. Sales Invoice yang mengirim barang).
    pub second_source: Option<SecondSource<'a>>,
    /// Field status turunan di induk, mis. `delivery_status`, dengan kata kunci `Delivered`.
    pub status_field: Option<(&'a str, &'a str)>,
    /// Pengganti `extra_cond`: baris sumber yang tidak dihitung bila `false`.
    pub include: Option<fn(&Row) -> bool>,
}

/// `second_source_*`.
#[derive(Debug, Clone, Copy)]
pub struct SecondSource<'a> {
    /// DocType baris.
    pub source_dt: &'a str,
    /// Field yang dijumlah.
    pub source_field: &'a str,
    /// Field penunjuk baris tujuan.
    pub join_field: &'a str,
}

/// Jumlah `source_field` baris yang menunjuk `detail`: baris sudah submit, ditambah baris dokumen ini saat submit
/// (dikurangi saat cancel).
fn source_total(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    join_field: &str,
    field: &str,
    detail: &str,
    current: (&str, bool),
    include: Option<fn(&Row) -> bool>,
) -> Result<Decimal> {
    let (parent, submitting) = current;
    Ok(ctx
        .store
        .find(doctype, &[(join_field, Value::from(detail))])?
        .iter()
        .filter(|r| {
            let own = text(r, "parent") == parent;
            let counted = if own { submitting } else { int(r, "docstatus") == 1 };
            counted && include.is_none_or(|f| f(r))
        })
        .map(|r| flt(r.get(field).unwrap_or(&Value::Null)))
        .sum())
}

fn number(value: Decimal) -> Value {
    frappe_core::meta::serde_json::from_str(&value.normalize().to_string()).unwrap_or(Value::Null)
}

/// Persentase baris tujuan yang terpenuhi (`_calculate_target_parent_percentage`). Baris `closed` dikeluarkan
/// dari pembagi untuk field progres.
fn percentage(ctx: &mut Ctx<'_>, rule: &UpdateRule<'_>, parent: &str) -> Result<f64> {
    let rows = ctx.store.find(
        rule.target_dt,
        &[
            ("parent", Value::from(parent)),
            ("parenttype", Value::from(rule.target_parent_dt)),
        ],
    )?;
    let settles = matches!(
        rule.target_parent_field,
        "per_ordered" | "per_received" | "per_delivered" | "per_billed"
    );
    Ok(row_percentage(
        &rows,
        rule.target_ref_field,
        rule.target_field,
        settles,
    ))
}

/// Persentase `field` terhadap `ref_field` di baris anak; `settles`: baris `closed` dianggap tuntas.
pub(crate) fn row_percentage(rows: &[Row], ref_field: &str, field: &str, settles: bool) -> f64 {
    let open: Vec<&Row> = rows
        .iter()
        .filter(|r| !(settles && truthy(r, "closed")))
        .collect();
    let basis: Vec<&Row> = if open.is_empty() {
        rows.iter().collect()
    } else {
        open
    };
    let total: f64 = frappe_core::float::py_sum(basis.iter().map(|r| num(r, ref_field).abs()));
    if total <= 0.0 {
        return 0.0;
    }
    let done = frappe_core::float::py_sum(
        basis
            .iter()
            .map(|r| num(r, field).abs().min(num(r, ref_field).abs())),
    );
    let value = frappe_core::float::py_round(done / total * 100.0, 6);
    if value >= COMPLETE_PERCENTAGE {
        100.0
    } else {
        value
    }
}

pub(crate) fn determine_status(percentage: f64, keyword: &str) -> String {
    if percentage < 0.001 {
        format!("Not {keyword}")
    } else if percentage >= COMPLETE_PERCENTAGE {
        format!("Fully {keyword}")
    } else {
        format!("Partly {keyword}")
    }
}

/// `update_qty`: perbarui jumlah di baris tujuan, lalu persen dan status induk tujuan. `rows` = baris dokumen
/// yang disubmit/dibatalkan (`name`), `submitting` = docstatus 1.
pub fn update_qty(
    ctx: &mut Ctx<'_>,
    name: &str,
    submitting: bool,
    rows: &[Row],
    rules: &[UpdateRule<'_>],
    method: &Method<'_>,
) -> Result<()> {
    ctx.transaction(|ctx| {
        for rule in rules {
            let mut parents: Vec<String> = Vec::new();
            let mut done: Vec<String> = Vec::new();
            for row in rows {
                let detail = text(row, rule.join_field).to_string();
                let parent = text(row, rule.percent_join_field).to_string();
                if !parent.is_empty() && !parents.contains(&parent) {
                    parents.push(parent);
                }
                if detail.is_empty() || done.contains(&detail) {
                    continue;
                }
                done.push(detail.clone());
                let current = (name, submitting);
                let mut total = source_total(
                    ctx,
                    rule.source_dt,
                    rule.join_field,
                    rule.source_field,
                    &detail,
                    current,
                    rule.include,
                )?;
                if let Some(second) = rule.second_source {
                    total += source_total(
                        ctx,
                        second.source_dt,
                        second.join_field,
                        second.source_field,
                        &detail,
                        ("", false),
                        None,
                    )?;
                }
                store::set_value(
                    ctx.store,
                    rule.target_dt,
                    &detail,
                    &[(rule.target_field, number(total))],
                )?;
            }
            if rule.target_parent_field.is_empty() {
                continue;
            }
            for parent in &parents {
                let value = percentage(ctx, rule, parent)?;
                let mut values = vec![(
                    rule.target_parent_field,
                    number(flt(&Value::from(value.to_string()))),
                )];
                if let Some((field, keyword)) = rule.status_field {
                    values.push((field, Value::from(determine_status(value, keyword))));
                }
                write(ctx, rule.target_parent_dt, parent, values, true)?;
                set_status(ctx, rule.target_parent_dt, parent, method, true)?;
            }
        }
        Ok(())
    })
}

/// Cek kelebihan untuk satu baris tujuan (`validate_qty` + `check_overflow_with_allowance`): gagal dengan
/// `OverAllowanceError` bila `done` melebihi `limit` di atas `allowance` persen. `limit` 0 tidak dicek.
pub fn check_overflow(done: f64, limit: f64, allowance: f64, what: &str, item: &str) -> Result<()> {
    if limit == 0.0 || done <= limit {
        return Ok(());
    }
    let percent = ((done - limit) / limit) * 100.0;
    if percent - allowance <= 0.01 {
        return Ok(());
    }
    let reduce_by = done - limit * (100.0 + allowance) / 100.0;
    Err(Error::validation_kind(
        "OverAllowanceError",
        format!("This document is over limit by {what} {reduce_by} for item {item}."),
    ))
}
