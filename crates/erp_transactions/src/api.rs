//! Fungsi whitelist `/api/method` mesin transaksi (TRX-09).
//!
//! | Method (path Python) | Argumen | Balasan |
//! |---|---|---|
//! | [`GET_ROUNDING_TAX_SETTINGS`] | tidak ada | `0`/`1` (`Accounts Settings.round_row_wise_tax`) |
//! | [`GET_ROUND_OFF_APPLICABLE_ACCOUNTS`] | `company`, `account_list`, `doc` | `null` (hanya diisi override regional; ERPNext tidak punya) |
//! | [`GET_PERIOD_DATE_RANGES`] | `period` (`Monthly`, `Quarterly`, `Half-Yearly`, `Yearly`), `fiscal_year` | `[[mulai, akhir], ...]` tanggal `YYYY-MM-DD` |
//! | [`GET_EXISTING_DRAFTS`] | `source_doctype`, `source_name`, `target_doctype` | nama draft `target_doctype` yang menautkan sumber, urut abjad |
//! | [`GET_PAYMENT_DATA`] | `invoice` | `[{mode_of_payment, amount}]`, kosong bila tanpa pembayaran POS |
//! | [`GET_INVOICE_ITEM_RETURNED_QTY`] | `doctype`, `invoice`, `customer`, `item_row_name` | `{qty, qty_in_stock_uom, stock_qty}` (`null` bila belum diretur), atau `null` bila invoice retur/draft |
//! | [`IS_INVOICE_RETURNABLE`] | `doctype`, `invoice` | `true` selama masih ada baris yang belum diretur penuh |
//! | [`CHECK_ITEM_QUALITY_INSPECTION`] | `doctype`, `docstatus`, `items` (list atau teks JSON) | baris item yang wajib diinspeksi |
//!
//! Semuanya butuh login (bukan `allow_guest`). Permission sama dengan Python: draft memakai izin baca DocType
//! tujuan dan `get_list`; data pembayaran dan retur memakai izin baca dokumen invoice; sisanya tanpa cek
//! tambahan.
//!
//! Beda dengan Python:
//! - `get_period_date_ranges` dengan `year_start_date` tanpa `year_end_date` di Python gagal `UnboundLocalError`;
//!   di sini ditolak sebagai error validasi.
//! - `get_existing_drafts` untuk DocType tujuan yang tidak dikenal registri menjadi error (Python mengembalikan
//!   `[]` hanya bila DocType-nya tidak ada), supaya DocType yang belum diport tidak terlihat tanpa draft.

use std::collections::{BTreeMap, BTreeSet};

use frappe_core::meta::FieldType;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::permissions::{self, Perm};
use frappe_core::query::{Filter, ListQuery, get_all, get_list};
use frappe_core::{Ctx, Error, Registry, Result, store};

use crate::value::{date, flag, float, int, record, setting_flag, setting_int, text, throw};

/// Path Python `get_rounding_tax_settings`.
pub const GET_ROUNDING_TAX_SETTINGS: &str = "erpnext.controllers.taxes_and_totals.get_rounding_tax_settings";
/// Path Python `get_round_off_applicable_accounts`.
pub const GET_ROUND_OFF_APPLICABLE_ACCOUNTS: &str =
    "erpnext.controllers.taxes_and_totals.get_round_off_applicable_accounts";
/// Path Python `get_period_date_ranges`.
pub const GET_PERIOD_DATE_RANGES: &str = "erpnext.controllers.trends.get_period_date_ranges";

/// Path Python `get_existing_drafts`.
pub const GET_EXISTING_DRAFTS: &str = "erpnext.controllers.draft_links.get_existing_drafts";
/// Path Python `get_payment_data`.
pub const GET_PAYMENT_DATA: &str = "erpnext.controllers.sales_and_purchase_return.get_payment_data";
/// Path Python `get_invoice_item_returned_qty`.
pub const GET_INVOICE_ITEM_RETURNED_QTY: &str =
    "erpnext.controllers.sales_and_purchase_return.get_invoice_item_returned_qty";
/// Path Python `is_invoice_returnable`.
pub const IS_INVOICE_RETURNABLE: &str = "erpnext.controllers.sales_and_purchase_return.is_invoice_returnable";
/// Path Python `check_item_quality_inspection`.
pub const CHECK_ITEM_QUALITY_INSPECTION: &str =
    "erpnext.controllers.stock_controller.check_item_quality_inspection";

/// Invoice yang punya retur lewat endpoint retur.
const RETURNABLE_INVOICE_DOCTYPES: [&str; 2] = ["Sales Invoice", "POS Invoice"];

/// Argumen tanpa isi.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct NoArgs {}

/// Argumen `get_round_off_applicable_accounts`.
#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct RoundOffAccounts {
    /// Company transaksi.
    pub company: String,
    /// Akun pajak dokumen (tidak dipakai tanpa override regional).
    pub account_list: Value,
    /// Dokumen (tidak dipakai tanpa override regional).
    #[serde(default)]
    pub doc: Option<Value>,
}

/// Argumen `get_period_date_ranges`.
#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct PeriodDateRanges {
    /// Panjang periode.
    pub period: String,
    /// Tahun buku.
    #[serde(default)]
    pub fiscal_year: Option<String>,
    /// Tanggal mulai tanpa tahun buku (tidak didukung, lihat dokumentasi modul).
    #[serde(default)]
    pub year_start_date: Option<String>,
}

/// `get_rounding_tax_settings`.
pub fn get_rounding_tax_settings(ctx: &mut Ctx<'_>, _args: NoArgs) -> Result<i64> {
    setting_int(ctx, "Accounts Settings", "round_row_wise_tax")
}

/// `get_round_off_applicable_accounts` tanpa override regional.
pub fn get_round_off_applicable_accounts(_ctx: &mut Ctx<'_>, _args: RoundOffAccounts) -> Result<Value> {
    Ok(Value::Null)
}

/// `get_period_date_ranges`: tahun buku dipotong menjadi periode; periode terakhir berhenti di akhir tahun.
pub fn get_period_date_ranges(ctx: &mut Ctx<'_>, args: PeriodDateRanges) -> Result<Vec<[String; 2]>> {
    if args.year_start_date.is_some_and(|d| !d.is_empty()) {
        return throw("year_start_date needs a fiscal_year to determine the year end");
    }
    let months = match args.period.as_str() {
        "Monthly" => 1,
        "Quarterly" => 3,
        "Half-Yearly" => 6,
        "Yearly" => 12,
        other => return throw(format!("Invalid period: {other}")),
    };
    let name = args.fiscal_year.unwrap_or_default();
    let year = record(ctx, "Fiscal Year", &name)?;
    let (Some(mut start), Some(end)) = (
        year.as_ref().and_then(|y| date(y, "year_start_date")),
        year.as_ref().and_then(|y| date(y, "year_end_date")),
    ) else {
        return Err(Error::not_found("Fiscal Year", name));
    };
    let mut ranges = Vec::new();
    for _ in (1..13).step_by(months as usize) {
        let period_end =
            frappe_core::dates::add_days(frappe_core::dates::add_months(start, months), -1).min(end);
        ranges.push([
            frappe_core::dates::iso(start),
            frappe_core::dates::iso(period_end),
        ]);
        if period_end == end {
            break;
        }
        start = frappe_core::dates::add_days(period_end, 1);
    }
    Ok(ranges)
}

/// Argumen `get_existing_drafts`.
#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct ExistingDrafts {
    /// DocType sumber.
    pub source_doctype: String,
    /// Nama dokumen sumber.
    pub source_name: String,
    /// DocType draft yang dicari.
    pub target_doctype: String,
}

/// `get_existing_drafts` (`DraftLinkFinder`): draft `target_doctype` yang menautkan sumber lewat field Link atau
/// Dynamic Link, di induk maupun child table.
pub fn get_existing_drafts(ctx: &mut Ctx<'_>, args: ExistingDrafts) -> Result<Vec<String>> {
    let target = args.target_doctype.as_str();
    let meta = ctx.doctype(target)?;
    if !permissions::has_permission(ctx, target, Perm::Read, None)? {
        return Ok(Vec::new());
    }
    let children = meta.table_fields().map(|(_, child)| child.to_string());
    let doctypes: BTreeSet<String> = children.collect();
    let mut names = BTreeSet::new();
    for (child, doctype) in
        std::iter::once((false, target.to_string())).chain(doctypes.into_iter().map(|d| (true, d)))
    {
        let Ok(meta) = ctx.doctype(&doctype) else {
            continue;
        };
        for field in &meta.fields {
            let mut filters = Vec::new();
            match (&field.fieldtype, field.options.as_deref()) {
                (FieldType::Link, Some(options)) if options == args.source_doctype => {}
                (FieldType::DynamicLink, Some(type_field)) => {
                    filters.push(Filter::eq(type_field, args.source_doctype.as_str()));
                }
                _ => continue,
            }
            filters.push(Filter::eq(field.fieldname.as_str(), args.source_name.as_str()));
            let mut parent_filters = vec![Filter::eq("docstatus", 0)];
            if child {
                filters.push(Filter::eq("parenttype", target));
                let query = ListQuery::filtered(filters).fields(&["parent"]);
                let parents: Vec<Value> = get_all(ctx, &doctype, &query)?
                    .into_iter()
                    .filter_map(|mut row| row.remove("parent"))
                    .collect();
                if parents.is_empty() {
                    continue;
                }
                parent_filters.push(Filter::new("name", "in", Value::Array(parents)));
            } else {
                parent_filters.extend(filters);
            }
            for row in get_list(ctx, target, &ListQuery::filtered(parent_filters))? {
                if let Some(Value::String(name)) = row.get("name") {
                    names.insert(name.clone());
                }
            }
        }
    }
    Ok(names.into_iter().collect())
}

/// Argumen `get_payment_data`.
#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct PaymentData {
    /// Sales Invoice atau POS Invoice.
    pub invoice: String,
}

/// Invoice `name` bila `ctx.user` boleh membacanya.
fn readable_invoice(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Value> {
    if !RETURNABLE_INVOICE_DOCTYPES.contains(&doctype) {
        return Err(Error::PermissionDenied("Invalid document type".into()));
    }
    let row = store::get(ctx.store, doctype, name)?.ok_or_else(|| Error::not_found(doctype, name))?;
    permissions::check(ctx, doctype, Perm::Read, Some(&row))?;
    Ok(Value::Object(row))
}

/// `get_payment_data`: baris pembayaran POS invoice.
pub fn get_payment_data(ctx: &mut Ctx<'_>, args: PaymentData) -> Result<Vec<Value>> {
    const PAYMENT: &str = "Sales Invoice Payment";
    let query = ListQuery::filtered(vec![Filter::eq("parent", args.invoice.as_str())]).fields(&[
        "parenttype",
        "mode_of_payment",
        "amount",
    ]);
    let rows: Vec<Value> = get_all(ctx, PAYMENT, &query)?
        .into_iter()
        .map(Value::Object)
        .collect();
    let Some(parenttype) = rows.first().map(|r| text(r, "parenttype").to_string()) else {
        return Ok(Vec::new());
    };
    if parenttype.is_empty() {
        return Ok(Vec::new());
    }
    readable_invoice(ctx, &parenttype, &args.invoice)?;
    Ok(rows
        .iter()
        .map(|r| json!({"mode_of_payment": r["mode_of_payment"], "amount": float(r, "amount")}))
        .collect())
}

/// Argumen `get_invoice_item_returned_qty`.
#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct ReturnedQty {
    /// Sales Invoice atau POS Invoice.
    pub doctype: String,
    /// Invoice asal.
    pub invoice: String,
    /// Customer invoice asal.
    pub customer: String,
    /// Baris item invoice asal.
    pub item_row_name: String,
}

/// Baris item semua retur submit atas `invoice`, dikelompokkan menurut baris asal.
fn returned_rows(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    invoice: &str,
    customer: &str,
) -> Result<BTreeMap<String, Vec<Value>>> {
    let returns = ListQuery::filtered(vec![
        Filter::eq("return_against", invoice),
        Filter::eq("customer", customer),
        Filter::eq("docstatus", 1),
        Filter::eq("is_return", 1),
    ]);
    let names: Vec<Value> = get_all(ctx, doctype, &returns)?
        .into_iter()
        .filter_map(|mut row| row.remove("name"))
        .collect();
    let mut out: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    if names.is_empty() {
        return Ok(out);
    }
    let child = format!("{doctype} Item");
    let reference = child.to_lowercase().replace(' ', "_");
    let query = ListQuery::filtered(vec![Filter::new("parent", "in", Value::Array(names))]).fields(&["*"]);
    for row in get_all(ctx, &child, &query)? {
        let row = Value::Object(row);
        let source = text(&row, &reference).to_string();
        out.entry(source).or_default().push(row);
    }
    Ok(out)
}

/// `get_invoice_item_returned_qty` (`get_returned_qty_map_for_row`).
pub fn get_invoice_item_returned_qty(ctx: &mut Ctx<'_>, args: ReturnedQty) -> Result<Value> {
    let invoice = readable_invoice(ctx, &args.doctype, &args.invoice)?;
    if flag(&invoice, "is_return") || int(&invoice, "docstatus") != 1 {
        return Ok(Value::Null);
    }
    let mut returned = returned_rows(ctx, &args.doctype, &args.invoice, &args.customer)?;
    let Some(rows) = returned.remove(&args.item_row_name) else {
        return Ok(json!({"qty": null, "qty_in_stock_uom": null, "stock_qty": null}));
    };
    let sum = |value: &dyn Fn(&Value) -> f64| rows.iter().map(value).sum::<f64>();
    Ok(json!({
        "qty": sum(&|r| float(r, "qty").abs()),
        "qty_in_stock_uom": sum(&|r| float(r, "qty").abs() * float(r, "conversion_factor")),
        "stock_qty": sum(&|r| float(r, "stock_qty").abs()),
    }))
}

/// Argumen `is_invoice_returnable`.
#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct Returnable {
    /// Sales Invoice atau POS Invoice.
    pub doctype: String,
    /// Invoice.
    pub invoice: String,
}

/// `is_invoice_returnable`.
pub fn is_invoice_returnable(ctx: &mut Ctx<'_>, args: Returnable) -> Result<bool> {
    let invoice = readable_invoice(ctx, &args.doctype, &args.invoice)?;
    if flag(&invoice, "is_return") || int(&invoice, "docstatus") == 0 {
        return Ok(false);
    }
    let query =
        ListQuery::filtered(vec![Filter::eq("parent", args.invoice.as_str())]).fields(&["name", "qty"]);
    let items: Vec<Value> = get_all(ctx, &format!("{} Item", args.doctype), &query)?
        .into_iter()
        .map(Value::Object)
        .collect();
    let returned = returned_rows(ctx, &args.doctype, &args.invoice, text(&invoice, "customer"))?;
    let fully_returned = items
        .iter()
        .filter(|item| {
            returned.get(text(item, "name")).is_some_and(|rows| {
                rows.iter().map(|r| float(r, "qty").abs()).sum::<f64>() == float(item, "qty")
            })
        })
        .count();
    Ok(items.len() != fully_returned)
}

/// Argumen `check_item_quality_inspection`.
#[derive(Debug, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct QualityInspectionItems {
    /// DocType transaksi.
    pub doctype: String,
    /// `docstatus` dokumen.
    pub docstatus: Value,
    /// Baris item (list, atau teks JSON).
    pub items: Value,
}

/// `check_item_quality_inspection`: baris yang itemnya wajib diinspeksi.
pub fn check_item_quality_inspection(ctx: &mut Ctx<'_>, args: QualityInspectionItems) -> Result<Vec<Value>> {
    let items = match args.items {
        Value::String(json) => serde_json::from_str(&json)?,
        other => other,
    };
    let items = items.as_array().cloned().unwrap_or_default();
    let field = match args.doctype.as_str() {
        "Purchase Receipt" | "Purchase Invoice" | "Subcontracting Receipt" => {
            "inspection_required_before_purchase"
        }
        "Sales Invoice" | "Delivery Note" => "inspection_required_before_delivery",
        "Stock Entry" => return Ok(items),
        _ => return Ok(Vec::new()),
    };
    if frappe_core::num::cint(&args.docstatus, 0) == 1
        && setting_flag(
            ctx,
            "Stock Settings",
            "allow_to_make_quality_inspection_after_purchase_or_delivery",
        )?
    {
        return Ok(items);
    }
    let codes: Vec<Value> = items.iter().map(|i| Value::from(text(i, "item_code"))).collect();
    if codes.is_empty() {
        return Ok(items);
    }
    let query = ListQuery::filtered(vec![
        Filter::new("name", "in", Value::Array(codes)),
        Filter::eq(field, 1),
    ]);
    let required: BTreeSet<String> = get_all(ctx, "Item", &query)?
        .iter()
        .filter_map(|row| row.get("name").and_then(Value::as_str).map(str::to_string))
        .collect();
    Ok(items
        .into_iter()
        .filter(|i| required.contains(text(i, "item_code")))
        .collect())
}

/// Mendaftarkan fungsi whitelist. Seperti job terjadwal, fungsi hanya didaftarkan bila DocType yang dibacanya
/// dilayani Rust, supaya permintaannya tidak diambil alih dari Python.
pub fn register(reg: &mut Registry) -> &mut Registry {
    if reg.has("Accounts Settings") {
        reg.whitelist(GET_ROUNDING_TAX_SETTINGS, Method::new(get_rounding_tax_settings));
        reg.whitelist(
            GET_ROUND_OFF_APPLICABLE_ACCOUNTS,
            Method::new(get_round_off_applicable_accounts),
        );
    }
    if reg.has("Fiscal Year") {
        reg.whitelist(GET_PERIOD_DATE_RANGES, Method::new(get_period_date_ranges));
    }
    let invoices = reg.has("Sales Invoice") && reg.has("Purchase Invoice");
    if invoices {
        reg.whitelist(GET_EXISTING_DRAFTS, Method::new(get_existing_drafts));
    }
    if invoices && reg.has("Sales Invoice Payment") {
        reg.whitelist(GET_PAYMENT_DATA, Method::new(get_payment_data));
        reg.whitelist(
            GET_INVOICE_ITEM_RETURNED_QTY,
            Method::new(get_invoice_item_returned_qty),
        );
        reg.whitelist(IS_INVOICE_RETURNABLE, Method::new(is_invoice_returnable));
    }
    if reg.has("Stock Settings") && reg.has("Item") {
        reg.whitelist(
            CHECK_ITEM_QUALITY_INSPECTION,
            Method::new(check_item_quality_inspection),
        );
    }
    crate::queries::register(reg)
}
