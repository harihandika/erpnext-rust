//! Endpoint whitelist modul Stock (STK-09): `stock/utils.py`, Warehouse, Batch, Serial No, Item, dashboard,
//! dan pencarian kecil.
//!
//! Nama method sama dengan ERPNext, sehingga klien lama tetap bisa memanggilnya.

use std::collections::{BTreeMap, HashMap, HashSet};

use frappe_core::meta::chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::num::cint;
use frappe_core::permissions::{self, Perm};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Registry, Result, document, nestedset, single};

use erp_stock_core::Warehouse;
use erp_stock_core::bundle::{available_batches, available_serials, entries_of};
use erp_stock_core::ledger::{self, Before, balance_at, fallback_rate, posting_datetime, valuation_method};
use erp_stock_core::utils::child_warehouses;

use crate::reports::{allowed_companies, flag, json_number, number, text};

fn value(row: &Row, key: &str) -> Value {
    row.get(key).cloned().unwrap_or(Value::Null)
}

fn denied<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::PermissionDenied(message.into()))
}

/// `frappe.has_permission(doctype, ptype, throw=True)`.
fn require(ctx: &mut Ctx<'_>, doctype: &str, ptype: Perm) -> Result<()> {
    if permissions::has_permission(ctx, doctype, ptype, None)? {
        Ok(())
    } else {
        denied(format!("No permission for {doctype}"))
    }
}

/// `require_permission(doctype, name)`: hak pada dokumen itu (bila namanya diisi).
fn require_document(ctx: &mut Ctx<'_>, doctype: &str, name: &str, ptype: Perm) -> Result<()> {
    if name.is_empty() {
        return Ok(());
    }
    let row = store::get(ctx.store, doctype, name)?;
    if row.is_some() && permissions::has_permission(ctx, doctype, ptype, row.as_ref())? {
        Ok(())
    } else {
        denied(format!("No permission for {doctype} {name}"))
    }
}

/// `check_warehouse_company`: Company gudang harus termasuk yang diizinkan User Permission.
pub(crate) fn check_warehouse_company(ctx: &mut Ctx<'_>, warehouse: &str) -> Result<()> {
    if warehouse.is_empty() {
        return Ok(());
    }
    let company = store::get(ctx.store, "Warehouse", warehouse)?
        .map(|w| text(&w, "company").to_string())
        .unwrap_or_default();
    check_company(ctx, &company)
}

pub(crate) fn check_company(ctx: &mut Ctx<'_>, company: &str) -> Result<()> {
    if company.is_empty() {
        return Ok(());
    }
    match allowed_companies(ctx, "Item")? {
        Some(allowed) if !allowed.iter().any(|c| c == company) => {
            denied(format!("Not permitted for {company}"))
        }
        _ => Ok(()),
    }
}

/// Argumen yang boleh berupa objek JSON atau teksnya (`frappe.parse_json`).
fn parsed(value: &Value) -> Value {
    match value {
        Value::String(text) => serde_json::from_str(text).unwrap_or_else(|_| value.clone()),
        other => other.clone(),
    }
}

fn at(ctx: &Ctx<'_>, date: Option<&str>, time: Option<&str>) -> Result<NaiveDateTime> {
    let now = ctx.now();
    let date = match date.filter(|d| !d.is_empty()) {
        Some(d) => NaiveDate::parse_from_str(d, "%Y-%m-%d")
            .map_err(|_| Error::validation(format!("Invalid date {d}")))?,
        None => now.date(),
    };
    let time = match time.filter(|t| !t.is_empty()) {
        Some(t) => NaiveTime::parse_from_str(t, "%H:%M:%S%.f")
            .map_err(|_| Error::validation(format!("Invalid time {t}")))?,
        None => now.time(),
    };
    Ok(posting_datetime(date, Some(time)))
}

/// Argumen `get_stock_balance`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct BalanceArgs {
    item_code: String,
    #[serde(default)]
    warehouse: String,
    #[serde(default)]
    posting_date: Option<String>,
    #[serde(default)]
    posting_time: Option<String>,
    #[serde(default)]
    with_valuation_rate: Value,
    #[serde(default)]
    with_serial_no: Value,
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        other => cint(other, 0) != 0,
    }
}

/// `stock.utils.get_stock_balance`: qty, atau `[qty, rate]`, atau `[qty, rate, serial_nos]`.
pub fn get_stock_balance(ctx: &mut Ctx<'_>, args: BalanceArgs) -> Result<Value> {
    require(ctx, "Item", Perm::Read)?;
    require_document(ctx, "Item", &args.item_code, Perm::Read)?;
    require_document(ctx, "Warehouse", &args.warehouse, Perm::Read)?;
    check_warehouse_company(ctx, &args.warehouse)?;
    let when = at(ctx, args.posting_date.as_deref(), args.posting_time.as_deref())?;
    let balance = balance_at(ctx, &args.item_code, &args.warehouse, when)?;
    if !truthy(&args.with_valuation_rate) {
        return Ok(json!(balance.qty));
    }
    if !truthy(&args.with_serial_no) {
        return Ok(json!([balance.qty, balance.rate]));
    }
    let serials: Vec<String> = available_serials(ctx, &args.item_code, &args.warehouse)?
        .into_iter()
        .map(|s| s.serial_no)
        .collect();
    Ok(json!([balance.qty, balance.rate, serials.join("\n")]))
}

/// Argumen `item_code` dan `warehouse`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct ItemWarehouse {
    item_code: String,
    #[serde(default)]
    warehouse: String,
}

/// `stock.utils.get_latest_stock_qty`: jumlah `actual_qty` Bin (gudang grup ikut anaknya).
pub fn get_latest_stock_qty(ctx: &mut Ctx<'_>, args: ItemWarehouse) -> Result<Value> {
    require(ctx, "Item", Perm::Read)?;
    check_warehouse_company(ctx, &args.warehouse)?;
    require_document(ctx, "Warehouse", &args.warehouse, Perm::Read)?;
    let warehouses = if args.warehouse.is_empty() {
        None
    } else {
        Some(child_warehouses(ctx, &args.warehouse)?)
    };
    let quantities: Vec<Decimal> = ctx
        .store
        .find("Bin", &[("item_code", Value::from(args.item_code.as_str()))])?
        .iter()
        .filter(|b| {
            warehouses
                .as_ref()
                .is_none_or(|w| w.iter().any(|n| n == text(b, "warehouse")))
        })
        .map(|b| number(b, "actual_qty"))
        .collect();
    Ok(if quantities.is_empty() {
        Value::Null
    } else {
        json_number(quantities.iter().sum())
    })
}

/// Argumen `get_incoming_rate`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct IncomingArgs {
    pub(crate) args: Value,
}

/// `stock.utils.get_incoming_rate` untuk barang tanpa serial/batch bundle: rate antrean (FIFO/LIFO) atau rate
/// saldo (Moving Average), lalu rate cadangan.
///
/// Belum: rate serial/batch bundle dan Standard Cost.
pub fn get_incoming_rate(ctx: &mut Ctx<'_>, args: IncomingArgs) -> Result<f64> {
    let args = parsed(&args.args);
    require(ctx, "Item", Perm::Select)?;
    let get = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let (item, warehouse, company) = (get("item_code"), get("warehouse"), get("company"));
    check_warehouse_company(ctx, &warehouse)?;
    check_company(ctx, &company)?;
    let date = get("posting_date");
    let time = get("posting_time");
    let when = at(ctx, Some(&date), Some(&time))?;
    let qty = args.get("qty").map_or(Decimal::ZERO, frappe_core::num::flt);
    let qty: f64 = qty.to_string().parse().unwrap_or(0.0);
    let balance = balance_at(ctx, &item, &warehouse, when)?;
    let method = valuation_method(ctx, &item, &company)?;
    let empty = balance.queue.is_empty() && balance.qty == 0.0 && balance.rate == 0.0;
    let queued = method != erp_stock_core::balance::ValuationMethod::MovingAverage;
    if empty || (queued && balance.queue.is_empty()) {
        let voucher = (get("voucher_type"), get("voucher_no"));
        let allow_zero = args.get("allow_zero_valuation").is_some_and(truthy);
        // tanpa tanggal posting, Python tidak membatasi waktu entri yang dipakai
        let creation = get("creation");
        let before = (!date.is_empty()).then(|| Before::new(when, Some(&creation)));
        return fallback_rate(
            ctx,
            &item,
            &warehouse,
            (voucher.0.as_str(), voucher.1.as_str()),
            &company,
            allow_zero,
            before.as_ref(),
        );
    }
    ledger::outgoing_rate(ctx, &item, &warehouse, &company, when, qty)
}

/// Argumen `scan_barcode`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct ScanArgs {
    search_value: String,
    #[serde(default)]
    item_code: Option<String>,
}

/// `stock.utils.scan_barcode`: barcode Item, Serial No, Batch, atau nama gudang.
///
/// Belum: `default_warehouse` dari konteks dokumen.
pub fn scan_barcode(ctx: &mut Ctx<'_>, args: ScanArgs) -> Result<Value> {
    require(ctx, "Item", Perm::Select)?;
    let search = args.search_value.as_str();
    let only = args.item_code.as_deref().filter(|c| !c.is_empty());
    let mut candidates: Vec<Row> = Vec::new();
    let mut add = |kind: &str, pairs: Vec<(&str, Value)>| {
        let mut out: Row = pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        if only.is_none_or(|c| c == text(&out, "item_code")) {
            out.insert("record_type".to_string(), kind.into());
            candidates.push(out);
        }
    };
    let filters = [("barcode", Value::from(search))];
    if let Some(found) = ctx.store.find("Item Barcode", &filters)?.first() {
        add(
            "Item Barcode",
            vec![
                ("barcode", value(found, "barcode")),
                ("item_code", value(found, "parent")),
                ("uom", value(found, "uom")),
            ],
        );
    }
    for serial in ctx.store.find("Serial No", &[])? {
        if text(&serial, "serial_no") == search || text(&serial, "name") == search {
            add(
                "Serial No",
                vec![
                    ("serial_no_id", value(&serial, "name")),
                    ("serial_no", value(&serial, "serial_no")),
                    ("item_code", value(&serial, "item_code")),
                    ("batch_no", value(&serial, "batch_no")),
                ],
            );
        }
    }
    for batch in ctx.store.find("Batch", &[])? {
        if text(&batch, "batch_id") == search || text(&batch, "name") == search {
            add(
                "Batch",
                vec![
                    ("batch_no", value(&batch, "name")),
                    ("batch_id", value(&batch, "batch_id")),
                    ("item_code", value(&batch, "item")),
                ],
            );
        }
    }
    let readable: Vec<String> = permissions::get_list(ctx, "Item", &[])?
        .iter()
        .map(|i| text(i, "name").to_string())
        .collect();
    candidates.retain(|c| readable.iter().any(|n| n == text(c, "item_code")));
    for candidate in &mut candidates {
        if let Some(item) = store::get(ctx.store, "Item", text(candidate, "item_code"))? {
            candidate.insert("has_batch_no".to_string(), value(&item, "has_batch_no"));
            candidate.insert("has_serial_no".to_string(), value(&item, "has_serial_no"));
        }
    }
    if candidates.len() > 1 {
        return Ok(json!({ "candidates": candidates }));
    }
    if let Some(candidate) = candidates.pop() {
        if text(&candidate, "record_type") == "Batch" && flag(&candidate, "has_serial_no") {
            return Err(Error::validation(format!(
                "Batch No {} is linked with Item {} which has serial no. Please scan serial no instead.",
                text(&candidate, "batch_id"),
                text(&candidate, "item_code")
            )));
        }
        return Ok(Value::Object(candidate));
    }
    Ok(match store::get(ctx.store, "Warehouse", search)? {
        Some(w) if !flag(&w, "disabled") => json!({ "warehouse": text(&w, "name") }),
        _ => json!({}),
    })
}

/// Argumen `get_children` pohon gudang.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct ChildrenArgs {
    #[serde(default)]
    parent: Option<String>,
    #[serde(default)]
    company: Option<String>,
    #[serde(default)]
    is_root: Value,
    #[serde(default)]
    include_disabled: Value,
}

/// `warehouse.get_children`: anak langsung sebuah simpul pohon gudang.
pub fn get_children(ctx: &mut Ctx<'_>, args: ChildrenArgs) -> Result<Vec<Value>> {
    let parent = if truthy(&args.is_root) {
        String::new()
    } else {
        args.parent.unwrap_or_default()
    };
    let company = args.company.unwrap_or_default();
    let disabled = truthy(&parsed(&args.include_disabled));
    let mut rows = permissions::get_list(ctx, "Warehouse", &[])?;
    rows.retain(|w| {
        text(w, "parent_warehouse") == parent
            && (text(w, "company").is_empty() || text(w, "company") == company)
            && (disabled || !flag(w, "disabled"))
    });
    rows.sort_by(|a, b| text(a, "name").cmp(text(b, "name")));
    Ok(rows
        .iter()
        .map(|w| json!({"value": text(w, "name"), "expandable": i32::from(flag(w, "is_group"))}))
        .collect())
}

/// Argumen berupa nama dokumen (`docname`).
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct DocName {
    docname: String,
}

/// `warehouse.convert_to_group_or_ledger`.
pub fn convert_to_group_or_ledger(ctx: &mut Ctx<'_>, args: DocName) -> Result<i64> {
    require_document(ctx, "Warehouse", &args.docname, Perm::Write)?;
    let mut warehouse: Warehouse = document::get(ctx, &args.docname)?;
    let used = !ctx
        .store
        .find(
            "Stock Ledger Entry",
            &[("warehouse", Value::from(args.docname.as_str()))],
        )?
        .is_empty();
    if warehouse.is_group {
        let parent = [("parent_warehouse", Value::from(args.docname.as_str()))];
        if !ctx.store.find("Warehouse", &parent)?.is_empty() {
            return Err(Error::validation(
                "Warehouses with child nodes cannot be converted to ledger",
            ));
        }
        if used {
            return Err(Error::validation(
                "Warehouses with existing transaction can not be converted to ledger.",
            ));
        }
    } else if used {
        return Err(Error::validation(
            "Warehouses with existing transaction can not be converted to group.",
        ));
    }
    warehouse.is_group = !warehouse.is_group;
    document::save(ctx, &mut warehouse)?;
    Ok(1)
}

/// Argumen pencarian Link (`txt`, `start`, `page_len`, `filters`).
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct SearchArgs {
    #[serde(default)]
    txt: String,
    #[serde(default)]
    start: Value,
    #[serde(default)]
    page_len: Value,
    #[serde(default)]
    filters: Value,
}

impl SearchArgs {
    fn filter(&self, key: &str) -> String {
        parsed(&self.filters)
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    }

    fn page<T>(&self, items: Vec<T>) -> Vec<T> {
        let start = usize::try_from(cint(&self.start, 0)).unwrap_or(0);
        let length = usize::try_from(cint(&self.page_len, 20)).unwrap_or(20);
        items.into_iter().skip(start).take(length).collect()
    }

    /// `like %txt%` tanpa beda huruf besar/kecil.
    fn matches(&self, value: &str) -> bool {
        value.to_lowercase().contains(&self.txt.to_lowercase())
    }
}

/// `warehouse.get_warehouses_for_reorder`: gudang grup atau gudang pada filter.
pub fn get_warehouses_for_reorder(ctx: &mut Ctx<'_>, args: SearchArgs) -> Result<Vec<[String; 1]>> {
    require(ctx, "Warehouse", Perm::Read)?;
    let wanted = args.filter("warehouse");
    if !wanted.is_empty() && store::get(ctx.store, "Warehouse", &wanted)?.is_none() {
        return Err(Error::validation(format!("Warehouse {wanted} does not exist")));
    }
    let mut names: Vec<String> = permissions::get_list(ctx, "Warehouse", &[])?
        .iter()
        .filter(|w| !flag(w, "disabled") && (flag(w, "is_group") || text(w, "name") == wanted))
        .map(|w| text(w, "name").to_string())
        .collect();
    names.sort();
    Ok(names.into_iter().map(|n| [n]).collect())
}

/// Argumen `get_batch_qty`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct BatchQtyArgs {
    #[serde(default)]
    batch_no: Option<String>,
    #[serde(default)]
    warehouse: Option<String>,
    #[serde(default)]
    item_code: Option<String>,
}

/// Saldo qty per `(batch, gudang)` dari Serial and Batch Entry dan `batch_no` lama di Stock Ledger Entry.
fn batch_balances(
    ctx: &mut Ctx<'_>,
    item_code: Option<&str>,
    warehouse: Option<&str>,
    batch_no: Option<&str>,
) -> Result<BTreeMap<(String, String), Decimal>> {
    let mut out: BTreeMap<(String, String), Decimal> = BTreeMap::new();
    let entry_filters = [("is_cancelled", Value::from(0)), ("docstatus", Value::from(1))];
    let bundled = ctx.store.find("Serial and Batch Entry", &entry_filters)?;
    let ledger = ctx
        .store
        .find("Stock Ledger Entry", &[("is_cancelled", Value::from(0))])?;
    for (rows, qty_field) in [(&bundled, "qty"), (&ledger, "actual_qty")] {
        for row in rows {
            let batch = text(row, "batch_no");
            if batch.is_empty()
                || batch_no.is_some_and(|b| b != batch)
                || warehouse.is_some_and(|w| w != text(row, "warehouse"))
                || item_code.is_some_and(|i| i != text(row, "item_code"))
            {
                continue;
            }
            *out.entry((batch.to_string(), text(row, "warehouse").to_string()))
                .or_default() += number(row, qty_field);
        }
    }
    Ok(out)
}

fn non_empty(value: Option<&String>) -> Option<&str> {
    value.map(String::as_str).filter(|v| !v.is_empty())
}

/// `batch.get_batch_qty`: angka bila batch dan gudang diisi, selain itu daftar `{batch_no, warehouse, qty}`
/// yang bersisa.
pub fn get_batch_qty(ctx: &mut Ctx<'_>, args: BatchQtyArgs) -> Result<Value> {
    require(ctx, "Batch", Perm::Select)?;
    let warehouse = non_empty(args.warehouse.as_ref());
    let batch = non_empty(args.batch_no.as_ref());
    if let Some(warehouse) = warehouse {
        require_document(ctx, "Warehouse", warehouse, Perm::Read)?;
    }
    let balances = batch_balances(ctx, non_empty(args.item_code.as_ref()), warehouse, batch)?;
    if batch.is_some() && warehouse.is_some() {
        return Ok(json_number(balances.values().sum()));
    }
    let readable: Vec<String> = permissions::get_list(ctx, "Warehouse", &[])?
        .iter()
        .map(|w| text(w, "name").to_string())
        .collect();
    Ok(Value::Array(
        balances
            .into_iter()
            .filter(|((_, w), qty)| !qty.is_zero() && (warehouse.is_some() || readable.contains(w)))
            .map(|((batch, warehouse), qty)| {
                json!({"batch_no": batch, "warehouse": warehouse, "qty": json_number(qty)})
            })
            .collect(),
    ))
}

/// `batch.get_batches_by_oldest`: batch bersisa beserta tanggal kedaluwarsa, yang tanpa tanggal paling akhir.
pub fn get_batches_by_oldest(ctx: &mut Ctx<'_>, args: ItemWarehouse) -> Result<Vec<Value>> {
    require(ctx, "Batch", Perm::Select)?;
    let now = ctx.now();
    let available = available_batches(ctx, &args.item_code, &args.warehouse, now)?;
    let mut out: Vec<(String, Value)> = Vec::new();
    for (batch, qty) in available {
        let expiry = store::get(ctx.store, "Batch", &batch)?
            .map(|b| text(&b, "expiry_date").to_string())
            .unwrap_or_default();
        let entry = json!({"batch_no": batch, "warehouse": args.warehouse, "qty": qty});
        let shown = if expiry.is_empty() {
            Value::Null
        } else {
            json!(expiry)
        };
        out.push((expiry, json!([entry, shown])));
    }
    out.sort_by(|a, b| (a.0.is_empty(), &a.0).cmp(&(b.0.is_empty(), &b.0)));
    Ok(out.into_iter().map(|(_, v)| v).collect())
}

/// Argumen berupa nama dokumen (`name`).
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct Named {
    name: String,
}

/// `Batch.recalculate_batch_qty`: menghitung ulang `batch_qty` dari ledger. Mengembalikan qty-nya.
pub fn recalculate_batch_qty(ctx: &mut Ctx<'_>, args: Named) -> Result<Value> {
    require_document(ctx, "Batch", &args.name, Perm::Write)?;
    let qty: Decimal = batch_balances(ctx, None, None, Some(&args.name))?.values().sum();
    let value = json_number(qty);
    store::set_value(ctx.store, "Batch", &args.name, &[("batch_qty", value.clone())])?;
    Ok(value)
}

/// Argumen `auto_fetch_serial_number`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct FetchArgs {
    #[serde(default)]
    qty: Value,
    item_code: String,
    warehouse: String,
    #[serde(default)]
    batch_nos: Value,
    #[serde(default)]
    posting_date: Option<String>,
    #[serde(default)]
    exclude_sr_nos: Value,
    #[serde(default)]
    as_numbers: Value,
}

fn strings(value: &Value) -> Vec<String> {
    match parsed(value) {
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        Value::String(s) if !s.is_empty() => vec![s],
        _ => Vec::new(),
    }
}

/// `serial_no.auto_fetch_serial_number`: nomor seri di gudang, yang tertua dahulu.
pub fn auto_fetch_serial_number(ctx: &mut Ctx<'_>, args: FetchArgs) -> Result<Vec<String>> {
    require_document(ctx, "Item", &args.item_code, Perm::Select)?;
    require_document(ctx, "Warehouse", &args.warehouse, Perm::Select)?;
    let excluded = strings(&args.exclude_sr_nos);
    let batches = strings(&args.batch_nos);
    let expiry_from = args.posting_date.unwrap_or_default();
    let count = usize::try_from(cint(&args.qty, 0)).unwrap_or(0).max(1);
    let mut picked = Vec::new();
    for serial in available_serials(ctx, &args.item_code, &args.warehouse)? {
        if picked.len() == count {
            break;
        }
        if excluded
            .iter()
            .any(|e| *e == serial.name || *e == serial.serial_no)
            || (!batches.is_empty() && !batches.contains(&serial.batch_no))
        {
            continue;
        }
        if !expiry_from.is_empty() && !serial.batch_no.is_empty() {
            let expiry = store::get(ctx.store, "Batch", &serial.batch_no)?
                .map(|b| text(&b, "expiry_date").to_string())
                .unwrap_or_default();
            if !expiry.is_empty() && expiry < expiry_from {
                continue;
            }
        }
        picked.push(serial);
    }
    picked.sort_by(|a, b| a.serial_no.cmp(&b.serial_no));
    let numbers = truthy(&args.as_numbers);
    Ok(picked
        .into_iter()
        .map(|s| if numbers { s.serial_no } else { s.name })
        .collect())
}

/// Tanpa argumen.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct NoArgs {}

/// `stock_settings.get_enable_stock_uom_editing`.
pub fn get_enable_stock_uom_editing(ctx: &mut Ctx<'_>, _args: NoArgs) -> Result<Row> {
    let mut out = Row::new();
    for field in [
        "allow_to_edit_stock_uom_qty_for_sales",
        "allow_to_edit_stock_uom_qty_for_purchase",
        "allow_to_edit_stock_uom_qty_for_stock_entry",
    ] {
        out.insert(
            field.to_string(),
            single::get_value(ctx, "Stock Settings", field)?,
        );
    }
    Ok(out)
}

/// `item_alternative.get_alternative_items`: item pengganti (dua arah bila `two_way`).
pub fn get_alternative_items(ctx: &mut Ctx<'_>, args: SearchArgs) -> Result<Vec<[String; 1]>> {
    let item = args.filter("item_code");
    require_document(ctx, "Item", &item, Perm::Read)?;
    let code = Value::from(item.as_str());
    let mut names: Vec<String> = Vec::new();
    let mut add = |name: &str| {
        if args.matches(name) && !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    };
    for row in ctx
        .store
        .find("Item Alternative", &[("item_code", code.clone())])?
    {
        add(text(&row, "alternative_item_code"));
    }
    let reverse = [("alternative_item_code", code), ("two_way", Value::from(1))];
    for row in ctx.store.find("Item Alternative", &reverse)? {
        add(text(&row, "item_code"));
    }
    Ok(args.page(names).into_iter().map(|n| [n]).collect())
}

/// Argumen `get_item_manufacturer_part_no`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct ManufacturerArgs {
    item_code: String,
    manufacturer: String,
}

/// `item_manufacturer.get_item_manufacturer_part_no`.
pub fn get_item_manufacturer_part_no(ctx: &mut Ctx<'_>, args: ManufacturerArgs) -> Result<Value> {
    require_document(ctx, "Item", &args.item_code, Perm::Read)?;
    let filters = [
        ("item_code", Value::from(args.item_code.as_str())),
        ("manufacturer", Value::from(args.manufacturer.as_str())),
    ];
    Ok(ctx
        .store
        .find("Item Manufacturer", &filters)?
        .first()
        .map_or(Value::Null, |r| value(r, "manufacturer_part_no")))
}

/// Argumen `get_item_attribute`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct AttributeArgs {
    parent: String,
    #[serde(default)]
    attribute_value: String,
}

/// `item.get_item_attribute`: nilai atribut yang mengandung `attribute_value`.
pub fn get_item_attribute(ctx: &mut Ctx<'_>, args: AttributeArgs) -> Result<Vec<Value>> {
    require(ctx, "Item", Perm::Read)?;
    let wanted = args.attribute_value.to_lowercase();
    let filters = [("parent", Value::from(args.parent.as_str()))];
    Ok(ctx
        .store
        .find("Item Attribute Value", &filters)?
        .iter()
        .filter(|r| text(r, "attribute_value").to_lowercase().contains(&wanted))
        .map(|r| json!({"attribute_value": text(r, "attribute_value")}))
        .collect())
}

/// Argumen `get_uom_conv_factor`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct UomArgs {
    #[serde(default)]
    uom: String,
    #[serde(default)]
    stock_uom: String,
}

/// `item.get_uom_conv_factor`: faktor dari UOM Conversion Factor (langsung, kebalikan, atau lewat UOM
/// perantara).
pub fn get_uom_conv_factor(ctx: &mut Ctx<'_>, args: UomArgs) -> Result<Value> {
    let factor = erp_stock_core::item::uom_conversion_factor(ctx, &args.uom, &args.stock_uom)?;
    Ok(factor.map_or(Value::Null, json_number))
}

/// Argumen berupa `item_code`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct ItemArgs {
    item_code: String,
}

const ITEM_PRICES_LIMIT: usize = 20;

/// `item.get_item_prices`: Item Price yang belum kedaluwarsa, urut Price List.
pub fn get_item_prices(ctx: &mut Ctx<'_>, args: ItemArgs) -> Result<Value> {
    require(ctx, "Item Price", Perm::Read)?;
    let today = ctx.now().date().format("%Y-%m-%d").to_string();
    let filters = [("item_code", Value::from(args.item_code.as_str()))];
    let mut prices = permissions::get_list(ctx, "Item Price", &filters)?;
    prices.retain(|p| {
        let upto = text(p, "valid_upto");
        cint(p.get("docstatus").unwrap_or(&Value::Null), 0) != 2
            && (upto.is_empty() || upto >= today.as_str())
    });
    prices.sort_by(|a, b| text(a, "price_list").cmp(text(b, "price_list")));
    let more = prices.len() > ITEM_PRICES_LIMIT;
    let shown: Vec<Row> = prices
        .iter()
        .take(ITEM_PRICES_LIMIT)
        .map(|p| {
            [
                "name",
                "price_list",
                "price_list_rate",
                "currency",
                "uom",
                "customer",
                "supplier",
                "buying",
                "selling",
                "valid_upto",
            ]
            .iter()
            .map(|k| ((*k).to_string(), value(p, k)))
            .collect()
        })
        .collect();
    Ok(json!({"prices": shown, "has_more": more}))
}

/// Argumen berupa `rule` Putaway Rule.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct RuleArgs {
    rule: String,
}

/// `putaway_rule.get_available_putaway_capacity`: kapasitas (stock UOM) dikurangi saldo gudang.
pub fn get_available_putaway_capacity(ctx: &mut Ctx<'_>, args: RuleArgs) -> Result<Value> {
    require_document(ctx, "Putaway Rule", &args.rule, Perm::Read)?;
    let rule = store::get(ctx.store, "Putaway Rule", &args.rule)?
        .ok_or_else(|| Error::not_found("Putaway Rule", &args.rule))?;
    let now = ctx.now();
    let balance = balance_at(ctx, text(&rule, "item_code"), text(&rule, "warehouse"), now)?;
    let held = Decimal::try_from(balance.qty).unwrap_or_default();
    let free = number(&rule, "stock_capacity") - held;
    Ok(json_number(free.max(Decimal::ZERO)))
}

/// `packing_slip.item_details`: Item pada Delivery Note yang cocok dengan `txt`.
pub fn packing_slip_items(ctx: &mut Ctx<'_>, args: SearchArgs) -> Result<Vec<[Value; 3]>> {
    let note = args.filter("delivery_note");
    require_document(ctx, "Delivery Note", &note, Perm::Read)?;
    let codes: Vec<String> = ctx
        .store
        .find("Delivery Note Item", &[("parent", Value::from(note.as_str()))])?
        .iter()
        .map(|l| text(l, "item_code").to_string())
        .collect();
    let items: Vec<Row> = permissions::get_list(ctx, "Item", &[])?
        .into_iter()
        .filter(|i| codes.iter().any(|c| c == text(i, "name")) && args.matches(text(i, "name")))
        .collect();
    Ok(args
        .page(items)
        .iter()
        .map(|i| [value(i, "name"), value(i, "item_name"), value(i, "description")])
        .collect())
}

/// Argumen dashboard item.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct DashboardArgs {
    #[serde(default)]
    item_code: Option<String>,
    #[serde(default)]
    warehouse: Option<String>,
    #[serde(default)]
    item_group: Option<String>,
    #[serde(default)]
    start: Value,
    #[serde(default)]
    sort_by: Option<String>,
    #[serde(default)]
    sort_order: Option<String>,
}

const QTY_FIELDS: [&str; 5] = [
    "projected_qty",
    "reserved_qty",
    "reserved_qty_for_production",
    "reserved_qty_for_sub_contract",
    "actual_qty",
];

/// Item di bawah sebuah Item Group (termasuk grupnya sendiri).
fn items_of_group(ctx: &mut Ctx<'_>, group: &str) -> Result<Vec<String>> {
    let mut groups = vec![group.to_string()];
    groups.extend(nestedset::descendants_of(ctx, "Item Group", group)?);
    Ok(ctx
        .store
        .find("Item", &[])?
        .iter()
        .filter(|i| groups.iter().any(|g| g == text(i, "item_group")))
        .map(|i| text(i, "name").to_string())
        .collect())
}

/// `item_dashboard.get_data`: 21 baris Bin yang qty-nya tidak nol, terurut.
pub fn item_dashboard(ctx: &mut Ctx<'_>, args: DashboardArgs) -> Result<Vec<Row>> {
    if !permissions::has_permission(ctx, "Bin", Perm::Read, None)?
        || !permissions::has_permission(ctx, "Warehouse", Perm::Read, None)?
    {
        return Ok(Vec::new());
    }
    let sort_by = args.sort_by.as_deref().unwrap_or("actual_qty");
    let order = args.sort_order.as_deref().unwrap_or("desc");
    if !QTY_FIELDS.contains(&sort_by) || !matches!(order, "asc" | "desc") {
        return Err(Error::validation("Invalid sort order"));
    }
    let warehouses = match non_empty(args.warehouse.as_ref()) {
        Some(name) => Some(child_warehouses(ctx, name)?),
        None => None,
    };
    let grouped = match non_empty(args.item_group.as_ref()) {
        Some(group) => Some(items_of_group(ctx, group)?),
        None => None,
    };
    let item_code = non_empty(args.item_code.as_ref());
    let readable: Vec<String> = permissions::get_list(ctx, "Warehouse", &[])?
        .iter()
        .map(|w| text(w, "name").to_string())
        .collect();
    let mut bins = permissions::get_list(ctx, "Bin", &[])?;
    bins.retain(|b| {
        let (code, warehouse) = (text(b, "item_code"), text(b, "warehouse"));
        QTY_FIELDS.iter().any(|f| !number(b, f).is_zero())
            && item_code.is_none_or(|i| i == code)
            && warehouses
                .as_ref()
                .is_none_or(|w| w.iter().any(|n| n == warehouse))
            && grouped.as_ref().is_none_or(|g| g.iter().any(|n| n == code))
            && readable.iter().any(|n| n == warehouse)
    });
    bins.sort_by(|a, b| {
        let ordering = number(a, sort_by).cmp(&number(b, sort_by));
        if order == "asc" {
            ordering
        } else {
            ordering.reverse()
        }
    });
    let start = usize::try_from(cint(&args.start, 0)).unwrap_or(0);
    let mut reserved: HashMap<(String, String), Decimal> = HashMap::new();
    if ctx.registry.has("Stock Reservation Entry") {
        for entry in ctx
            .store
            .find("Stock Reservation Entry", &[("docstatus", Value::from(1))])?
        {
            let key = (
                text(&entry, "item_code").to_string(),
                text(&entry, "warehouse").to_string(),
            );
            *reserved.entry(key).or_default() +=
                number(&entry, "reserved_qty") - number(&entry, "delivered_qty");
        }
    }
    let precision = ctx.numbers.float_precision.unwrap_or(3);
    let mut out = Vec::new();
    for bin in bins.into_iter().skip(start).take(21) {
        let (code, warehouse) = (text(&bin, "item_code"), text(&bin, "warehouse"));
        let item = store::get(ctx.store, "Item", code)?.unwrap_or_default();
        let mut row = Row::new();
        for (key, found) in [
            ("item_code", json!(code)),
            ("warehouse", json!(warehouse)),
            ("item_name", value(&item, "item_name")),
            ("stock_uom", value(&item, "stock_uom")),
            (
                "disable_quick_entry",
                json!(i32::from(
                    flag(&item, "has_batch_no") || flag(&item, "has_serial_no")
                )),
            ),
            ("valuation_rate", value(&bin, "valuation_rate")),
        ] {
            row.insert(key.to_string(), found);
        }
        for field in QTY_FIELDS {
            let qty = frappe_core::num::rounded(number(&bin, field), precision, ctx.numbers.rounding);
            row.insert(field.to_string(), json_number(qty));
        }
        let held = reserved
            .get(&(code.to_string(), warehouse.to_string()))
            .copied()
            .unwrap_or_default();
        row.insert("reserved_stock".to_string(), json_number(held));
        out.push(row);
    }
    Ok(out)
}

/// Argumen `warehouse_capacity_dashboard.get_data`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct CapacityArgs {
    #[serde(default)]
    item_code: Option<String>,
    #[serde(default)]
    warehouse: Option<String>,
    #[serde(default)]
    parent_warehouse: Option<String>,
    #[serde(default)]
    company: Option<String>,
    #[serde(default)]
    start: Value,
    #[serde(default)]
    sort_by: Option<String>,
    #[serde(default)]
    sort_order: Option<String>,
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

/// `warehouse_capacity_dashboard.get_data`: 11 Putaway Rule aktif beserta saldo dan persen terisi.
pub fn warehouse_capacity(ctx: &mut Ctx<'_>, args: CapacityArgs) -> Result<Vec<Row>> {
    require(ctx, "Item", Perm::Read)?;
    require(ctx, "Putaway Rule", Perm::Read)?;
    let sort_by = args.sort_by.as_deref().unwrap_or("stock_capacity");
    let order = args.sort_order.as_deref().unwrap_or("desc");
    if !["stock_capacity", "actual_qty", "percent_occupied"].contains(&sort_by)
        || !matches!(order, "asc" | "desc")
    {
        return Err(Error::validation("Invalid sort order"));
    }
    let subtree = match non_empty(args.parent_warehouse.as_ref()) {
        Some(name) => {
            require_document(ctx, "Warehouse", name, Perm::Read)?;
            Some(child_warehouses(ctx, name)?)
        }
        None => None,
    };
    if !permissions::has_permission(ctx, "Warehouse", Perm::Read, None)? {
        return Ok(Vec::new());
    }
    let readable: Vec<String> = permissions::get_list(ctx, "Warehouse", &[])?
        .iter()
        .map(|w| text(w, "name").to_string())
        .collect();
    let item_code = non_empty(args.item_code.as_ref());
    let warehouse = non_empty(args.warehouse.as_ref());
    let company = non_empty(args.company.as_ref());
    let mut rules = permissions::get_list(ctx, "Putaway Rule", &[])?;
    rules.retain(|r| {
        let place = text(r, "warehouse");
        !flag(r, "disable")
            && item_code.is_none_or(|i| i == text(r, "item_code"))
            && warehouse.is_none_or(|w| w == place)
            && company.is_none_or(|c| c == text(r, "company"))
            && subtree.as_ref().is_none_or(|w| w.iter().any(|n| n == place))
            && readable.iter().any(|n| n == place)
    });
    let descending = order == "desc";
    rules.sort_by(|a, b| text(a, "name").cmp(text(b, "name")));
    let start = usize::try_from(cint(&args.start, 0)).unwrap_or(0);
    if sort_by == "stock_capacity" {
        rules.sort_by(|a, b| {
            let ordering = number(a, "stock_capacity").cmp(&number(b, "stock_capacity"));
            if descending { ordering.reverse() } else { ordering }
        });
        rules = rules.into_iter().skip(start).take(11).collect();
    }
    let now = ctx.now();
    let mut entries = Vec::with_capacity(rules.len());
    for rule in rules {
        let (code, place) = (text(&rule, "item_code"), text(&rule, "warehouse"));
        let balance = Decimal::try_from(balance_at(ctx, code, place, now)?.qty).unwrap_or_default();
        let capacity = number(&rule, "stock_capacity");
        let percent = balance
            .checked_div(capacity)
            .map_or(Decimal::ZERO, |ratio| ratio * Decimal::ONE_HUNDRED);
        let percent = frappe_core::num::rounded(percent, 0, ctx.numbers.rounding);
        let mut row = Row::new();
        for (key, found) in [
            ("item_code", json!(escape_html(code))),
            ("warehouse", json!(escape_html(place))),
            ("company", json!(escape_html(text(&rule, "company")))),
            ("stock_capacity", json_number(capacity)),
            ("actual_qty", json_number(balance)),
            ("percent_occupied", json_number(percent)),
        ] {
            row.insert(key.to_string(), found);
        }
        entries.push(row);
    }
    if sort_by != "stock_capacity" {
        entries.sort_by(|a, b| {
            let ordering = number(a, sort_by).cmp(&number(b, sort_by));
            if descending { ordering.reverse() } else { ordering }
        });
        entries = entries.into_iter().skip(start).take(11).collect();
    }
    Ok(entries)
}

/// Argumen sumber chart dashboard.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct ChartArgs {
    #[serde(default)]
    filters: Value,
}

impl ChartArgs {
    fn company(&self) -> String {
        parsed(&self.filters)
            .get("company")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    }
}

/// Gudang daun yang boleh dibaca, dibatasi `company` bila diisi.
fn leaf_names(ctx: &mut Ctx<'_>, company: &str) -> Result<Vec<String>> {
    Ok(permissions::get_list(ctx, "Warehouse", &[])?
        .iter()
        .filter(|w| !flag(w, "is_group") && (company.is_empty() || text(w, "company") == company))
        .map(|w| text(w, "name").to_string())
        .collect())
}

/// Total `stock_value` Bin per kunci, sepuluh terbesar, sebagai data chart.
fn top_values(totals: BTreeMap<String, Decimal>, positive_only: bool) -> (Vec<String>, Vec<Value>) {
    let mut rows: Vec<(String, Decimal)> = totals
        .into_iter()
        .filter(|(_, v)| !positive_only || *v > Decimal::ZERO)
        .collect();
    rows.sort_by_key(|a| std::cmp::Reverse(a.1));
    rows.truncate(10);
    rows.into_iter()
        .filter(|(_, v)| !v.is_zero())
        .map(|(k, v)| (k, json_number(v)))
        .unzip()
}

/// `dashboard_chart_source.stock_value_by_item_group.get`.
pub fn stock_value_by_item_group(ctx: &mut Ctx<'_>, args: ChartArgs) -> Result<Value> {
    require(ctx, "Company", Perm::Select)?;
    require(ctx, "Warehouse", Perm::Select)?;
    let mut company = args.company();
    if company.is_empty() {
        company = single::get_value(ctx, "Global Defaults", "default_company")?
            .as_str()
            .unwrap_or("")
            .to_string();
    }
    let warehouses = leaf_names(ctx, &company)?;
    let groups: HashMap<String, String> = permissions::get_list(ctx, "Item", &[])?
        .iter()
        .map(|i| (text(i, "name").to_string(), text(i, "item_group").to_string()))
        .collect();
    let mut totals: BTreeMap<String, Decimal> = BTreeMap::new();
    for bin in ctx.store.find("Bin", &[])? {
        let Some(group) = groups.get(text(&bin, "item_code")) else {
            continue;
        };
        if warehouses.iter().any(|w| w == text(&bin, "warehouse")) {
            *totals.entry(group.clone()).or_default() += number(&bin, "stock_value");
        }
    }
    let (labels, values) = top_values(totals, false);
    Ok(json!({"labels": labels, "datasets": [{"name": "Stock Value", "values": values}]}))
}

/// `dashboard_chart_source.warehouse_wise_stock_value.get`.
pub fn warehouse_wise_stock_value(ctx: &mut Ctx<'_>, args: ChartArgs) -> Result<Value> {
    let warehouses = leaf_names(ctx, &args.company())?;
    let mut totals: BTreeMap<String, Decimal> = BTreeMap::new();
    permissions::get_list(ctx, "Bin", &[])?
        .iter()
        .filter(|b| number(b, "stock_value") > Decimal::ZERO)
        .filter(|b| warehouses.iter().any(|w| w == text(b, "warehouse")))
        .for_each(|b| {
            *totals.entry(text(b, "warehouse").to_string()).or_default() += number(b, "stock_value");
        });
    if totals.is_empty() {
        return Ok(json!([]));
    }
    let (labels, values) = top_values(totals, true);
    Ok(json!({"labels": labels, "datasets": [{"name": "Stock Value", "values": values}], "type": "bar"}))
}

/// `serial_and_batch_summary.get_voucher_type`: DocType yang baris item-nya punya `serial_and_batch_bundle`.
pub fn get_voucher_type(ctx: &mut Ctx<'_>, args: OptionArgs) -> Result<Value> {
    let children: Vec<&str> = ctx
        .registry
        .doctypes()
        .filter(|d| d.field("serial_and_batch_bundle").is_some())
        .map(|d| d.name.as_str())
        .collect();
    let txt = args.txt.to_lowercase();
    let mut parents: Vec<&str> = ctx
        .registry
        .doctypes()
        .filter(|d| d.table_fields().any(|(_, child)| children.contains(&child)))
        .map(|d| d.name.as_str())
        .filter(|name| name.to_lowercase().contains(&txt))
        .collect();
    parents.sort_unstable();
    Ok(Value::Array(parents.into_iter().map(|p| json!([p])).collect()))
}

/// Argumen pencarian link (`validate_and_sanitize_search_inputs`).
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct OptionArgs {
    #[serde(default)]
    txt: String,
    #[serde(default)]
    start: Value,
    #[serde(default)]
    page_len: Value,
    #[serde(default)]
    filters: Value,
}

/// `get_serial_batch_options`: baris `[nama, nomor fisik, item]` untuk pilihan filter laporan.
fn serial_batch_options(ctx: &mut Ctx<'_>, doctype: &str, args: &OptionArgs) -> Result<Value> {
    let filters = parsed(&args.filters);
    let given = |key: &str| filters.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let item_code = given("item_code");
    let voucher_type = given("voucher_type");
    let voucher_nos: Vec<String> = match filters.get("voucher_no") {
        Some(Value::Array(names)) => names
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        Some(Value::String(name)) if !name.is_empty() => vec![name.clone()],
        _ => Vec::new(),
    };
    let empty = json!([]);
    if (item_code.is_empty() && voucher_nos.is_empty())
        || (!voucher_nos.is_empty() && voucher_type.is_empty())
    {
        return Ok(empty);
    }
    for voucher_no in &voucher_nos {
        require_document(ctx, &voucher_type, voucher_no, Perm::Read)?;
    }
    require_document(ctx, "Item", &item_code, Perm::Read)?;
    if !permissions::has_permission(ctx, doctype, Perm::Select, None)? {
        return Ok(empty);
    }
    let (number_field, item_field, entry_field) = if doctype == "Batch" {
        ("batch_id", "item", "batch_no")
    } else {
        ("serial_no", "item_code", "serial_no")
    };
    let used: Option<HashSet<String>> = if voucher_nos.is_empty() {
        None
    } else {
        let mut used = HashSet::new();
        let wanted = [
            ("voucher_type", Value::from(voucher_type.as_str())),
            ("docstatus", Value::from(1)),
            ("is_cancelled", Value::from(0)),
        ];
        for package in ctx.store.find("Serial and Batch Bundle", &wanted)? {
            if voucher_nos.iter().any(|v| v == text(&package, "voucher_no")) {
                used.extend(
                    entries_of(ctx, text(&package, "name"))?
                        .iter()
                        .map(|e| text(e, entry_field).to_string()),
                );
            }
        }
        Some(used)
    };
    let by_item = [(item_field, Value::from(item_code.as_str()))];
    let wanted: &[(&str, Value)] = if item_code.is_empty() { &[] } else { &by_item };
    let txt = args.txt.to_lowercase();
    let mut found: Vec<(String, String, String)> = ctx
        .store
        .find(doctype, wanted)?
        .iter()
        .map(|r| {
            (
                text(r, number_field).to_string(),
                text(r, "name").to_string(),
                text(r, item_field).to_string(),
            )
        })
        .filter(|(number, name, _)| {
            (number.to_lowercase().contains(&txt) || name.to_lowercase().contains(&txt))
                && used.as_ref().is_none_or(|u| u.contains(name))
        })
        .collect();
    found.sort();
    let start = usize::try_from(cint(&args.start, 0)).unwrap_or(0);
    let length = usize::try_from(cint(&args.page_len, 20)).unwrap_or(20);
    Ok(Value::Array(
        found
            .into_iter()
            .skip(start)
            .take(length)
            .map(|(number, name, item)| json!([name, number, item]))
            .collect(),
    ))
}

/// `serial_and_batch_summary.get_serial_nos`.
pub fn get_serial_no_options(ctx: &mut Ctx<'_>, args: OptionArgs) -> Result<Value> {
    serial_batch_options(ctx, "Serial No", &args)
}

/// `serial_and_batch_summary.get_batch_nos`.
pub fn get_batch_no_options(ctx: &mut Ctx<'_>, args: OptionArgs) -> Result<Value> {
    serial_batch_options(ctx, "Batch", &args)
}

/// Argumen `has_stock_closing_entry_before`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct ClosingBeforeArgs {
    from_date: String,
    #[serde(default)]
    company: Option<String>,
}

/// Apakah ada Stock Closing Entry selesai sebelum `from_date`.
pub fn has_stock_closing_entry_before(ctx: &mut Ctx<'_>, args: ClosingBeforeArgs) -> Result<Value> {
    require(ctx, "Stock Ledger Entry", Perm::Report)?;
    let filters = [
        ("docstatus", Value::from(1)),
        ("status", Value::from("Completed")),
    ];
    let found = ctx
        .store
        .find("Stock Closing Entry", &filters)?
        .iter()
        .any(|entry| {
            args.company
                .as_deref()
                .is_none_or(|c| c == text(entry, "company"))
                && !text(entry, "to_date").is_empty()
                && text(entry, "to_date") < args.from_date.as_str()
        });
    Ok(Value::from(found))
}

/// Mendaftarkan seluruh endpoint di berkas ini.
pub fn register(reg: &mut Registry) -> &mut Registry {
    const BASE: &str = "erpnext.stock";
    macro_rules! endpoint {
        ($($path:literal => $function:ident),+ $(,)?) => {
            $(reg.whitelist(&format!("{BASE}.{}", $path), Method::new($function));)+
        };
    }
    endpoint!(
        "utils.get_stock_balance" => get_stock_balance,
        "utils.get_latest_stock_qty" => get_latest_stock_qty,
        "utils.get_incoming_rate" => get_incoming_rate,
        "utils.scan_barcode" => scan_barcode,
        "doctype.warehouse.warehouse.get_children" => get_children,
        "doctype.warehouse.warehouse.convert_to_group_or_ledger" => convert_to_group_or_ledger,
        "doctype.warehouse.warehouse.get_warehouses_for_reorder" => get_warehouses_for_reorder,
        "doctype.batch.batch.get_batch_qty" => get_batch_qty,
        "doctype.batch.batch.get_batches_by_oldest" => get_batches_by_oldest,
        "doctype.batch.batch.recalculate_batch_qty" => recalculate_batch_qty,
        "doctype.serial_no.serial_no.auto_fetch_serial_number" => auto_fetch_serial_number,
        "doctype.stock_settings.stock_settings.get_enable_stock_uom_editing" => get_enable_stock_uom_editing,
        "doctype.item_alternative.item_alternative.get_alternative_items" => get_alternative_items,
        "doctype.item_manufacturer.item_manufacturer.get_item_manufacturer_part_no"
            => get_item_manufacturer_part_no,
        "doctype.item.item.get_item_attribute" => get_item_attribute,
        "doctype.item.item.get_uom_conv_factor" => get_uom_conv_factor,
        "doctype.item.item.get_item_prices" => get_item_prices,
        "doctype.putaway_rule.putaway_rule.get_available_putaway_capacity" => get_available_putaway_capacity,
        "doctype.packing_slip.packing_slip.item_details" => packing_slip_items,
        "dashboard.item_dashboard.get_data" => item_dashboard,
        "dashboard.warehouse_capacity_dashboard.get_data" => warehouse_capacity,
        "dashboard_chart_source.stock_value_by_item_group.stock_value_by_item_group.get"
            => stock_value_by_item_group,
        "dashboard_chart_source.warehouse_wise_stock_value.warehouse_wise_stock_value.get"
            => warehouse_wise_stock_value,
        "report.serial_and_batch_summary.serial_and_batch_summary.get_voucher_type" => get_voucher_type,
        "report.serial_and_batch_summary.serial_and_batch_summary.get_serial_nos" => get_serial_no_options,
        "report.serial_and_batch_summary.serial_and_batch_summary.get_batch_nos" => get_batch_no_options,
        "report.serial_and_batch_wise_stock_balance.serial_and_batch_wise_stock_balance\
         .has_stock_closing_entry_before" => has_stock_closing_entry_before,
    );
    reg
}
