//! Endpoint aksi (STK-09): hitung ulang Bin, aksi perbaikan dari laporan stok, konversi repost, Landed Cost
//! Voucher, Product Bundle, dan `make_stock_entry`.

use std::collections::{BTreeMap, BTreeSet};

use erp_stock_core::RepostItemValuation;
use erp_stock_core::bundle::available_batches;
use erp_stock_core::ledger::repost_stock;
use erp_stock_core::utils::child_warehouses;
use erp_transactions::get_item_details as engine;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::num::{cint, flt};
use frappe_core::permissions::{self, Perm};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Registry, Result, document};

use crate::bin_qty;
use crate::material_request::indented_qty;
use crate::reports::{flag, text};
use crate::{LandedCostVoucher, StockEntry};

const REPOST: &str = "Repost Item Valuation";
const SLE: &str = "Stock Ledger Entry";

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

fn number(row: &Row, key: &str) -> f64 {
    row.get(key)
        .map(flt)
        .and_then(|v| v.to_string().parse().ok())
        .unwrap_or(0.0)
}

fn parsed(value: &Value) -> Value {
    match value {
        Value::String(text) => serde_json::from_str(text).unwrap_or_else(|_| value.clone()),
        other => other.clone(),
    }
}

fn field<'v>(value: &'v Value, key: &str) -> &'v str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn list(value: &Value) -> Vec<Value> {
    parsed(value).as_array().cloned().unwrap_or_default()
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

fn only_for(ctx: &mut Ctx<'_>, allowed: &[&str]) -> Result<()> {
    if ctx.flags.ignore_permissions || ctx.user == "Administrator" {
        return Ok(());
    }
    let user = ctx.user.clone();
    if permissions::roles(ctx, &user)?
        .iter()
        .any(|role| allowed.contains(&role.as_str()))
    {
        return Ok(());
    }
    Err(Error::PermissionDenied(format!(
        "Only users with the {} role can do this",
        allowed.join(" or ")
    )))
}

/// Submit satu Repost Item Valuation kecuali yang sama masih antre.
fn queue_repost(ctx: &mut Ctx<'_>, entry: Value) -> Result<Option<String>> {
    let keys = ["based_on", "item_code", "warehouse", "voucher_type", "voucher_no"];
    let filters: Vec<(&str, Value)> = keys
        .iter()
        .filter_map(|key| {
            entry
                .get(*key)
                .filter(|v| !v.is_null())
                .map(|v| (*key, v.clone()))
        })
        .chain([("docstatus", Value::from(1)), ("status", Value::from("Queued"))])
        .collect();
    if !ctx.store.find(REPOST, &filters)?.is_empty() {
        return Ok(None);
    }
    let mut doc: RepostItemValuation = serde_json::from_value(entry)?;
    document::insert(ctx, &mut doc)?;
    document::submit(ctx, &mut doc)?;
    Ok(Some(doc.base.name))
}

fn ledger_of(ctx: &mut Ctx<'_>, voucher_type: &str, voucher_no: &str) -> Result<Vec<Row>> {
    let mut filters = vec![
        ("voucher_no", Value::from(voucher_no)),
        ("is_cancelled", Value::from(0)),
    ];
    if !voucher_type.is_empty() {
        filters.push(("voucher_type", Value::from(voucher_type)));
    }
    let mut rows = ctx.store.find(SLE, &filters)?;
    rows.sort_by(|a, b| {
        (text(a, "posting_datetime"), text(a, "creation"))
            .cmp(&(text(b, "posting_datetime"), text(b, "creation")))
    });
    Ok(rows)
}

// -------------------------------------------------------------------------------------------------- Bin

/// Argumen `recalculate_values`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct BinArgs {
    #[serde(alias = "dn")]
    name: String,
}

/// `Bin.recalculate_values`: qty dan nilai dari entri ledger terakhir, lalu qty pesanan, permintaan, dan
/// proyeksi. `planned_qty` dan reservasi produksi/subkontrak (modul Manufacturing) dibiarkan.
pub fn recalculate_values(ctx: &mut Ctx<'_>, args: BinArgs) -> Result<()> {
    check(ctx, REPOST, Perm::Write, "")?;
    let Some(bin) = store::get(ctx.store, "Bin", &args.name)? else {
        return Err(Error::not_found("Bin", &args.name));
    };
    let (item, warehouse) = (
        text(&bin, "item_code").to_string(),
        text(&bin, "warehouse").to_string(),
    );
    let filters = [
        ("item_code", Value::from(item.as_str())),
        ("warehouse", Value::from(warehouse.as_str())),
        ("is_cancelled", Value::from(0)),
    ];
    let mut entries = ctx.store.find(SLE, &filters)?;
    entries.sort_by(|a, b| {
        (text(a, "posting_datetime"), text(a, "creation"))
            .cmp(&(text(b, "posting_datetime"), text(b, "creation")))
    });
    let last = entries.pop().unwrap_or_default();
    let requested = indented_qty(ctx, &item, &warehouse)?;
    let keep = |key: &str| last.get(key).cloned().unwrap_or(json!(0));
    store::set_value(
        ctx.store,
        "Bin",
        &args.name,
        &[
            ("actual_qty", keep("qty_after_transaction")),
            ("valuation_rate", keep("valuation_rate")),
            ("stock_value", keep("stock_value")),
            ("indented_qty", json!(requested)),
        ],
    )?;
    bin_qty::update(ctx, &item, &warehouse)
}

// ------------------------------------------------------------------------------------------ aksi laporan

/// Argumen aksi laporan.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct RowArgs {
    #[serde(default, alias = "selected_rows", alias = "selected_batches")]
    rows: Value,
    #[serde(default)]
    item_code: String,
    #[serde(default)]
    warehouse: String,
    #[serde(default)]
    company: String,
    #[serde(default)]
    from_date: String,
}

/// Invariant Check: repost per (item, gudang) mulai waktu baris yang dipilih.
pub fn create_invariant_reposts(ctx: &mut Ctx<'_>, args: RowArgs) -> Result<Vec<String>> {
    check(ctx, REPOST, Perm::Submit, "")?;
    let mut created = Vec::new();
    for row in list(&args.rows) {
        let item = Some(args.item_code.as_str())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| field(&row, "item_code"));
        let warehouse = Some(args.warehouse.as_str())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| field(&row, "warehouse"));
        let company = store::get(ctx.store, "Warehouse", warehouse)?
            .map(|w| text(&w, "company").to_string())
            .unwrap_or_default();
        let entry = json!({"based_on": "Item and Warehouse", "item_code": item, "warehouse": warehouse,
            "company": company, "posting_date": row.get("posting_date"),
            "posting_time": row.get("posting_time"), "allow_negative_stock": 1});
        created.extend(queue_repost(ctx, entry)?);
    }
    Ok(created)
}

/// Stock and Account Value Comparison: Purchase Receipt/Invoice direpost per transaksi, voucher lain per
/// (item, gudang) mulai entri ledger paling awal.
pub fn create_value_reposts(ctx: &mut Ctx<'_>, args: RowArgs) -> Result<Vec<String>> {
    check(ctx, REPOST, Perm::Submit, "")?;
    let rows = list(&args.rows);
    let mut created = Vec::new();
    let mut seen = BTreeSet::new();
    // (item, gudang) -> (waktu, tanggal, jam)
    let mut earliest: BTreeMap<(String, String), (String, Value, Value)> = BTreeMap::new();
    for row in &rows {
        let (voucher_type, voucher_no) = (field(row, "voucher_type"), field(row, "voucher_no"));
        if matches!(voucher_type, "Purchase Receipt" | "Purchase Invoice") {
            if voucher_type == "Purchase Invoice"
                && !store::get(ctx.store, voucher_type, voucher_no)?.is_some_and(|d| flag(&d, "update_stock"))
            {
                continue;
            }
            if seen.insert((voucher_type.to_string(), voucher_no.to_string())) {
                let entry = json!({"based_on": "Transaction", "voucher_type": voucher_type,
                    "voucher_no": voucher_no, "posting_date": row.get("posting_date"),
                    "posting_time": row.get("posting_time"), "company": args.company,
                    "allow_negative_stock": 1, "recalculate_valuation_rate": 1});
                created.extend(queue_repost(ctx, entry)?);
            }
            continue;
        }
        for sle in ledger_of(ctx, "", voucher_no)? {
            let key = (
                text(&sle, "item_code").to_string(),
                text(&sle, "warehouse").to_string(),
            );
            let at = text(&sle, "posting_datetime").to_string();
            let found = (
                at.clone(),
                sle.get("posting_date").cloned().unwrap_or(Value::Null),
                sle.get("posting_time").cloned().unwrap_or(Value::Null),
            );
            let entry = earliest.entry(key).or_insert_with(|| found.clone());
            if at < entry.0 {
                *entry = found;
            }
        }
    }
    for ((item, warehouse), (_, date, time)) in earliest {
        let entry = json!({"based_on": "Item and Warehouse", "item_code": item, "warehouse": warehouse,
            "posting_date": date, "posting_time": time, "company": args.company, "allow_negative_stock": 1});
        created.extend(queue_repost(ctx, entry)?);
    }
    Ok(created)
}

/// Repost jurnal saja untuk voucher yang dipilih (khusus Accounts Manager). Periode tertutup ditolak oleh
/// posting GL saat antrean dikerjakan.
pub fn create_gl_reposts(ctx: &mut Ctx<'_>, args: RowArgs) -> Result<Vec<String>> {
    only_for(ctx, &["Accounts Manager"])?;
    let rows = list(&args.rows);
    if rows.is_empty() {
        return throw("Please select rows to create GL Reposting Entries");
    }
    let mut created = Vec::new();
    for row in &rows {
        let (voucher_type, voucher_no) = (field(row, "voucher_type"), field(row, "voucher_no"));
        let Some(first) = ledger_of(ctx, voucher_type, voucher_no)?.into_iter().next() else {
            continue;
        };
        if text(&first, "company") != args.company
            || (!args.from_date.is_empty()
                && text(&first, "posting_date").get(..10) < args.from_date.get(..10))
        {
            continue;
        }
        let entry = json!({"based_on": "Transaction", "voucher_type": voucher_type, "voucher_no": voucher_no,
            "posting_date": first.get("posting_date"), "posting_time": first.get("posting_time"),
            "company": args.company, "repost_only_accounting_ledgers": 1});
        created.extend(queue_repost(ctx, entry)?);
    }
    Ok(created)
}

/// Stock Ledger Entries of Cancelled Vouchers: batalkan entri dan bundle yang tertinggal, lalu nilai ulang.
/// Mengembalikan voucher yang diperbaiki.
pub fn fix_uncancelled_entries(ctx: &mut Ctx<'_>, args: RowArgs) -> Result<Vec<String>> {
    only_for(ctx, &["Stock Manager", "System Manager"])?;
    let vouchers: BTreeSet<(String, String)> = list(&args.rows)
        .iter()
        .map(|r| {
            (
                field(r, "voucher_type").to_string(),
                field(r, "voucher_no").to_string(),
            )
        })
        .collect();
    let mut fixed = Vec::new();
    for (voucher_type, voucher_no) in vouchers {
        let cancelled = ctx.registry.has(&voucher_type)
            && store::get(ctx.store, &voucher_type, &voucher_no)?
                .is_some_and(|d| d.get("docstatus").map_or(0, |v| cint(v, 0)) == 2);
        if !cancelled {
            continue;
        }
        check(ctx, &voucher_type, Perm::Read, &voucher_no)?;
        let entries = ledger_of(ctx, &voucher_type, &voucher_no)?;
        if entries.is_empty() {
            continue;
        }
        let mut targets = Vec::new();
        for entry in &entries {
            store::set_value(
                ctx.store,
                SLE,
                text(entry, "name"),
                &[("is_cancelled", Value::from(1))],
            )?;
            let bundle = text(entry, "serial_and_batch_bundle");
            if !bundle.is_empty() {
                let cancel = [("is_cancelled", Value::from(1))];
                store::set_value(ctx.store, "Serial and Batch Bundle", bundle, &cancel)?;
                for line in erp_stock_core::bundle::entries_of(ctx, bundle)? {
                    store::set_value(ctx.store, "Serial and Batch Entry", text(&line, "name"), &cancel)?;
                }
            }
            targets.push((
                text(entry, "item_code").to_string(),
                text(entry, "warehouse").to_string(),
                text(entry, "company").to_string(),
                text(entry, "posting_datetime").to_string(),
            ));
        }
        repost_stock(ctx, &targets, true)?;
        fixed.push(voucher_no);
    }
    Ok(fixed)
}

/// Stock Qty vs Batch Qty: `Batch.batch_qty` disamakan dengan ledger.
pub fn update_batch_qty(ctx: &mut Ctx<'_>, args: RowArgs) -> Result<()> {
    check(ctx, "Batch", Perm::Write, "")?;
    let now = ctx.now();
    for row in list(&args.rows) {
        let (batch, item) = (field(&row, "batch"), field(&row, "item_code"));
        let mut warehouses = Vec::new();
        for entry in ctx
            .store
            .find("Serial and Batch Entry", &[("batch_no", Value::from(batch))])?
        {
            let warehouse = text(&entry, "warehouse").to_string();
            if !warehouses.contains(&warehouse) {
                warehouses.push(warehouse);
            }
        }
        let mut total = 0.0;
        for warehouse in warehouses {
            total += available_batches(ctx, item, &warehouse, now)?
                .into_iter()
                .find(|(name, _)| name == batch)
                .map_or(0.0, |(_, qty)| qty);
        }
        store::set_value(ctx.store, "Batch", batch, &[("batch_qty", json!(total))])?;
    }
    Ok(())
}

/// Stock Qty vs Serial No Count: gudang dan status Serial No mengikuti pergerakan bundle terakhirnya.
/// Python mengantre job; di sini langsung dikerjakan. Mengembalikan jumlah Serial No yang diubah.
pub fn sync_serial_no_status(ctx: &mut Ctx<'_>, args: RowArgs) -> Result<usize> {
    check(ctx, "Serial No", Perm::Write, "")?;
    let Some(warehouse) = store::get(ctx.store, "Warehouse", &args.warehouse)? else {
        return throw(format!("Warehouse {} does not exist", args.warehouse));
    };
    if !args.item_code.is_empty() && store::get(ctx.store, "Item", &args.item_code)?.is_none() {
        return throw(format!("Item {} does not exist", args.item_code));
    }
    let warehouses = if flag(&warehouse, "is_group") {
        child_warehouses(ctx, &args.warehouse)?
    } else {
        vec![args.warehouse.clone()]
    };
    let mut filters = vec![("has_serial_no", Value::from(1))];
    if !args.item_code.is_empty() {
        filters.push(("name", Value::from(args.item_code.as_str())));
    }
    let mut changed = 0;
    for item in ctx.store.find("Item", &filters)? {
        let code = Value::from(text(&item, "name"));
        let filters = [("item_code", code), ("is_cancelled", Value::from(0))];
        // pergerakan terakhir per Serial No: (waktu, dibuat) -> (qty, gudang)
        let mut last: BTreeMap<String, ((String, String), f64, String)> = BTreeMap::new();
        for entry in ctx.store.find("Serial and Batch Entry", &filters)? {
            let serial = text(&entry, "serial_no");
            if serial.is_empty() {
                continue;
            }
            let at = (
                text(&entry, "posting_datetime").to_string(),
                text(&entry, "creation").to_string(),
            );
            if last.get(serial).is_none_or(|(seen, _, _)| at >= *seen) {
                let place = text(&entry, "warehouse").to_string();
                last.insert(serial.to_string(), (at, number(&entry, "qty"), place));
            }
        }
        for (serial, (_, qty, place)) in last {
            let Some(row) = store::get(ctx.store, "Serial No", &serial)? else {
                continue;
            };
            let here = warehouses.iter().any(|w| w == text(&row, "warehouse"));
            let active = matches!(text(&row, "status"), "Active" | "Expired");
            let inside = qty > 0.0 && warehouses.contains(&place);
            let values = if inside && !(active && text(&row, "warehouse") == place) {
                [
                    ("warehouse", Value::from(place)),
                    ("status", Value::from("Active")),
                ]
            } else if here && active && !(qty > 0.0 && text(&row, "warehouse") == place) {
                let (place, status) = if qty > 0.0 {
                    (Value::from(place), "Active")
                } else {
                    (Value::Null, "Delivered")
                };
                [("warehouse", place), ("status", Value::from(status))]
            } else {
                continue;
            };
            store::set_value(ctx.store, "Serial No", &serial, &values)?;
            changed += 1;
        }
    }
    Ok(changed)
}

/// Argumen tanpa isi.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct NoArgs {}

/// `convert_to_item_wh_reposting`: antrean per transaksi diganti antrean per (item, gudang).
pub fn convert_to_item_wh_reposting(ctx: &mut Ctx<'_>, _args: NoArgs) -> Result<Vec<String>> {
    const SETTINGS: &str = "Stock Reposting Settings";
    check(ctx, SETTINGS, Perm::Write, "")?;
    let filters = [
        ("docstatus", Value::from(1)),
        ("based_on", Value::from("Transaction")),
    ];
    let mut pending = ctx.store.find(REPOST, &filters)?;
    pending.retain(|r| matches!(text(r, "status"), "Queued" | "In Progress"));
    let mut earliest: BTreeMap<(String, String), (String, String)> = BTreeMap::new();
    for row in &pending {
        for sle in ledger_of(ctx, "", text(row, "voucher_no"))? {
            let key = (
                text(&sle, "item_code").to_string(),
                text(&sle, "warehouse").to_string(),
            );
            let date = text(&sle, "posting_date").to_string();
            let company = text(&sle, "company").to_string();
            let entry = earliest.entry(key).or_insert_with(|| (date.clone(), company));
            if date < entry.0 {
                entry.0 = date;
            }
        }
    }
    let mut created = Vec::new();
    for ((item, warehouse), (date, company)) in earliest {
        let entry = json!({"based_on": "Item and Warehouse", "item_code": item, "warehouse": warehouse,
            "posting_date": date, "posting_time": "00:00:00", "company": company,
            "allow_negative_stock": 1});
        created.extend(queue_repost(ctx, entry)?);
    }
    for row in &pending {
        store::set_value(
            ctx.store,
            REPOST,
            text(row, "name"),
            &[("status", Value::from("Skipped"))],
        )?;
    }
    frappe_core::single::set_value(ctx, SETTINGS, &[("item_based_reposting", json!(1))])?;
    Ok(created)
}

// ------------------------------------------------------------------------------------ Landed Cost Voucher

/// Argumen endpoint Landed Cost Voucher.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct VoucherArgs {
    #[serde(default, alias = "docs")]
    doc: Value,
    #[serde(default)]
    receipt_document_type: String,
    #[serde(default)]
    receipt_document: String,
    #[serde(default)]
    vendor_invoice: String,
    #[serde(default)]
    company: String,
    #[serde(default)]
    txt: String,
    #[serde(default)]
    filters: Value,
}

/// `get_items_from_purchase_receipts`: baris item diisi dari Purchase Receipt pada dokumen yang dikirim.
pub fn get_items_from_purchase_receipts(ctx: &mut Ctx<'_>, args: VoucherArgs) -> Result<Value> {
    check(ctx, "Landed Cost Voucher", Perm::Write, "")?;
    let mut voucher: LandedCostVoucher = serde_json::from_value(parsed(&args.doc))?;
    for receipt in &voucher.purchase_receipts {
        let (doctype, name) = (
            receipt.receipt_document_type.as_deref().unwrap_or(""),
            receipt.receipt_document.as_deref().unwrap_or(""),
        );
        if !doctype.is_empty() && !name.is_empty() {
            check(ctx, doctype, Perm::Read, name)?;
        }
    }
    voucher.get_items_from_purchase_receipts(ctx)?;
    Ok(serde_json::to_value(&voucher)?)
}

/// `get_receipt_document_details`: supplier, tanggal, dan total dokumen penerimaan.
pub fn get_receipt_document_details(ctx: &mut Ctx<'_>, args: VoucherArgs) -> Result<Value> {
    let doctype = args.receipt_document_type.as_str();
    let total = match doctype {
        "Purchase Invoice" | "Purchase Receipt" => "base_grand_total",
        "Subcontracting Receipt" => "total",
        "Stock Entry" => "total_incoming_value",
        _ => return throw(format!("Invalid Receipt Document Type {doctype}")),
    };
    check(ctx, doctype, Perm::Read, &args.receipt_document)?;
    let Some(row) = store::get(ctx.store, doctype, &args.receipt_document)? else {
        return Ok(Value::Null);
    };
    let value = |key: &str| row.get(key).cloned().unwrap_or(Value::Null);
    let mut out = Row::new();
    if doctype != "Stock Entry" {
        out.insert("supplier".into(), value("supplier"));
        out.insert("posting_date".into(), value("posting_date"));
    }
    out.insert("grand_total".into(), value(total));
    Ok(Value::Object(out))
}

fn unclaimed(invoice: &Row) -> f64 {
    number(invoice, "base_total") - number(invoice, "claimed_landed_cost_amount")
}

/// `get_vendor_invoice_amount`: nilai Purchase Invoice jasa yang belum diklaim.
pub fn get_vendor_invoice_amount(ctx: &mut Ctx<'_>, args: VoucherArgs) -> Result<Value> {
    check(ctx, "Purchase Invoice", Perm::Read, &args.vendor_invoice)?;
    let invoice = store::get(ctx.store, "Purchase Invoice", &args.vendor_invoice)?.unwrap_or_default();
    let company = text(&invoice, "company");
    if !args.company.is_empty() && company != args.company {
        return Ok(json!({"amount": 0.0}));
    }
    Ok(json!({"amount": unclaimed(&invoice)}))
}

/// `get_vendor_invoices`: Purchase Invoice jasa (tanpa item stok) yang masih punya sisa klaim.
pub fn get_vendor_invoices(ctx: &mut Ctx<'_>, args: VoucherArgs) -> Result<Vec<Value>> {
    if !ctx.registry.has("Purchase Invoice") {
        return Ok(Vec::new());
    }
    let ignore = ctx.flags.ignore_permissions;
    if !ignore && !permissions::has_permission(ctx, "Purchase Invoice", Perm::Read, None)? {
        return Ok(Vec::new());
    }
    let filters = parsed(&args.filters);
    let company = field(&filters, "company").to_string();
    let wanted = field(&filters, "name").to_string();
    let query = [("docstatus", Value::from(1)), ("company", Value::from(company))];
    let txt = args.txt.to_lowercase();
    let mut found = Vec::new();
    for invoice in permissions::get_list(ctx, "Purchase Invoice", &query)? {
        let name = text(&invoice, "name").to_string();
        if flag(&invoice, "is_subcontracted")
            || flag(&invoice, "is_return")
            || flag(&invoice, "update_stock")
            || unclaimed(&invoice) <= 0.0
            || !name.to_lowercase().contains(&txt)
            || (!wanted.is_empty() && name != wanted)
        {
            continue;
        }
        let mut service = false;
        for line in ctx
            .store
            .find("Purchase Invoice Item", &[("parent", Value::from(name.as_str()))])?
        {
            let item = store::get(ctx.store, "Item", text(&line, "item_code"))?;
            service |= item.is_some_and(|i| !flag(&i, "is_stock_item"));
        }
        if service {
            found.push(json!([name, unclaimed(&invoice)]));
        }
    }
    Ok(found)
}

// ---------------------------------------------------------------------------------------- Product Bundle

/// Argumen `get_items_from_product_bundle`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct BundleArgs {
    row: Value,
}

/// `get_items_from_product_bundle`: detail item setiap komponen Product Bundle.
pub fn get_items_from_product_bundle(ctx: &mut Ctx<'_>, args: BundleArgs) -> Result<Vec<Value>> {
    if !ctx.registry.has("Product Bundle") {
        return Ok(Vec::new());
    }
    let row = parsed(&args.row);
    let mut name = field(&row, "product_bundle").to_string();
    if name.is_empty() {
        let filters = [
            ("new_item_code", Value::from(field(&row, "item_code"))),
            ("docstatus", Value::from(1)),
            ("disabled", Value::from(0)),
        ];
        name = ctx
            .store
            .find("Product Bundle", &filters)?
            .first()
            .map(|b| text(b, "name").to_string())
            .unwrap_or_default();
        if name.is_empty() {
            return Ok(Vec::new());
        }
        check(ctx, "Product Bundle", Perm::Read, &name)?;
    } else {
        check(ctx, "Product Bundle", Perm::Read, &name)?;
        let bundle = store::get(ctx.store, "Product Bundle", &name)?;
        if !bundle
            .as_ref()
            .is_some_and(|b| b.get("docstatus").map_or(0, |v| cint(v, 0)) == 1)
        {
            return throw(format!("Product Bundle {name} is not submitted"));
        }
        if bundle.is_some_and(|b| flag(&b, "disabled")) {
            return throw(format!(
                "Product Bundle {name} is disabled and cannot be used in transactions."
            ));
        }
    }
    let mut lines = ctx
        .store
        .find("Product Bundle Item", &[("parent", Value::from(name.as_str()))])?;
    lines.sort_by_key(|r| r.get("idx").map_or(0, |v| cint(v, 0)));
    let company = store::get(ctx.store, "Company", field(&row, "company"))?.unwrap_or_default();
    let quantity = row.get("quantity").map(flt).unwrap_or_default();
    let quantity: f64 = quantity.to_string().parse().unwrap_or(0.0);
    let mut out = Vec::new();
    for line in lines {
        let code = text(&line, "item_code").to_string();
        let mut factor = engine::get_conversion_factor(ctx, &code, text(&line, "uom"), false)?;
        if factor == 0.0 {
            factor = 1.0;
        }
        let mut args = row.clone();
        args["item_code"] = json!(code);
        args["qty"] = json!(quantity * number(&line, "qty") * factor);
        args["conversion_rate"] = json!(1);
        args["currency"] = json!(text(&company, "default_currency"));
        out.push(engine::get_item_details(ctx, &args, None, true)?);
    }
    Ok(out)
}

// ------------------------------------------------------------------------------------- make_stock_entry

/// Argumen `stock_entry_utils.make_stock_entry`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct MakeEntryArgs {
    item_code: String,
    qty: Value,
    #[serde(default)]
    company: String,
    #[serde(default, alias = "source")]
    from_warehouse: String,
    #[serde(default, alias = "target")]
    to_warehouse: String,
    #[serde(default, alias = "basic_rate")]
    rate: Value,
    #[serde(default)]
    serial_no: String,
    #[serde(default)]
    batch_no: String,
    #[serde(default)]
    posting_date: String,
    #[serde(default)]
    posting_time: String,
    #[serde(default)]
    purpose: String,
    #[serde(default)]
    do_not_save: Value,
    #[serde(default)]
    do_not_submit: Value,
}

/// `stock_entry_utils.make_stock_entry`: Stock Entry satu baris, disimpan dan disubmit kecuali diminta lain.
pub fn make_stock_entry(ctx: &mut Ctx<'_>, args: MakeEntryArgs) -> Result<Value> {
    check(ctx, "Stock Entry", Perm::Create, "")?;
    let (source, target) = (args.from_warehouse.as_str(), args.to_warehouse.as_str());
    let purpose = match (args.purpose.as_str(), source.is_empty(), target.is_empty()) {
        ("", false, false) => "Material Transfer",
        ("", false, true) => "Material Issue",
        ("", true, _) => "Material Receipt",
        (given, _, _) => given,
    };
    let mut company = args.company.clone();
    if company.is_empty() {
        let warehouse = if source.is_empty() { target } else { source };
        company = store::get(ctx.store, "Warehouse", warehouse)?
            .map(|w| text(&w, "company").to_string())
            .unwrap_or_default();
    }
    let decimal = |value: &Value| -> f64 { flt(value).to_string().parse().unwrap_or(0.0) };
    let optional = |value: &str| (!value.is_empty()).then(|| value.to_string());
    let mut doc = json!({
        "purpose": purpose,
        "stock_entry_type": purpose,
        "company": company,
        "naming_series": "MAT-STE-.YYYY.-",
        "items": [{
            "item_code": args.item_code,
            "s_warehouse": optional(source),
            "t_warehouse": optional(target),
            "qty": decimal(&args.qty),
            "basic_rate": decimal(&args.rate),
            "conversion_factor": 1,
            "transfer_qty": decimal(&args.qty),
            "serial_no": optional(&args.serial_no),
            "batch_no": optional(&args.batch_no),
        }],
    });
    if !args.posting_date.is_empty() || !args.posting_time.is_empty() {
        doc["set_posting_time"] = json!(1);
        doc["posting_date"] = match optional(&args.posting_date) {
            Some(date) => json!(date),
            None => json!(ctx.now().date()),
        };
        if let Some(time) = optional(&args.posting_time) {
            doc["posting_time"] = json!(time);
        }
    }
    let mut entry: StockEntry = serde_json::from_value(doc)?;
    if cint(&args.do_not_save, 0) == 0 {
        document::insert(ctx, &mut entry)?;
        if cint(&args.do_not_submit, 0) == 0 {
            document::submit(ctx, &mut entry)?;
        }
    }
    Ok(serde_json::to_value(&entry)?)
}

/// Mendaftarkan endpoint di berkas ini.
pub fn register(reg: &mut Registry) -> &mut Registry {
    macro_rules! endpoint {
        ($($path:literal => $function:ident),+ $(,)?) => {
            $(reg.whitelist(concat!("erpnext.stock.", $path), Method::new($function));)+
        };
    }
    endpoint!(
        "doctype.bin.bin.recalculate_values" => recalculate_values,
        "report.stock_ledger_invariant_check.stock_ledger_invariant_check.create_reposting_entries"
            => create_invariant_reposts,
        "report.stock_and_account_value_comparison.stock_and_account_value_comparison.create_reposting_entries"
            => create_value_reposts,
        "report.stock_and_account_value_comparison.stock_and_account_value_comparison\
         .create_gl_reposting_entries" => create_gl_reposts,
        "report.stock_ledger_entries_of_cancelled_vouchers.stock_ledger_entries_of_cancelled_vouchers\
         .fix_uncancelled_entries" => fix_uncancelled_entries,
        "report.stock_qty_vs_batch_qty.stock_qty_vs_batch_qty.update_batch_qty" => update_batch_qty,
        "report.stock_qty_vs_serial_no_count.stock_qty_vs_serial_no_count.sync_serial_no_status"
            => sync_serial_no_status,
        "doctype.stock_reposting_settings.stock_reposting_settings.convert_to_item_wh_reposting"
            => convert_to_item_wh_reposting,
        "doctype.landed_cost_voucher.landed_cost_voucher.get_items_from_purchase_receipts"
            => get_items_from_purchase_receipts,
        "doctype.landed_cost_voucher.landed_cost_voucher.get_receipt_document_details"
            => get_receipt_document_details,
        "doctype.landed_cost_voucher.landed_cost_voucher.get_vendor_invoice_amount"
            => get_vendor_invoice_amount,
        "doctype.landed_cost_voucher.landed_cost_voucher.get_vendor_invoices" => get_vendor_invoices,
        "doctype.packed_item.packed_item.get_items_from_product_bundle" => get_items_from_product_bundle,
        "doctype.stock_entry.stock_entry_utils.make_stock_entry" => make_stock_entry,
    );
    reg
}
