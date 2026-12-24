//! Serial and Batch Bundle (STK-05-011). Port inti `stock/serial_batch_bundle/{creation,valuation,
//! serial_no_status}.py` dan `doctype/serial_and_batch_bundle/`.
//!
//! - Controller bundle: nomor seri/batch wajib sesuai item, tidak boleh ganda, tanda qty mengikuti jenis transaksi.
//! - [`attach`] menyiapkan bundle satu baris voucher: memakai bundle yang sudah dipilih, atau membuatnya dari
//!   `batch_no`/`serial_no` baris, atau membuat nomor baru (masuk) / memilih otomatis FIFO/LIFO/Expiry (keluar).
//! - [`Running`] menilai entri Stock Ledger yang punya bundle: barang keluar per batch (rata-rata batch) atau per
//!   nomor seri (rate masuk terakhirnya), sambil mengecek batch tidak negatif dan nomor seri ada di gudang.
//!
//! Belum: retur, barang ditolak, packed item, Stock Reconciliation, reservasi stok, valuasi antrean FIFO untuk
//! batch tanpa batchwise valuation (dipakai rate rata-rata gudang), dan ledger lama `batch_no`/`serial_no`.

use std::collections::{HashMap, HashSet};

use frappe_core::document::{self, Controller};
use frappe_core::meta::chrono::{Days, NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::{FromPrimitive, ToPrimitive};
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::naming;
use frappe_core::num::{cint, flt};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, single};

use crate::batch::{BATCH, SERIAL_NO, via_stock_ledger};
use crate::{Batch, SerialAndBatchBundle, SerialAndBatchEntry, SerialNo, StockSettings};

const ENTRY: &str = "Serial and Batch Entry";

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn flag(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(|v| cint(v, 0) != 0)
}

fn number(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(Decimal::ZERO, flt).to_f64().unwrap_or(0.0)
}

fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

fn some(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_string())
}

fn float(value: Decimal) -> f64 {
    value.to_f64().unwrap_or(0.0)
}

fn decimal(value: f64) -> Decimal {
    Decimal::from_f64(value).map_or(Decimal::ZERO, |d| d.round_dp(9).normalize())
}

fn json(value: f64) -> Value {
    serde_json::Number::from_f64(value).map_or(Value::from(0), Value::Number)
}

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

fn item_row(ctx: &mut Ctx<'_>, item_code: &str) -> Result<Row> {
    store::get(ctx.store, "Item", item_code)?.ok_or_else(|| Error::not_found("Item", item_code))
}

fn record(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Row> {
    store::get(ctx.store, doctype, name)?.ok_or_else(|| Error::not_found(doctype, name))
}

/// Setting Check di Stock Settings; `default` bila belum pernah disimpan.
fn setting_on(ctx: &mut Ctx<'_>, field: &str, default: bool) -> Result<bool> {
    let stored = ctx.store.singles(StockSettings::DOCTYPE)?;
    Ok(stored
        .get(field)
        .filter(|v| !v.is_null())
        .map_or(default, |v| cint(v, 0) != 0))
}

/// Item memakai nomor seri atau batch.
pub fn is_tracked(item: &Row) -> bool {
    flag(item, "has_serial_no") || flag(item, "has_batch_no")
}

impl Controller for SerialAndBatchBundle {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if cint(
            &single::get_value(ctx, StockSettings::DOCTYPE, "enable_serial_and_batch_no_for_item")?,
            0,
        ) == 0
        {
            return throw(
                "Please check the 'Activate Serial and Batch No for Item' checkbox in the Stock Settings to make Serial and Batch Bundle for the item.",
            );
        }
        let item_code = s(&self.item_code).to_string();
        let item = item_row(ctx, &item_code)?;
        let (serial, batch) = (flag(&item, "has_serial_no"), flag(&item, "has_batch_no"));
        if !serial && !batch {
            return throw(format!(
                "The Item {item_code} does not have Serial No or Batch No"
            ));
        }
        self.has_serial_no = serial;
        self.has_batch_no = batch;
        self.item_name = some(text(&item, "item_name"));
        self.item_group = some(text(&item, "item_group"));
        let outward = s(&self.type_of_transaction) == "Outward";
        let mut serials = HashSet::new();
        let mut batches = HashSet::new();
        let (mut total_qty, mut total_amount) = (0.0, 0.0);
        for (i, entry) in self.entries.iter_mut().enumerate() {
            let idx = i + 1;
            let serial_no = s(&entry.serial_no).to_string();
            let batch_no = s(&entry.batch_no).to_string();
            if serial && serial_no.is_empty() {
                return throw(format!(
                    "At row {idx}: Serial No is mandatory for Item {item_code}"
                ));
            }
            if batch && batch_no.is_empty() {
                return throw(format!(
                    "At row {idx}: Batch No is mandatory for Item {item_code}"
                ));
            }
            if entry.qty.is_zero() && !serial {
                return throw(format!("At row {idx}: Qty is mandatory for the batch {batch_no}"));
            }
            if batch {
                let row = record(ctx, Batch::DOCTYPE, &batch_no)?;
                if text(&row, "item") != item_code {
                    return throw(format!(
                        "Batch Nos {} does not belong to Item {item_code}",
                        text(&row, "batch_id")
                    ));
                }
                if !serial && !batches.insert(batch_no.clone()) {
                    return throw(format!(
                        "At row {idx}: Batch No {} is duplicated",
                        text(&row, "batch_id")
                    ));
                }
            }
            if serial {
                let row = record(ctx, SerialNo::DOCTYPE, &serial_no)?;
                if text(&row, "item_code") != item_code {
                    return throw(format!(
                        "Serial Nos {} does not belong to Item {item_code}",
                        text(&row, "serial_no")
                    ));
                }
                if outward
                    && batch
                    && !text(&row, "batch_no").is_empty()
                    && text(&row, "batch_no") != batch_no
                {
                    return throw(format!(
                        "Serial No {} does not belong to Batch No {batch_no}",
                        text(&row, "serial_no")
                    ));
                }
                if !serials.insert(serial_no.clone()) {
                    return throw(format!(
                        "At row {idx}: Serial No {} is duplicated",
                        text(&row, "serial_no")
                    ));
                }
            }
            let qty = if serial { 1.0 } else { float(entry.qty).abs() };
            let qty = if outward { -qty } else { qty };
            entry.qty = decimal(qty);
            entry.is_outward = outward;
            let amount = qty * float(entry.incoming_rate);
            entry.stock_value_difference = decimal(amount);
            entry.item_code.clone_from(&self.item_code);
            entry.warehouse.clone_from(&self.warehouse);
            entry.posting_datetime = self.posting_datetime;
            entry.voucher_type.clone_from(&self.voucher_type);
            entry.voucher_no.clone_from(&self.voucher_no);
            entry.voucher_detail_no.clone_from(&self.voucher_detail_no);
            entry.type_of_transaction.clone_from(&self.type_of_transaction);
            entry.is_cancelled = self.is_cancelled;
            total_qty += qty;
            total_amount += amount;
        }
        self.total_qty = decimal(total_qty);
        self.total_amount = decimal(total_amount);
        self.avg_rate = if total_qty == 0.0 {
            Decimal::ZERO
        } else {
            decimal((total_amount / total_qty).abs())
        };
        Ok(())
    }
}

/// Satu baris voucher yang membutuhkan bundle.
#[derive(Debug, Clone)]
pub struct Request {
    /// Item baris.
    pub item_code: String,
    /// Gudang pergerakan.
    pub warehouse: String,
    /// Company voucher.
    pub company: String,
    /// DocType voucher.
    pub voucher_type: String,
    /// Nama voucher.
    pub voucher_no: String,
    /// Nama baris voucher.
    pub voucher_detail_no: String,
    /// Waktu posting voucher.
    pub posting_datetime: NaiveDateTime,
    /// Qty dalam stock UOM: positif masuk, negatif keluar.
    pub qty: f64,
    /// Rate masuk (barang masuk).
    pub rate: f64,
    /// Bundle yang dipilih di baris voucher (kosong bila belum ada).
    pub bundle: String,
    /// `batch_no` baris.
    pub batch_no: String,
    /// `serial_no` baris, satu nomor per elemen.
    pub serial_nos: Vec<String>,
    /// Bundle keluar yang isinya disalin (kaki masuk transfer antar gudang).
    pub copy_from: String,
}

/// Isi satu entri sebelum dijadikan dokumen.
struct Line {
    serial_no: String,
    batch_no: String,
    qty: f64,
}

/// Entri bundle, urut `idx`.
pub fn entries_of(ctx: &mut Ctx<'_>, bundle: &str) -> Result<Vec<Row>> {
    ctx.store.find(ENTRY, &[("parent", Value::from(bundle))])
}

/// `check_future_entries_exists`: nomor seri yang sudah bergerak sesudah bundle ini membuat transaksi mundur
/// atau pembatalannya ditolak. Item batch saja hanya tertahan Stock Reconciliation batch, yang belum didukung.
fn check_future_entries(ctx: &mut Ctx<'_>, bundle: &str, cancelled: bool) -> Result<()> {
    let own = entries_of(ctx, bundle)?;
    let Some(first) = own.first() else {
        return Ok(());
    };
    let serials: HashSet<&str> = own
        .iter()
        .map(|e| text(e, "serial_no"))
        .filter(|v| !v.is_empty())
        .collect();
    if serials.is_empty() {
        return Ok(());
    }
    let at = text(first, "posting_datetime");
    let filters = [
        ("item_code", Value::from(text(first, "item_code"))),
        ("is_cancelled", Value::from(0)),
        ("docstatus", Value::from(1)),
    ];
    let mut later = Vec::new();
    for entry in ctx.store.find(ENTRY, &filters)? {
        if text(&entry, "parent") != bundle
            && !text(&entry, "type_of_transaction").is_empty()
            && text(&entry, "posting_datetime") > at
            && serials.contains(text(&entry, "serial_no"))
        {
            later.push(entry);
        }
    }
    if later.is_empty() {
        return Ok(());
    }
    let mut used = Vec::new();
    for entry in &later {
        let number = text(
            &record(ctx, SerialNo::DOCTYPE, text(entry, "serial_no"))?,
            "serial_no",
        )
        .to_string();
        used.push(format!(
            "{number} in {} {}",
            text(entry, "voucher_type"),
            text(entry, "voucher_no")
        ));
    }
    used.sort();
    used.dedup();
    let reason = if cancelled {
        "You cannot cancel this transaction because the Serial Nos below are used in later transactions. Cancel \
         those transactions first."
    } else {
        "You cannot post this backdated transaction because the Serial Nos below are used in later transactions. \
         Cancel those transactions first, or post this transaction after them."
    };
    Err(Error::validation_kind(
        "SerialNoExistsInFutureTransactionError",
        format!("{reason} {}", used.join(", ")),
    ))
}

/// Bundle untuk satu baris voucher (dibuat atau dikaitkan, lalu di-submit). Mengembalikan namanya.
pub fn attach(ctx: &mut Ctx<'_>, req: &Request) -> Result<String> {
    let name = attach_unchecked(ctx, req)?;
    check_future_entries(ctx, &name, false)?;
    Ok(name)
}

fn attach_unchecked(ctx: &mut Ctx<'_>, req: &Request) -> Result<String> {
    if !req.bundle.is_empty() {
        let row = record(ctx, SerialAndBatchBundle::DOCTYPE, &req.bundle)?;
        // bundle voucher yang dibatalkan (misalnya tersalin saat amend) diabaikan
        if !flag(&row, "is_cancelled") {
            return link(ctx, req);
        }
    }
    let lines = lines_for(ctx, req)?;
    let outward = req.qty < 0.0;
    let mut bundle = SerialAndBatchBundle {
        company: some(&req.company),
        item_code: some(&req.item_code),
        warehouse: some(&req.warehouse),
        voucher_type: some(&req.voucher_type),
        voucher_no: some(&req.voucher_no),
        voucher_detail_no: some(&req.voucher_detail_no),
        posting_datetime: Some(req.posting_datetime),
        type_of_transaction: Some(if outward { "Outward" } else { "Inward" }.into()),
        entries: lines
            .into_iter()
            .map(|line| SerialAndBatchEntry {
                serial_no: some(&line.serial_no),
                batch_no: some(&line.batch_no),
                qty: decimal(line.qty),
                incoming_rate: decimal(if outward { 0.0 } else { req.rate }),
                ..SerialAndBatchEntry::default()
            })
            .collect(),
        ..SerialAndBatchBundle::default()
    };
    bundle.base.docstatus = DocStatus::Submitted;
    ctx.with_flags(
        |f| {
            f.ignore_permissions = true;
            f.ignore_links = true;
        },
        |ctx| document::insert(ctx, &mut bundle),
    )?;
    check_total(float(bundle.total_qty), req)?;
    Ok(bundle.base.name)
}

/// `validate_bundle_qty` di `ledger_posting.py`.
fn check_total(total: f64, req: &Request) -> Result<()> {
    if (total - req.qty).abs() > 1e-6 {
        return throw(format!(
            "Total qty {total} of Serial and Batch Bundle is not equal to Actual Qty {} in the {} {}",
            req.qty, req.voucher_type, req.voucher_no
        ));
    }
    Ok(())
}

/// Kaitkan bundle yang dipilih pengguna ke baris voucher.
fn link(ctx: &mut Ctx<'_>, req: &Request) -> Result<String> {
    let mut bundle: SerialAndBatchBundle = document::get(ctx, &req.bundle)?;
    let used = s(&bundle.voucher_no);
    if bundle.base.docstatus == DocStatus::Submitted && used != req.voucher_no {
        return throw(format!(
            "Serial and Batch Bundle {} has already been used in {} {used}",
            req.bundle,
            s(&bundle.voucher_type)
        ));
    }
    let warehouse = s(&bundle.warehouse);
    if s(&bundle.item_code) != req.item_code || (!warehouse.is_empty() && warehouse != req.warehouse) {
        return throw(format!(
            "The Serial and Batch Bundle {} does not belong to Item {} or Warehouse {}",
            req.bundle, req.item_code, req.warehouse
        ));
    }
    let expected = if req.qty < 0.0 { "Outward" } else { "Inward" };
    if s(&bundle.type_of_transaction) != expected {
        return throw(format!(
            "The type of transaction of Serial and Batch Bundle {} should be {expected}",
            req.bundle
        ));
    }
    if bundle.base.docstatus == DocStatus::Draft {
        bundle.warehouse = some(&req.warehouse);
        bundle.company = some(&req.company);
        bundle.voucher_type = some(&req.voucher_type);
        bundle.voucher_no = some(&req.voucher_no);
        bundle.voucher_detail_no = some(&req.voucher_detail_no);
        bundle.posting_datetime = Some(req.posting_datetime);
        ctx.with_flags(
            |f| {
                f.ignore_permissions = true;
                f.ignore_links = true;
            },
            |ctx| document::submit(ctx, &mut bundle),
        )?;
    }
    check_total(float(bundle.total_qty), req)?;
    Ok(req.bundle.clone())
}

/// Isi bundle baru dari baris voucher.
fn lines_for(ctx: &mut Ctx<'_>, req: &Request) -> Result<Vec<Line>> {
    if !req.copy_from.is_empty() {
        return Ok(entries_of(ctx, &req.copy_from)?
            .iter()
            .map(|e| Line {
                serial_no: text(e, "serial_no").to_string(),
                batch_no: text(e, "batch_no").to_string(),
                qty: number(e, "qty").abs(),
            })
            .collect());
    }
    let item = item_row(ctx, &req.item_code)?;
    let outward = req.qty < 0.0;
    let quantity = req.qty.abs();
    let serial = flag(&item, "has_serial_no");
    let batch = flag(&item, "has_batch_no");
    let given = !req.batch_no.is_empty() || !req.serial_nos.is_empty();
    if outward && !given && !setting_on(ctx, "auto_create_serial_and_batch_bundle_for_outward", true)? {
        return throw(format!(
            "Serial and Batch Bundle not set for item {} in warehouse {}",
            req.item_code, req.warehouse
        ));
    }
    let batch_no = if req.batch_no.is_empty() {
        String::new()
    } else {
        batch_name(ctx, &req.item_code, &req.batch_no)?
    };
    if !serial {
        if !batch_no.is_empty() {
            return Ok(vec![Line {
                serial_no: String::new(),
                batch_no,
                qty: quantity,
            }]);
        }
        if outward {
            return pick_batches(ctx, req, quantity);
        }
        return Ok(vec![Line {
            serial_no: String::new(),
            batch_no: new_batch(ctx, &item, req)?,
            qty: quantity,
        }]);
    }
    if quantity.fract().abs() > 1e-9 {
        return throw(format!(
            "Qty of Item {} with Serial No must be a whole number",
            req.item_code
        ));
    }
    // qty di atas sudah dicek bulat
    let count = quantity.round() as usize;
    if outward {
        let names = if req.serial_nos.is_empty() {
            pick_serials(ctx, req, &batch_no, count)?
        } else {
            let mut names = Vec::new();
            for number in &req.serial_nos {
                names.push(SERIAL_NO.resolve(ctx, &req.item_code, number)?);
            }
            names
        };
        check_count(&names, count, req)?;
        let mut lines = Vec::new();
        for name in names {
            let row = record(ctx, SerialNo::DOCTYPE, &name)?;
            let own = if batch {
                let own = text(&row, "batch_no");
                if own.is_empty() {
                    batch_no.clone()
                } else {
                    own.to_string()
                }
            } else {
                String::new()
            };
            lines.push(Line {
                serial_no: name,
                batch_no: own,
                qty: 1.0,
            });
        }
        return Ok(lines);
    }
    let batch_no = match (batch, batch_no.is_empty()) {
        (true, true) => new_batch(ctx, &item, req)?,
        (true, false) => batch_no,
        (false, _) => String::new(),
    };
    let numbers = if req.serial_nos.is_empty() {
        new_serial_numbers(ctx, &item, count)?
    } else {
        req.serial_nos.clone()
    };
    check_count(&numbers, count, req)?;
    let mut lines = Vec::new();
    for number in numbers {
        lines.push(Line {
            serial_no: serial_name(ctx, &item, req, &number, &batch_no)?,
            batch_no: batch_no.clone(),
            qty: 1.0,
        });
    }
    Ok(lines)
}

fn check_count(found: &[String], count: usize, req: &Request) -> Result<()> {
    if found.len() != count {
        return throw(format!(
            "Item {}: {count} Serial Numbers required for Qty, {} provided",
            req.item_code,
            found.len()
        ));
    }
    Ok(())
}

/// Nama Batch dari isian `batch_no`: nama dokumen, atau nomor batch item itu.
fn batch_name(ctx: &mut Ctx<'_>, item_code: &str, value: &str) -> Result<String> {
    if store::get(ctx.store, Batch::DOCTYPE, value)?.is_some() {
        return Ok(value.to_string());
    }
    BATCH.resolve(ctx, item_code, value)
}

fn new_batch(ctx: &mut Ctx<'_>, item: &Row, req: &Request) -> Result<String> {
    if !flag(item, "create_new_batch") {
        return throw(format!("Batch No is mandatory for Item {}", req.item_code));
    }
    let mut batch = Batch {
        item: some(&req.item_code),
        reference_doctype: some(&req.voucher_type),
        reference_name: some(&req.voucher_no),
        ..Batch::default()
    };
    ctx.with_flags(
        |f| {
            f.ignore_permissions = true;
            f.ignore_links = true;
        },
        |ctx| document::insert(ctx, &mut batch),
    )?;
    Ok(batch.base.name)
}

/// Nomor seri baru dari `serial_no_series` item.
fn new_serial_numbers(ctx: &mut Ctx<'_>, item: &Row, count: usize) -> Result<Vec<String>> {
    let series = text(item, "serial_no_series").to_string();
    if series.is_empty() {
        return throw(format!(
            "Please set Serial No Series in the item {} or create Serial and Batch Bundle manually.",
            text(item, "name")
        ));
    }
    let mut out = Vec::new();
    for _ in 0..count {
        out.push(naming::make_autoname(ctx, &series, item)?);
    }
    Ok(out)
}

/// Serial No bernomor `number`; dibuat bila belum ada.
fn serial_name(ctx: &mut Ctx<'_>, item: &Row, req: &Request, number: &str, batch_no: &str) -> Result<String> {
    if let Some(name) = SERIAL_NO.records(ctx, &req.item_code, number)?.into_iter().next() {
        return Ok(name);
    }
    let mut serial = SerialNo {
        serial_no: some(number),
        item_code: some(&req.item_code),
        item_name: some(text(item, "item_name")),
        company: some(&req.company),
        batch_no: some(batch_no),
        reference_doctype: some(&req.voucher_type),
        reference_name: some(&req.voucher_no),
        posting_date: Some(req.posting_datetime.date()),
        ..SerialNo::default()
    };
    ctx.with_flags(
        |f| {
            f.ignore_permissions = true;
            f.ignore_links = true;
        },
        |ctx| via_stock_ledger(|| document::insert(ctx, &mut serial)),
    )?;
    Ok(serial.base.name)
}

fn based_on(ctx: &mut Ctx<'_>) -> Result<String> {
    let value = single::get_value(ctx, StockSettings::DOCTYPE, "pick_serial_and_batch_based_on")?;
    Ok(value.as_str().unwrap_or("").to_string())
}

fn not_enough<T>(req: &Request, available: f64, required: f64) -> Result<T> {
    throw(format!(
        "For the item {}, the Available qty {available} is less than the Required Qty {required} in the warehouse {}. Please add sufficient qty in the warehouse.",
        req.item_code, req.warehouse
    ))
}

/// `get_auto_batch_nos`: batch yang masih bersisa di gudang pada waktu `at`, urut FIFO/LIFO/Expiry, tanpa yang
/// nonaktif atau kedaluwarsa. Hasil `(nama Batch, qty)`.
pub fn available_batches(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    warehouse: &str,
    at: NaiveDateTime,
) -> Result<Vec<(String, f64)>> {
    let at = at.format("%Y-%m-%d %H:%M:%S%.6f").to_string();
    let filters = [
        ("item_code", Value::from(item_code)),
        ("warehouse", Value::from(warehouse)),
        ("is_cancelled", Value::from(0)),
        ("docstatus", Value::from(1)),
    ];
    // (qty sampai waktu posting, qty keseluruhan)
    let mut balances: HashMap<String, (f64, f64)> = HashMap::new();
    for row in ctx.store.find(ENTRY, &filters)? {
        let batch = text(&row, "batch_no");
        if batch.is_empty() {
            continue;
        }
        let total = balances.entry(batch.to_string()).or_default();
        let qty = number(&row, "qty");
        total.1 += qty;
        if text(&row, "posting_datetime") <= at.as_str() {
            total.0 += qty;
        }
    }
    let today = ctx.now().date().format("%Y-%m-%d").to_string();
    // (kedaluwarsa, dibuat, batch, qty)
    let mut available: Vec<(String, String, String, f64)> = Vec::new();
    for (batch, (until, total)) in balances {
        if until <= 1e-9 || total <= 1e-9 {
            continue;
        }
        let row = record(ctx, Batch::DOCTYPE, &batch)?;
        let expiry = text(&row, "expiry_date").to_string();
        if flag(&row, "disabled") || (!expiry.is_empty() && expiry < today) {
            continue;
        }
        available.push((expiry, text(&row, "creation").to_string(), batch, until));
    }
    match based_on(ctx)?.as_str() {
        "LIFO" => available.sort_by(|a, b| (&b.1, &b.2).cmp(&(&a.1, &a.2))),
        "Expiry" => available.sort_by(|a, b| {
            let key = |e: &str| {
                if e.is_empty() {
                    "9999-12-31".to_string()
                } else {
                    e.to_string()
                }
            };
            (key(&a.0), &a.1, &a.2).cmp(&(key(&b.0), &b.1, &b.2))
        }),
        _ => available.sort_by(|a, b| (&a.1, &a.2).cmp(&(&b.1, &b.2))),
    }
    Ok(available
        .into_iter()
        .map(|(_, _, batch, qty)| (batch, qty))
        .collect())
}

fn pick_batches(ctx: &mut Ctx<'_>, req: &Request, quantity: f64) -> Result<Vec<Line>> {
    let available = available_batches(ctx, &req.item_code, &req.warehouse, req.posting_datetime)?;
    let mut lines = Vec::new();
    let mut rest = quantity;
    for (batch, qty) in available {
        if rest <= 1e-9 {
            break;
        }
        let take = qty.min(rest);
        rest -= take;
        lines.push(Line {
            serial_no: String::new(),
            batch_no: batch,
            qty: take,
        });
    }
    if rest > 1e-6 {
        return not_enough(req, quantity - rest, quantity);
    }
    Ok(lines)
}

/// Satu Serial No yang berada di gudang.
#[derive(Debug, Clone)]
pub struct AvailableSerial {
    /// Nama dokumen Serial No.
    pub name: String,
    /// Nomor seri.
    pub serial_no: String,
    /// Batch nomor seri itu (bila ada).
    pub batch_no: String,
}

/// `get_available_serial_nos`: nomor seri di gudang, urut FIFO/LIFO/Expiry.
pub fn available_serials(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    warehouse: &str,
) -> Result<Vec<AvailableSerial>> {
    let filters = [
        ("item_code", Value::from(item_code)),
        ("warehouse", Value::from(warehouse)),
    ];
    let mut rows = ctx.store.find(SerialNo::DOCTYPE, &filters)?;
    let key = |r: &Row, field: &str| (text(r, field).to_string(), text(r, "serial_no").to_string());
    match based_on(ctx)?.as_str() {
        "LIFO" => rows.sort_by_key(|r| std::cmp::Reverse(key(r, "creation"))),
        "Expiry" => rows.sort_by_key(|r| key(r, "amc_expiry_date")),
        _ => rows.sort_by_key(|r| key(r, "creation")),
    }
    Ok(rows
        .iter()
        .map(|r| AvailableSerial {
            name: text(r, "name").to_string(),
            serial_no: text(r, "serial_no").to_string(),
            batch_no: text(r, "batch_no").to_string(),
        })
        .collect())
}

/// Nomor seri otomatis untuk baris keluar, tanpa yang sudah diambil baris lain voucher ini.
fn pick_serials(ctx: &mut Ctx<'_>, req: &Request, batch_no: &str, count: usize) -> Result<Vec<String>> {
    let taken: HashSet<String> = ctx
        .store
        .find(
            ENTRY,
            &[
                ("voucher_no", Value::from(req.voucher_no.as_str())),
                ("type_of_transaction", Value::from("Outward")),
                ("is_cancelled", Value::from(0)),
            ],
        )?
        .iter()
        .map(|e| text(e, "serial_no").to_string())
        .collect();
    let mut found = available_serials(ctx, &req.item_code, &req.warehouse)?;
    found.retain(|r| !taken.contains(&r.name) && (batch_no.is_empty() || r.batch_no == batch_no));
    if found.len() < count {
        #[allow(clippy::cast_precision_loss)]
        let (available, required) = (found.len() as f64, count as f64);
        return not_enough(req, available, required);
    }
    Ok(found.into_iter().take(count).map(|r| r.name).collect())
}

#[derive(Debug, Clone, Copy, Default)]
struct BatchState {
    qty: f64,
    value: f64,
    last_rate: f64,
}

/// Entri Stock Ledger yang sedang dinilai.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Posting<'a> {
    pub(crate) bundle: &'a str,
    pub(crate) item_code: &'a str,
    pub(crate) warehouse: &'a str,
    pub(crate) actual_qty: f64,
    pub(crate) incoming_rate: f64,
    pub(crate) current_rate: f64,
    pub(crate) voucher_type: &'a str,
    pub(crate) voucher_no: &'a str,
    pub(crate) voucher_detail_no: &'a str,
}

/// Saldo per batch dan nomor seri satu (item, gudang), dibawa mengikuti urutan Stock Ledger.
#[derive(Debug, Default)]
pub(crate) struct Running {
    batches: HashMap<String, BatchState>,
    serial_rates: HashMap<String, f64>,
    serials: HashSet<String>,
}

impl Running {
    /// Ikutkan entri bundle yang sudah bernilai.
    pub(crate) fn prime(&mut self, entries: &[Row]) {
        for entry in entries {
            let qty = number(entry, "qty");
            self.apply(
                text(entry, "serial_no"),
                text(entry, "batch_no"),
                qty,
                number(entry, "incoming_rate"),
                number(entry, "stock_value_difference"),
            );
        }
    }

    fn apply(&mut self, serial_no: &str, batch_no: &str, qty: f64, rate: f64, value: f64) {
        if !batch_no.is_empty() {
            let state = self.batches.entry(batch_no.to_string()).or_default();
            state.qty += qty;
            state.value += value;
            if qty != 0.0 {
                state.last_rate = (value / qty).abs();
            }
        }
        if !serial_no.is_empty() {
            if qty > 0.0 {
                self.serial_rates.insert(serial_no.to_string(), rate);
                self.serials.insert(serial_no.to_string());
            } else {
                self.serials.remove(serial_no);
            }
        }
    }

    /// Nilai entri bundle satu Stock Ledger Entry, simpan ke bundle, dan kembalikan perubahan nilai stoknya.
    pub(crate) fn value(&mut self, ctx: &mut Ctx<'_>, posting: &Posting<'_>) -> Result<f64> {
        let outward = posting.actual_qty < 0.0;
        let item = item_row(ctx, posting.item_code)?;
        let by_serial = item
            .get("use_serial_no_wise_valuation")
            .is_none_or(|v| cint(v, 1) != 0);
        let negative_batches = setting_on(ctx, "allow_negative_stock_for_batch", false)?;
        let transfer = if !outward && posting.voucher_type == "Stock Entry" {
            transfer_rates(ctx, posting)?
        } else {
            HashMap::new()
        };
        let (mut total_qty, mut total_amount) = (0.0, 0.0);
        for entry in entries_of(ctx, posting.bundle)? {
            let serial_no = text(&entry, "serial_no").to_string();
            let batch_no = text(&entry, "batch_no").to_string();
            let qty = number(&entry, "qty");
            let batch = if batch_no.is_empty() {
                Row::new()
            } else {
                record(ctx, Batch::DOCTYPE, &batch_no)?
            };
            let state = self.batches.get(&batch_no).copied().unwrap_or_default();
            if outward {
                if !serial_no.is_empty() && !self.serials.contains(&serial_no) {
                    return Err(Error::validation_kind(
                        "SerialNoWarehouseError",
                        format!(
                            "Serial No {serial_no} does not belong to Warehouse {}",
                            posting.warehouse
                        ),
                    ));
                }
                let short = !batch_no.is_empty() && state.qty + qty < -1e-6;
                if short && !negative_batches && !flag(&batch, "allow_negative_stock_for_batch") {
                    return Err(Error::validation_kind(
                        "BatchNegativeStockError",
                        format!(
                            "The batch {} has negative stock in the warehouse {}",
                            text(&batch, "batch_id"),
                            posting.warehouse
                        ),
                    ));
                }
            }
            let rate = if !outward {
                transfer
                    .get(&(serial_no.clone(), batch_no.clone()))
                    .copied()
                    .unwrap_or(posting.incoming_rate)
            } else if !serial_no.is_empty() {
                let own = self.serial_rates.get(&serial_no).copied().filter(|_| by_serial);
                own.unwrap_or(posting.current_rate)
            } else if flag(&batch, "use_batchwise_valuation") {
                if state.qty.abs() > 1e-9 {
                    state.value / state.qty
                } else {
                    state.last_rate
                }
            } else {
                posting.current_rate
            };
            let amount = qty * rate;
            self.apply(&serial_no, &batch_no, qty, rate, amount);
            store::set_value(
                ctx.store,
                ENTRY,
                text(&entry, "name"),
                &[
                    ("incoming_rate", json(rate)),
                    ("stock_value_difference", json(amount)),
                ],
            )?;
            total_qty += qty;
            total_amount += amount;
        }
        let average = if total_qty == 0.0 {
            0.0
        } else {
            (total_amount / total_qty).abs()
        };
        store::set_value(
            ctx.store,
            SerialAndBatchBundle::DOCTYPE,
            posting.bundle,
            &[
                ("total_qty", json(total_qty)),
                ("total_amount", json(total_amount)),
                ("avg_rate", json(average)),
            ],
        )?;
        Ok(total_amount)
    }
}

/// Rate per (nomor seri, batch) dari kaki keluar baris transfer yang sama (`get_transfer_rates`).
fn transfer_rates(ctx: &mut Ctx<'_>, posting: &Posting<'_>) -> Result<HashMap<(String, String), f64>> {
    let filters = [
        ("voucher_type", Value::from(posting.voucher_type)),
        ("voucher_no", Value::from(posting.voucher_no)),
        ("voucher_detail_no", Value::from(posting.voucher_detail_no)),
        ("item_code", Value::from(posting.item_code)),
        ("type_of_transaction", Value::from("Outward")),
        ("is_cancelled", Value::from(0)),
    ];
    Ok(ctx
        .store
        .find(ENTRY, &filters)?
        .iter()
        .map(|e| {
            (
                (text(e, "serial_no").to_string(), text(e, "batch_no").to_string()),
                number(e, "incoming_rate"),
            )
        })
        .collect())
}

/// Batalkan bundle (dan entrinya) milik Stock Ledger Entry yang dibatalkan.
pub(crate) fn cancel(ctx: &mut Ctx<'_>, bundle: &str) -> Result<()> {
    check_future_entries(ctx, bundle, true)?;
    store::set_value(
        ctx.store,
        SerialAndBatchBundle::DOCTYPE,
        bundle,
        &[("is_cancelled", Value::from(1))],
    )?;
    for entry in entries_of(ctx, bundle)? {
        store::set_value(
            ctx.store,
            ENTRY,
            text(&entry, "name"),
            &[("is_cancelled", Value::from(1))],
        )?;
    }
    Ok(())
}

/// Pergerakan Stock Ledger yang mengubah posisi nomor seri.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Movement<'a> {
    pub(crate) bundle: &'a str,
    pub(crate) item_code: &'a str,
    pub(crate) warehouse: &'a str,
    pub(crate) company: &'a str,
    pub(crate) actual_qty: f64,
    pub(crate) voucher_type: &'a str,
    pub(crate) voucher_no: &'a str,
    pub(crate) posting_date: &'a str,
    pub(crate) cancelled: bool,
}

/// `get_serial_no_status`.
fn serial_status(ctx: &mut Ctx<'_>, movement: &Movement<'_>) -> Result<&'static str> {
    if movement.actual_qty > 0.0 {
        return Ok("Active");
    }
    let purpose = if movement.voucher_type == "Stock Entry" && ctx.registry.has("Stock Entry") {
        let row = store::get(ctx.store, "Stock Entry", movement.voucher_no)?.unwrap_or_default();
        text(&row, "purpose").to_string()
    } else {
        String::new()
    };
    let received = matches!(movement.voucher_type, "Purchase Invoice" | "Purchase Receipt");
    let mut status = "Inactive";
    if !received {
        status = "Delivered";
        if matches!(
            purpose.as_str(),
            "Manufacture" | "Material Issue" | "Repack" | "Material Consumption for Manufacture"
        ) {
            status = "Consumed";
        }
        if movement.cancelled && (movement.voucher_type == "Stock Reconciliation" || status == "Consumed") {
            status = "Inactive";
        }
    }
    if matches!(purpose.as_str(), "Disassemble" | "Material Receipt") {
        status = "Inactive";
    }
    Ok(status)
}

/// `update_serial_no_status` dan `update_batch_qty` setelah satu Stock Ledger Entry.
pub(crate) fn update_masters(ctx: &mut Ctx<'_>, movement: &Movement<'_>) -> Result<()> {
    let entries = entries_of(ctx, movement.bundle)?;
    let inward = movement.actual_qty > 0.0;
    let status = serial_status(ctx, movement)?;
    let item = item_row(ctx, movement.item_code)?;
    let warranty = item.get("warranty_period").map_or(0, |v| cint(v, 0));
    let customer = if !inward
        && matches!(movement.voucher_type, "Sales Invoice" | "Delivery Note")
        && ctx.registry.has(movement.voucher_type)
    {
        let row = store::get(ctx.store, movement.voucher_type, movement.voucher_no)?.unwrap_or_default();
        text(&row, "customer").to_string()
    } else {
        String::new()
    };
    let mut batches: Vec<String> = Vec::new();
    for entry in &entries {
        let batch_no = text(entry, "batch_no");
        if !batch_no.is_empty() && !batches.iter().any(|b| b == batch_no) {
            batches.push(batch_no.to_string());
        }
        let serial_no = text(entry, "serial_no");
        if serial_no.is_empty() {
            continue;
        }
        let row = record(ctx, SerialNo::DOCTYPE, serial_no)?;
        if inward && !movement.cancelled && !text(&row, "warehouse").is_empty() {
            return Err(Error::validation_kind(
                "SerialNoDuplicateError",
                format!(
                    "Serial No {} is already present in Warehouse {}",
                    text(&row, "serial_no"),
                    text(&row, "warehouse")
                ),
            ));
        }
        // pembatalan penerimaan: nomor seri yang dibuat voucher ini tidak aktif lagi
        let status = if !inward && movement.cancelled && text(&row, "reference_name") == movement.voucher_no {
            "Inactive"
        } else {
            status
        };
        let mut values = vec![
            (
                "warehouse",
                if inward {
                    Value::from(movement.warehouse)
                } else {
                    Value::Null
                },
            ),
            ("status", Value::from(status)),
            ("company", Value::from(movement.company)),
            (
                "customer",
                if customer.is_empty() {
                    Value::Null
                } else {
                    Value::from(customer.as_str())
                },
            ),
        ];
        if status == "Delivered" && warranty > 0 {
            let expiry = NaiveDate::parse_from_str(movement.posting_date, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.checked_add_days(Days::new(warranty.unsigned_abs())));
            if let Some(expiry) = expiry {
                values.push((
                    "warranty_expiry_date",
                    Value::from(expiry.format("%Y-%m-%d").to_string()),
                ));
                values.push(("warranty_period", Value::from(warranty)));
            }
        } else if status != "Delivered" {
            values.push(("warranty_expiry_date", Value::Null));
            values.push(("warranty_period", Value::from(0)));
        }
        store::set_value(ctx.store, SerialNo::DOCTYPE, serial_no, &values)?;
    }
    for batch in batches {
        let filters = [
            ("batch_no", Value::from(batch.as_str())),
            ("is_cancelled", Value::from(0)),
            ("docstatus", Value::from(1)),
        ];
        let qty: f64 = ctx
            .store
            .find(ENTRY, &filters)?
            .iter()
            .map(|e| number(e, "qty"))
            .sum();
        store::set_value(ctx.store, Batch::DOCTYPE, &batch, &[("batch_qty", json(qty))])?;
    }
    Ok(())
}
