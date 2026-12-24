//! Endpoint Serial and Batch Bundle (STK-09-029 sampai 032): pilih otomatis, baca, pindai, impor/ekspor CSV, dan
//! ubah entri bundle draf.

use std::collections::{BTreeMap, BTreeSet};

use erp_stock_core::batch::{BATCH, SERIAL_NO, serial_nos};
use erp_stock_core::bundle::{available_batches, available_serials, entries_of};
use erp_stock_core::ledger::posting_datetime;
use erp_stock_core::utils::child_warehouses;
use erp_stock_core::{Batch, SerialAndBatchBundle, SerialAndBatchEntry, SerialNo};
use frappe_core::meta::DocStatus;
use frappe_core::meta::chrono::{NaiveDate, NaiveTime};
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::num::{cint, flt};
use frappe_core::permissions::{self, Perm};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Registry, Result, data_exchange, document, files};

use crate::reports::{flag, text};

const BUNDLE: &str = "Serial and Batch Bundle";
const ENTRY: &str = "Serial and Batch Entry";

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

fn number(value: Option<&Value>) -> f64 {
    value
        .map(flt)
        .and_then(|v| v.to_string().parse().ok())
        .unwrap_or(0.0)
}

fn decimal<T: std::str::FromStr + Default>(value: f64) -> T {
    value.to_string().parse().unwrap_or_default()
}

fn parsed(value: &Value) -> Value {
    match value {
        Value::String(text) => serde_json::from_str(text).unwrap_or_else(|_| value.clone()),
        other => other.clone(),
    }
}

fn list(value: &Value) -> Vec<Value> {
    parsed(value).as_array().cloned().unwrap_or_default()
}

fn field<'v>(value: &'v Value, key: &str) -> &'v str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn check(ctx: &mut Ctx<'_>, doctype: &str, ptype: Perm, name: &str) -> Result<()> {
    if ctx.flags.ignore_permissions {
        return Ok(());
    }
    if name.is_empty() {
        return permissions::check(ctx, doctype, ptype, None);
    }
    let row = store::get(ctx.store, doctype, name)?;
    permissions::check(ctx, doctype, ptype, row.as_ref())
}

fn item_of(ctx: &mut Ctx<'_>, code: &str) -> Result<Row> {
    store::get(ctx.store, "Item", code)?.ok_or_else(|| Error::not_found("Item", code))
}

/// Argumen endpoint bundle.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct BundleArgs {
    #[serde(default, alias = "bundle", alias = "bundle_id")]
    name: Value,
    #[serde(default)]
    item_code: String,
    #[serde(default)]
    warehouse: String,
    #[serde(default)]
    voucher_no: String,
    #[serde(default)]
    docstatus: Value,
    #[serde(default)]
    qty: Value,
    #[serde(default)]
    has_serial_no: Value,
    #[serde(default)]
    has_batch_no: Value,
    #[serde(default)]
    number: String,
    #[serde(default)]
    doctype: String,
    #[serde(default)]
    names: Value,
    #[serde(default)]
    serial_no: String,
    #[serde(default)]
    txt: String,
    #[serde(default)]
    content: Value,
    #[serde(default)]
    file_path: String,
    #[serde(default)]
    data: Value,
    #[serde(default)]
    start: Value,
    #[serde(default)]
    page_length: Value,
    #[serde(default)]
    search: String,
    #[serde(default)]
    child_row: Value,
    #[serde(default)]
    doc: Value,
    #[serde(default)]
    entries: Value,
    #[serde(default)]
    deleted: Value,
    #[serde(default)]
    replace: Value,
    #[serde(default)]
    serial_numbers: Value,
    #[serde(default)]
    batch_numbers: Value,
    #[serde(default)]
    csv_entries: Value,
    #[serde(default)]
    do_not_save: Value,
}

impl BundleArgs {
    fn bundle(&self) -> String {
        self.name.as_str().unwrap_or("").to_string()
    }
}

// ------------------------------------------------------------------------------------------------- baca

/// `get_auto_data`: nomor seri atau batch yang tersedia, urut FIFO/LIFO/Expiry, sebanyak `qty` bila diisi.
pub fn get_auto_data(ctx: &mut Ctx<'_>, args: BundleArgs) -> Result<Vec<Value>> {
    check(ctx, "Item", Perm::Select, "")?;
    let warehouses: Vec<String> = if args.warehouse.is_empty() {
        permissions::get_list(ctx, "Warehouse", &[("is_group", Value::from(0))])?
            .iter()
            .map(|w| text(w, "name").to_string())
            .collect()
    } else {
        check(ctx, "Warehouse", Perm::Select, &args.warehouse)?;
        let row = store::get(ctx.store, "Warehouse", &args.warehouse)?.unwrap_or_default();
        if flag(&row, "is_group") {
            child_warehouses(ctx, &args.warehouse)?
        } else {
            vec![args.warehouse.clone()]
        }
    };
    let wanted = number(Some(&args.qty));
    let mut out = Vec::new();
    if cint(&args.has_serial_no, 0) != 0 {
        for warehouse in &warehouses {
            for serial in available_serials(ctx, &args.item_code, warehouse)? {
                out.push(json!({"serial_no": serial.name, "batch_no": serial.batch_no,
                    "warehouse": warehouse}));
            }
        }
        if wanted > 0.0 {
            out.truncate(decimal::<usize>(wanted.floor()));
        }
    } else if cint(&args.has_batch_no, 0) != 0 {
        let now = ctx.now();
        let mut left = wanted;
        for warehouse in &warehouses {
            for (batch, qty) in available_batches(ctx, &args.item_code, warehouse, now)? {
                if wanted > 0.0 && left <= 0.0 {
                    break;
                }
                let taken = if wanted > 0.0 { qty.min(left) } else { qty };
                left -= taken;
                out.push(json!({"batch_no": batch, "qty": taken, "warehouse": warehouse}));
            }
        }
    }
    Ok(out)
}

/// `get_serial_batch_ledgers`: entri bundle yang boleh dibaca menurut item, voucher, atau nama bundle.
pub fn get_serial_batch_ledgers(ctx: &mut Ctx<'_>, args: BundleArgs) -> Result<Vec<Value>> {
    check(ctx, BUNDLE, Perm::Select, "")?;
    let mut filters = vec![("is_cancelled", Value::from(0))];
    if !args.item_code.is_empty() {
        filters.push(("item_code", Value::from(args.item_code.as_str())));
    }
    if !args.voucher_no.is_empty() {
        filters.push(("voucher_no", Value::from(args.voucher_no.as_str())));
    }
    if !args.docstatus.is_null() {
        filters.push(("docstatus", Value::from(cint(&args.docstatus, 0))));
    }
    let names: BTreeSet<String> = match &args.name {
        Value::Array(names) => names
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        Value::String(name) if !name.is_empty() => BTreeSet::from([name.clone()]),
        _ => BTreeSet::new(),
    };
    let mut out = Vec::new();
    for bundle in permissions::get_list(ctx, BUNDLE, &filters)? {
        let name = text(&bundle, "name").to_string();
        if !names.is_empty() && !names.contains(&name) {
            continue;
        }
        let mut entries = entries_of(ctx, &name)?;
        entries.sort_by_key(|e| e.get("idx").map_or(0, |v| cint(v, 0)));
        for entry in entries {
            out.push(json!({
                "name": name,
                "item_code": text(&bundle, "item_code"),
                "warehouse": text(&entry, "warehouse"),
                "serial_no": text(&entry, "serial_no"),
                "batch_no": text(&entry, "batch_no"),
                "qty": number(entry.get("qty")),
            }));
        }
    }
    Ok(out)
}

fn identity_of(doctype: &str) -> Result<(erp_stock_core::batch::Identity, &'static str)> {
    match doctype {
        "Serial No" => Ok((SERIAL_NO, "serial_no")),
        "Batch" => Ok((BATCH, "batch_id")),
        other => throw(format!("Invalid DocType {other}")),
    }
}

/// `get_serial_batch_scan`: dokumen Serial No/Batch item untuk nomor yang dipindai.
pub fn get_serial_batch_scan(ctx: &mut Ctx<'_>, args: BundleArgs) -> Result<Value> {
    if args.item_code.is_empty() {
        return throw("Item is required");
    }
    check(ctx, "Item", Perm::Select, &args.item_code)?;
    let (identity, field) = identity_of(&args.doctype)?;
    let found = if args.number.trim().is_empty() {
        Vec::new()
    } else {
        identity.records(ctx, &args.item_code, args.number.trim())?
    };
    let Some(name) = found.first() else {
        return Ok(json!({}));
    };
    let row = store::get(ctx.store, &args.doctype, name)?.unwrap_or_default();
    let mut out = json!({"name": name, field: text(&row, field)});
    if args.doctype == "Serial No" {
        out["batch_no"] = json!(text(&row, "batch_no"));
    }
    Ok(out)
}

/// `get_serial_batch_numbers`: nama dokumen ke nomor fisik.
pub fn get_serial_batch_numbers(ctx: &mut Ctx<'_>, args: BundleArgs) -> Result<BTreeMap<String, String>> {
    check(ctx, "Item", Perm::Select, &args.item_code)?;
    let (_, field) = identity_of(&args.doctype)?;
    let mut out = BTreeMap::new();
    for name in list(&args.names).iter().filter_map(Value::as_str) {
        if let Some(row) = store::get(ctx.store, &args.doctype, name)? {
            out.insert(name.to_string(), text(&row, field).to_string());
        }
    }
    Ok(out)
}

/// `is_duplicate_serial_no`.
pub fn is_duplicate_serial_no(ctx: &mut Ctx<'_>, args: BundleArgs) -> Result<bool> {
    check(ctx, BUNDLE, Perm::Read, &args.bundle())?;
    let filters = [
        ("parent", Value::from(args.bundle())),
        ("serial_no", Value::from(args.serial_no.as_str())),
    ];
    Ok(!ctx.store.find(ENTRY, &filters)?.is_empty())
}

/// `item_query`: item aktif yang memakai nomor seri atau batch.
pub fn item_query(ctx: &mut Ctx<'_>, args: BundleArgs) -> Result<Vec<[String; 2]>> {
    let txt = args.txt.to_lowercase();
    let mut out: Vec<[String; 2]> = permissions::get_list(ctx, "Item", &[("disabled", Value::from(0))])?
        .iter()
        .filter(|i| flag(i, "has_serial_no") || flag(i, "has_batch_no"))
        .filter(|i| text(i, "name").to_lowercase().contains(&txt))
        .map(|i| [text(i, "name").to_string(), text(i, "item_name").to_string()])
        .collect();
    out.sort();
    Ok(out)
}

// ------------------------------------------------------------------------------------------------ tulis

/// Nama Serial No/Batch untuk nomor `value`; dibuat bila belum ada dan barangnya masuk.
fn resolve(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    item: &str,
    value: &str,
    create: bool,
    company: &str,
    batch_no: &str,
) -> Result<String> {
    let value = value.trim();
    if store::get(ctx.store, doctype, value)?.is_some() {
        return Ok(value.to_string());
    }
    let (identity, _) = identity_of(doctype)?;
    if !create || !identity.records(ctx, item, value)?.is_empty() {
        return identity.resolve(ctx, item, value);
    }
    if doctype == "Batch" {
        let mut batch = Batch {
            batch_id: Some(value.to_string()),
            item: Some(item.to_string()),
            ..Batch::default()
        };
        document::insert(ctx, &mut batch)?;
        Ok(batch.base.name)
    } else {
        let mut serial = SerialNo {
            serial_no: Some(value.to_string()),
            item_code: Some(item.to_string()),
            company: Some(company.to_string()),
            batch_no: (!batch_no.is_empty()).then(|| batch_no.to_string()),
            ..SerialNo::default()
        };
        document::insert(ctx, &mut serial)?;
        Ok(serial.base.name)
    }
}

/// Satu entri yang akan ditulis ke bundle; `qty` selalu positif.
#[derive(Debug, Default, Clone)]
struct Line {
    name: String,
    serial_no: String,
    batch_no: String,
    qty: f64,
}

/// Konteks pembuatan entri.
#[derive(Debug)]
struct Target {
    item: String,
    company: String,
    inward: bool,
}

/// Entri dari permintaan: `entries` (nama dokumen), baris CSV dan pindaian (nomor fisik).
fn incoming(ctx: &mut Ctx<'_>, args: &BundleArgs, target: &Target, lines: &mut Vec<Line>) -> Result<()> {
    let create = target.inward;
    for row in list(&args.csv_entries) {
        let mut batch_no = field(&row, "batch_no_id").to_string();
        if batch_no.is_empty() && !field(&row, "batch_no").is_empty() {
            batch_no = resolve(
                ctx,
                "Batch",
                &target.item,
                field(&row, "batch_no"),
                create,
                "",
                "",
            )?;
        }
        let mut serial_no = field(&row, "serial_no_id").to_string();
        if serial_no.is_empty() && !field(&row, "serial_no").is_empty() {
            let given = field(&row, "serial_no").to_string();
            serial_no = resolve(
                ctx,
                "Serial No",
                &target.item,
                &given,
                create,
                &target.company,
                &batch_no,
            )?;
        }
        let qty = number(row.get("qty")).abs();
        lines.push(Line {
            name: String::new(),
            serial_no,
            batch_no,
            qty,
        });
    }
    for scan in list(&args.serial_numbers) {
        let batch_no = field(&scan, "batch_no").to_string();
        let given = field(&scan, "serial_number");
        let serial_no = resolve(
            ctx,
            "Serial No",
            &target.item,
            given,
            create,
            &target.company,
            &batch_no,
        )?;
        if !lines.iter().any(|l| l.serial_no == serial_no) {
            lines.push(Line {
                name: String::new(),
                serial_no,
                batch_no,
                qty: 1.0,
            });
        }
    }
    for scan in list(&args.batch_numbers) {
        let qty = number(scan.get("qty"));
        if qty <= 0.0 {
            return throw("Scanned batch quantities must be greater than zero");
        }
        let given = field(&scan, "batch_number");
        let batch_no = resolve(ctx, "Batch", &target.item, given, create, "", "")?;
        match lines
            .iter_mut()
            .find(|l| l.batch_no == batch_no && l.serial_no.is_empty())
        {
            Some(line) => line.qty += qty,
            None => lines.push(Line {
                name: String::new(),
                serial_no: String::new(),
                batch_no,
                qty,
            }),
        }
    }
    Ok(())
}

fn line_of(row: &Value) -> Line {
    Line {
        name: field(row, "name").to_string(),
        serial_no: field(row, "serial_no").to_string(),
        batch_no: field(row, "batch_no").to_string(),
        qty: number(row.get("qty")).abs(),
    }
}

fn entry_of(ctx: &mut Ctx<'_>, bundle: &SerialAndBatchBundle, line: &Line) -> Result<SerialAndBatchEntry> {
    let mut batch_no = line.batch_no.clone();
    if batch_no.is_empty() && !line.serial_no.is_empty() {
        let serial = store::get(ctx.store, "Serial No", &line.serial_no)?.unwrap_or_default();
        batch_no = text(&serial, "batch_no").to_string();
    }
    let sign = if bundle.type_of_transaction.as_deref() == Some("Inward") {
        1.0
    } else {
        -1.0
    };
    let qty = if line.qty == 0.0 { 1.0 } else { line.qty };
    Ok(SerialAndBatchEntry {
        serial_no: (!line.serial_no.is_empty()).then(|| line.serial_no.clone()),
        batch_no: (!batch_no.is_empty()).then_some(batch_no),
        qty: decimal(qty * sign),
        warehouse: bundle.warehouse.clone(),
        ..SerialAndBatchEntry::default()
    })
}

fn summary(ctx: &mut Ctx<'_>, bundle: &str) -> Result<Value> {
    let entries = entries_of(ctx, bundle)?;
    let total: f64 = entries.iter().map(|e| number(e.get("qty"))).sum();
    Ok(json!({"bundle": bundle, "total_count": entries.len(), "total_qty": total.abs()}))
}

/// Ganti isi bundle draf lalu simpan.
fn save_lines(ctx: &mut Ctx<'_>, bundle: &mut SerialAndBatchBundle, lines: &[Line]) -> Result<()> {
    let mut entries = Vec::with_capacity(lines.len());
    for line in lines {
        entries.push(entry_of(ctx, bundle, line)?);
    }
    bundle.entries = entries;
    if bundle.base.name.is_empty() {
        document::insert(ctx, bundle)
    } else {
        document::save(ctx, bundle)
    }
}

fn draft(ctx: &mut Ctx<'_>, name: &str) -> Result<SerialAndBatchBundle> {
    let bundle: SerialAndBatchBundle = document::get(ctx, name)?;
    if bundle.base.docstatus != DocStatus::Draft {
        return throw(format!(
            "Serial and Batch Bundle {name} is not a draft and its entries cannot be modified."
        ));
    }
    Ok(bundle)
}

fn current_lines(bundle: &SerialAndBatchBundle) -> Vec<Line> {
    bundle
        .entries
        .iter()
        .map(|e| Line {
            name: e.base.name.clone(),
            serial_no: e.serial_no.clone().unwrap_or_default(),
            batch_no: e.batch_no.clone().unwrap_or_default(),
            qty: number(Some(&Value::from(e.qty.to_string()))).abs(),
        })
        .collect()
}

/// Bundle draf baru untuk satu baris voucher.
fn new_bundle(
    ctx: &mut Ctx<'_>,
    args: &BundleArgs,
    row: &Value,
    parent: &Value,
) -> Result<SerialAndBatchBundle> {
    let doctype = field(parent, "doctype");
    let item = match field(row, "item_code") {
        "" => field(row, "rm_item_code"),
        code => code,
    };
    let rejected = row.get("is_rejected").map_or(0, |v| cint(v, 0)) != 0;
    let mut warehouse = args.warehouse.clone();
    if warehouse.is_empty() {
        let keys: &[&str] = if rejected {
            &["rejected_warehouse"]
        } else {
            &["warehouse", "s_warehouse", "t_warehouse"]
        };
        warehouse = keys
            .iter()
            .map(|k| field(row, k))
            .find(|v| !v.is_empty())
            .unwrap_or("")
            .to_string();
    }
    let inward = match doctype {
        "Stock Entry" => field(row, "s_warehouse").is_empty(),
        "Purchase Receipt" | "Purchase Invoice" | "Stock Reconciliation" => true,
        _ => false,
    };
    let inward =
        inward != (parent.get("is_return").map_or(0, |v| cint(v, 0)) != 0 && doctype != "Stock Entry");
    let date = NaiveDate::parse_from_str(field(parent, "posting_date"), "%Y-%m-%d")
        .unwrap_or_else(|_| ctx.now().date());
    let time = NaiveTime::parse_from_str(field(parent, "posting_time"), "%H:%M:%S%.f")
        .unwrap_or_else(|_| ctx.now().time());
    Ok(SerialAndBatchBundle {
        voucher_type: Some(field(row, "parenttype").to_string()),
        item_code: Some(item.to_string()),
        warehouse: Some(warehouse),
        type_of_transaction: Some(if inward { "Inward" } else { "Outward" }.to_string()),
        posting_datetime: Some(posting_datetime(date, Some(time))),
        company: Some(field(parent, "company").to_string()),
        ..SerialAndBatchBundle::default()
    })
}

fn voucher_row(args: &BundleArgs) -> Result<(Value, Value)> {
    let (row, parent) = (parsed(&args.child_row), parsed(&args.doc));
    let doctype = field(&parent, "doctype");
    if doctype.is_empty() || field(&row, "parenttype") != doctype {
        return throw("The selected row does not belong to the parent document");
    }
    Ok((row, parent))
}

fn bundle_field(row: &Value) -> &'static str {
    if row.get("is_rejected").map_or(0, |v| cint(v, 0)) != 0 {
        "rejected_serial_and_batch_bundle"
    } else {
        "serial_and_batch_bundle"
    }
}

fn target_of(bundle: &SerialAndBatchBundle) -> Target {
    Target {
        item: bundle.item_code.clone().unwrap_or_default(),
        company: bundle.company.clone().unwrap_or_default(),
        inward: bundle.type_of_transaction.as_deref() == Some("Inward"),
    }
}

/// `add_serial_batch_ledgers`: buat atau ganti isi bundle draf satu baris voucher.
pub fn add_serial_batch_ledgers(ctx: &mut Ctx<'_>, args: BundleArgs) -> Result<Value> {
    let (row, parent) = voucher_row(&args)?;
    check(ctx, field(&parent, "doctype"), Perm::Write, "")?;
    let existing = field(&row, bundle_field(&row)).to_string();
    let mut bundle = if !existing.is_empty() && store::get(ctx.store, BUNDLE, &existing)?.is_some() {
        check(ctx, BUNDLE, Perm::Write, &existing)?;
        let mut bundle = draft(ctx, &existing)?;
        if bundle.item_code.as_deref() != Some(field(&row, "item_code"))
            || bundle.company.as_deref() != Some(field(&parent, "company"))
        {
            return throw("The selected bundle must belong to the same Item and Company");
        }
        if !args.warehouse.is_empty() {
            bundle.warehouse = Some(args.warehouse.clone());
        }
        bundle
    } else {
        check(ctx, BUNDLE, Perm::Create, "")?;
        new_bundle(ctx, &args, &row, &parent)?
    };
    let mut lines: Vec<Line> = list(&args.entries).iter().map(line_of).collect();
    let target = target_of(&bundle);
    incoming(ctx, &args, &target, &mut lines)?;
    if lines.is_empty() {
        return throw("Please add at least one Serial No or Batch to save");
    }
    save_lines(ctx, &mut bundle, &lines)?;
    let row_name = field(&row, "name");
    if cint(&args.do_not_save, 0) != 0 && !row_name.is_empty() {
        let child = field(&row, "doctype");
        if ctx.registry.has(child) && store::get(ctx.store, child, row_name)?.is_some() {
            let value = [(bundle_field(&row), Value::from(bundle.base.name.as_str()))];
            store::set_value(ctx.store, child, row_name, &value)?;
        }
    }
    Ok(serde_json::to_value(&bundle)?)
}

/// `upsert_bundle_entries`: ubah sebagian entri bundle draf (tambah, ubah, hapus, pindai, CSV).
pub fn upsert_bundle_entries(ctx: &mut Ctx<'_>, args: BundleArgs) -> Result<Value> {
    let (row, parent) = voucher_row(&args)?;
    let existing = field(&row, bundle_field(&row)).to_string();
    let replace = cint(&args.replace, 0) != 0;
    let given: Vec<Line> = list(&args.entries).iter().map(line_of).collect();
    if existing.is_empty() || store::get(ctx.store, BUNDLE, &existing)?.is_none() {
        check(ctx, field(&parent, "doctype"), Perm::Write, "")?;
        check(ctx, BUNDLE, Perm::Create, "")?;
        let mut bundle = new_bundle(ctx, &args, &row, &parent)?;
        let mut lines = given;
        let target = target_of(&bundle);
        incoming(ctx, &args, &target, &mut lines)?;
        if lines.is_empty() {
            return throw("Please add at least one Serial No or Batch to save");
        }
        save_lines(ctx, &mut bundle, &lines)?;
        return summary(ctx, &bundle.base.name);
    }
    check(ctx, BUNDLE, Perm::Write, &existing)?;
    let mut bundle = draft(ctx, &existing)?;
    let mut lines = if replace {
        Vec::new()
    } else {
        current_lines(&bundle)
    };
    if !replace {
        let deleted: Vec<Value> = list(&args.deleted);
        lines.retain(|l| !deleted.iter().any(|d| d.as_str() == Some(l.name.as_str())));
    }
    for line in given {
        match lines
            .iter_mut()
            .find(|l| !line.name.is_empty() && l.name == line.name)
        {
            Some(found) => {
                if line.qty != 0.0 {
                    found.qty = line.qty;
                }
                if !line.batch_no.is_empty() {
                    found.batch_no = line.batch_no;
                }
                if !line.serial_no.is_empty() {
                    found.serial_no = line.serial_no;
                }
            }
            None => lines.push(line),
        }
    }
    let target = target_of(&bundle);
    incoming(ctx, &args, &target, &mut lines)?;
    if lines.is_empty() {
        let child = field(&row, "doctype");
        let row_name = field(&row, "name");
        if ctx.registry.has(child) && store::get(ctx.store, child, row_name)?.is_some() {
            store::set_value(ctx.store, child, row_name, &[(bundle_field(&row), Value::Null)])?;
        }
        document::delete::<SerialAndBatchBundle>(ctx, &existing)?;
        return Ok(json!({"bundle": null, "total_count": 0, "total_qty": 0}));
    }
    save_lines(ctx, &mut bundle, &lines)?;
    summary(ctx, &existing)
}

/// `get_bundle_entries`: entri bundle per halaman beserta ringkasannya.
pub fn get_bundle_entries(ctx: &mut Ctx<'_>, args: BundleArgs) -> Result<Value> {
    let name = args.bundle();
    check(ctx, BUNDLE, Perm::Read, &name)?;
    let mut entries = entries_of(ctx, &name)?;
    entries.sort_by_key(|e| e.get("idx").map_or(0, |v| cint(v, 0)));
    let search = args.search.to_lowercase();
    let mut matched = Vec::new();
    for entry in entries {
        if !search.is_empty() {
            let serial = store::get(ctx.store, "Serial No", text(&entry, "serial_no"))?.unwrap_or_default();
            let batch = store::get(ctx.store, "Batch", text(&entry, "batch_no"))?.unwrap_or_default();
            if !text(&serial, "serial_no").to_lowercase().contains(&search)
                && !text(&batch, "batch_id").to_lowercase().contains(&search)
            {
                continue;
            }
        }
        matched.push(
            json!({"name": text(&entry, "name"), "serial_no": text(&entry, "serial_no"),
            "batch_no": text(&entry, "batch_no"), "qty": number(entry.get("qty"))}),
        );
    }
    let length = usize::try_from(cint(&args.page_length, 50)).unwrap_or(50);
    let start = usize::try_from(cint(&args.start, 0)).unwrap_or(0);
    let page: Vec<Value> = matched
        .into_iter()
        .skip(start)
        .take(if length == 0 { 50 } else { length.min(500) })
        .collect();
    let mut out = summary(ctx, &name)?;
    out["entries"] = Value::Array(page);
    Ok(out)
}

// -------------------------------------------------------------------------------------------------- CSV

fn csv_line(cells: &[String]) -> String {
    let quoted: Vec<String> = cells
        .iter()
        .map(|c| {
            if c.contains([',', '"', '\n']) {
                format!("\"{}\"", c.replace('"', "\"\""))
            } else {
                c.clone()
            }
        })
        .collect();
    quoted.join(",")
}

/// `download_blank_csv_template`: isi berkas CSV dengan baris judul `content`.
pub fn download_blank_csv_template(_ctx: &mut Ctx<'_>, args: BundleArgs) -> Result<String> {
    let header: Vec<String> = list(&args.content)
        .iter()
        .map(|c| c.as_str().unwrap_or("").to_string())
        .collect();
    Ok(format!("{}\r\n\r\n\r\n", csv_line(&header)))
}

/// `download_bundle_entries_csv`.
pub fn download_bundle_entries_csv(ctx: &mut Ctx<'_>, args: BundleArgs) -> Result<String> {
    let name = args.bundle();
    check(ctx, BUNDLE, Perm::Read, &name)?;
    let head = store::get(ctx.store, BUNDLE, &name)?.unwrap_or_default();
    let item = item_of(ctx, text(&head, "item_code"))?;
    let (serial, batch) = (flag(&item, "has_serial_no"), flag(&item, "has_batch_no"));
    let mut header: Vec<String> = Vec::new();
    if serial {
        header.push("Serial No".into());
    }
    if batch {
        header.push("Batch No".into());
        header.push("Quantity".into());
    }
    let mut out = csv_line(&header) + "\r\n";
    let mut entries = entries_of(ctx, &name)?;
    entries.sort_by_key(|e| e.get("idx").map_or(0, |v| cint(v, 0)));
    for entry in entries {
        let mut cells = Vec::new();
        if serial {
            let row = store::get(ctx.store, "Serial No", text(&entry, "serial_no"))?.unwrap_or_default();
            cells.push(text(&row, "serial_no").to_string());
        }
        if batch {
            let row = store::get(ctx.store, "Batch", text(&entry, "batch_no"))?.unwrap_or_default();
            cells.push(text(&row, "batch_id").to_string());
            cells.push(number(entry.get("qty")).abs().to_string());
        }
        out.push_str(&csv_line(&cells));
        out.push_str("\r\n");
    }
    Ok(out)
}

/// `parse_csv_file_to_get_serial_batch`: `(serial_nos, batch_nos)`.
fn parse_rows(rows: &[Vec<String>]) -> (Vec<Value>, Vec<Value>) {
    let cell = |row: &[String], i: usize| row.get(i).map_or("", |c| c.trim()).to_string();
    let header = rows.first().cloned().unwrap_or_default();
    let serial = cell(&header, 0) == "Serial No";
    let batch = cell(&header, 0) == "Batch No" || cell(&header, 1) == "Batch No";
    let (mut serials, mut batches) = (Vec::new(), Vec::new());
    for row in rows.iter().skip(1) {
        if cell(row, 0).is_empty() {
            continue;
        }
        if serial {
            let mut line = json!({"serial_no": cell(row, 0), "qty": 1});
            if batch {
                line["batch_no"] = json!(cell(row, 1));
                line["qty"] = json!(cell(row, 2));
                batches.push(json!({"batch_no": cell(row, 1), "qty": cell(row, 2)}));
            }
            serials.push(line);
        } else if batch {
            batches.push(json!({"batch_no": cell(row, 0), "qty": cell(row, 1)}));
        }
    }
    (serials, batches)
}

fn read_csv(ctx: &mut Ctx<'_>, file_path: &str) -> Result<(Vec<Value>, Vec<Value>)> {
    if file_path.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let found = ctx.store.find("File", &[("file_url", Value::from(file_path))])?;
    let Some(file) = found.first() else {
        return throw(format!("File '{file_path}' not found"));
    };
    check(ctx, "File", Perm::Read, text(file, "name"))?;
    if !file_path.to_lowercase().ends_with(".csv") {
        return throw(format!("{file_path} is not a CSV file."));
    }
    let site = ctx
        .site_path
        .clone()
        .ok_or_else(|| Error::validation("Site folder is not configured for file storage"))?;
    let Some(path) = files::disk_path(&site, file_path)? else {
        return throw(format!("File '{file_path}' not found"));
    };
    let content = std::fs::read_to_string(&path)
        .map_err(|e| Error::validation(format!("File '{file_path}' cannot be read: {e}")))?;
    Ok(parse_rows(&data_exchange::parse_csv(&content)?))
}

/// `read_serial_batch_csv`.
pub fn read_serial_batch_csv(ctx: &mut Ctx<'_>, args: BundleArgs) -> Result<(Vec<Value>, Vec<Value>)> {
    read_csv(ctx, &args.file_path)
}

// --------------------------------------------------------------------------------------- metode dokumen

/// `add_serial_batch`: ganti isi bundle draf dari daftar nomor seri atau berkas CSV.
pub fn add_serial_batch(ctx: &mut Ctx<'_>, args: BundleArgs) -> Result<Option<String>> {
    let name = args.bundle();
    check(ctx, BUNDLE, Perm::Write, &name)?;
    let mut bundle = draft(ctx, &name)?;
    let data = parsed(&args.data);
    if !data.is_object() {
        return throw("Serial and batch input must be a dictionary");
    }
    let rows: Vec<Value> = if field(&data, "csv_file").is_empty() {
        serial_nos(field(&data, "serial_nos"))
            .into_iter()
            .map(|n| json!({"serial_no": n, "qty": 1}))
            .collect()
    } else {
        let (serials, batches) = read_csv(ctx, field(&data, "csv_file"))?;
        if serials.is_empty() { batches } else { serials }
    };
    if rows.is_empty() {
        return Ok(None);
    }
    let mut lines = Vec::new();
    let given = BundleArgs {
        csv_entries: Value::Array(rows),
        ..BundleArgs::default()
    };
    let target = target_of(&bundle);
    incoming(ctx, &given, &target, &mut lines)?;
    save_lines(ctx, &mut bundle, &lines)?;
    Ok(Some(name))
}

/// `set_warehouse`: gudang setiap entri mengikuti gudang bundle.
pub fn set_warehouse(ctx: &mut Ctx<'_>, args: BundleArgs) -> Result<()> {
    let name = args.bundle();
    check(ctx, BUNDLE, Perm::Write, &name)?;
    let head = store::get(ctx.store, BUNDLE, &name)?.unwrap_or_default();
    let warehouse = head.get("warehouse").cloned().unwrap_or(Value::Null);
    for entry in entries_of(ctx, &name)? {
        let value = [("warehouse", warehouse.clone())];
        store::set_value(ctx.store, ENTRY, text(&entry, "name"), &value)?;
    }
    Ok(())
}

/// Mendaftarkan endpoint di berkas ini.
pub fn register(reg: &mut Registry) -> &mut Registry {
    macro_rules! endpoint {
        ($($path:literal => $function:ident),+ $(,)?) => {
            $(reg.whitelist(
                concat!("erpnext.stock.doctype.serial_and_batch_bundle.", $path),
                Method::new($function),
            );)+
        };
    }
    endpoint!(
        "api.get_auto_data" => get_auto_data,
        "api.get_serial_batch_ledgers" => get_serial_batch_ledgers,
        "api.add_serial_batch_ledgers" => add_serial_batch_ledgers,
        "api.get_serial_batch_scan" => get_serial_batch_scan,
        "api.get_serial_batch_numbers" => get_serial_batch_numbers,
        "api.is_duplicate_serial_no" => is_duplicate_serial_no,
        "api.item_query" => item_query,
        "csv_import.download_blank_csv_template" => download_blank_csv_template,
        "csv_import.read_serial_batch_csv" => read_serial_batch_csv,
        "inline_editor.get_bundle_entries" => get_bundle_entries,
        "inline_editor.upsert_bundle_entries" => upsert_bundle_entries,
        "inline_editor.download_bundle_entries_csv" => download_bundle_entries_csv,
        "serial_and_batch_bundle.add_serial_batch" => add_serial_batch,
        "serial_and_batch_bundle.set_warehouse" => set_warehouse,
    );
    reg
}
