//! Endpoint dokumen transaksi Stock (STK-09): tutup/buka Delivery Note dan Purchase Receipt, Material Request per
//! supplier, pengisian Stock Reconciliation, detail baris Stock Entry, dan pencarian Quality Inspection.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use erp_stock_core::bundle::{available_batches, available_serials};
use erp_stock_core::ledger::{balance_at, posting_datetime};
use erp_stock_core::utils::child_warehouses;
use erp_transactions::get_item_details::get_conversion_factor;
use frappe_core::meta::chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::num::{cint, flt};
use frappe_core::permissions::{self, Perm};
use frappe_core::resource::create_doc;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Registry, Result, document};

use crate::endpoints::{IncomingArgs, check_company, check_warehouse_company, get_incoming_rate};
use crate::mappers::{make_purchase_order, make_stock_entry};
use crate::pick_list::held as pick_list_holds;
use crate::reports::{flag, text};
use crate::{LandedCostVoucher, StockReconciliation};

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

fn check(ctx: &mut Ctx<'_>, doctype: &str, ptype: Perm, doc: Option<&Row>) -> Result<()> {
    if ctx.flags.ignore_permissions {
        return Ok(());
    }
    permissions::check(ctx, doctype, ptype, doc)
}

/// Izin pada satu dokumen bernama.
fn check_named(ctx: &mut Ctx<'_>, doctype: &str, name: &str, ptype: Perm) -> Result<Row> {
    let Some(row) = store::get(ctx.store, doctype, name)? else {
        return Err(Error::not_found(doctype, name));
    };
    check(ctx, doctype, ptype, Some(&row))?;
    Ok(row)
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

fn rows_of(ctx: &mut Ctx<'_>, child: &str, parent: &str) -> Result<Vec<Row>> {
    if !ctx.registry.has(child) {
        return Ok(Vec::new());
    }
    let mut rows = ctx.store.find(child, &[("parent", Value::from(parent))])?;
    rows.sort_by_key(|r| r.get("idx").map_or(0, |v| cint(v, 0)));
    Ok(rows)
}

// ---------------------------------------------------------------------------------------------- status

/// Argumen `update_delivery_note_status` / `update_purchase_receipt_status`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct StatusArgs {
    docname: String,
    status: String,
}

/// Status menurut `status_map` setelah dokumen tidak lagi `Closed`.
fn billing_status(doctype: &str, doc: &Row) -> &'static str {
    let billed = number(doc, "per_billed");
    let returned = number(doc, "per_returned") >= 100.0;
    let is_return = flag(doc, "is_return") && billed == 0.0;
    let receipt = doctype == "Purchase Receipt";
    let completed = billed >= 100.0
        || (receipt && number(doc, "grand_total") == 0.0 && !returned && !flag(doc, "is_return"));
    let partly = if receipt {
        "Partly Billed"
    } else {
        "Partially Billed"
    };
    // urutan `status_map` dibalik: aturan yang ditulis paling akhir menang
    if receipt && completed {
        "Completed"
    } else if returned {
        "Return Issued"
    } else if is_return {
        "Return"
    } else if completed {
        "Completed"
    } else if billed > 0.0 {
        partly
    } else {
        "To Bill"
    }
}

fn update_status(ctx: &mut Ctx<'_>, doctype: &str, args: &StatusArgs) -> Result<()> {
    let doc = check_named(ctx, doctype, &args.docname, Perm::Submit)?;
    if doc.get("docstatus").map_or(0, |v| cint(v, 0)) != 1 {
        return throw(format!("Only a submitted {doctype} can be closed or reopened"));
    }
    let status = if args.status == "Closed" {
        "Closed"
    } else {
        if text(&doc, "status") == "Closed" {
            let rows = rows_of(ctx, &format!("{doctype} Item"), &args.docname)?;
            if !rows.is_empty() && rows.iter().all(|r| flag(r, "closed")) {
                return throw(format!(
                    "Every row of {} is closed. Reopen the rows you need instead, using Reopen Items.",
                    args.docname
                ));
            }
        }
        billing_status(doctype, &doc)
    };
    store::set_value(
        ctx.store,
        doctype,
        &args.docname,
        &[("status", Value::from(status))],
    )
}

/// `update_delivery_note_status`.
pub fn update_delivery_note_status(ctx: &mut Ctx<'_>, args: StatusArgs) -> Result<()> {
    update_status(ctx, "Delivery Note", &args)
}

/// `update_purchase_receipt_status`.
pub fn update_purchase_receipt_status(ctx: &mut Ctx<'_>, args: StatusArgs) -> Result<()> {
    update_status(ctx, "Purchase Receipt", &args)
}

// ---------------------------------------------------------------------------- Material Request per supplier

/// Argumen yang menunjuk satu Material Request.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct RequestArgs {
    source_name: String,
    #[serde(default)]
    filtered_children: Value,
    #[serde(default)]
    item_suppliers: Value,
    #[serde(default)]
    in_transit_warehouse: String,
}

/// `get_default_supplier`: Item Default milik Item, lalu Item Group, lalu Brand.
fn default_supplier(ctx: &mut Ctx<'_>, item_code: &str, company: &str) -> Result<Option<String>> {
    let item = store::get(ctx.store, "Item", item_code)?.unwrap_or_default();
    let sources = [
        ("Item", item_code.to_string()),
        ("Item Group", text(&item, "item_group").to_string()),
        ("Brand", text(&item, "brand").to_string()),
    ];
    for (parenttype, parent) in sources {
        if parent.is_empty() || !ctx.registry.has("Item Default") {
            continue;
        }
        let filters = [
            ("parent", Value::from(parent.as_str())),
            ("parenttype", Value::from(parenttype)),
            ("company", Value::from(company)),
        ];
        let supplier = ctx
            .store
            .find("Item Default", &filters)?
            .iter()
            .map(|d| text(d, "default_supplier").to_string())
            .find(|s| !s.is_empty());
        if supplier.is_some() {
            return Ok(supplier);
        }
    }
    Ok(None)
}

/// `get_item_default_suppliers`: baris yang masih kurang dipesan beserta supplier defaultnya.
pub fn get_item_default_suppliers(ctx: &mut Ctx<'_>, args: RequestArgs) -> Result<Vec<Value>> {
    let request = check_named(ctx, "Material Request", &args.source_name, Perm::Read)?;
    let filtered: Vec<String> = parsed(&args.filtered_children)
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    let company = text(&request, "company").to_string();
    let mut items = Vec::new();
    for item in rows_of(ctx, "Material Request Item", &args.source_name)? {
        let name = text(&item, "name");
        if !filtered.is_empty() && !filtered.iter().any(|f| f == name) {
            continue;
        }
        let ordered = match number(&item, "ordered_qty") {
            0.0 => number(&item, "received_qty"),
            ordered => ordered,
        };
        if ordered >= number(&item, "stock_qty") {
            continue;
        }
        let factor = match number(&item, "conversion_factor") {
            0.0 => 1.0,
            factor => factor,
        };
        let code = text(&item, "item_code");
        let supplier = default_supplier(ctx, code, &company)?;
        items.push(json!({
            "material_request_item": name,
            "item_code": code,
            "item_name": text(&item, "item_name"),
            "pending_qty": (number(&item, "stock_qty") - ordered) / factor,
            "uom": text(&item, "uom"),
            "supplier": supplier,
        }));
    }
    Ok(items)
}

/// `make_purchase_orders_by_supplier`: satu draft Purchase Order per supplier.
pub fn make_purchase_orders_by_supplier(ctx: &mut Ctx<'_>, args: RequestArgs) -> Result<Vec<String>> {
    let chosen = parsed(&args.item_suppliers);
    let chosen = chosen.as_array().cloned().unwrap_or_default();
    if chosen.is_empty() {
        return throw("Select at least one Item");
    }
    let pending = get_item_default_suppliers(
        ctx,
        RequestArgs {
            source_name: args.source_name.clone(),
            ..RequestArgs::default()
        },
    )?;
    let mut seen = HashSet::new();
    let mut by_supplier: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    for row in &chosen {
        let get = |key: &str| row.get(key).and_then(Value::as_str).unwrap_or("");
        let (request_item, item_code, supplier) =
            (get("material_request_item"), get("item_code"), get("supplier"));
        if !seen.insert(request_item.to_string()) {
            return throw(format!("Item {item_code} cannot be ordered more than once"));
        }
        if supplier.is_empty() {
            return throw(format!("Select a Supplier for Item {item_code}"));
        }
        let found = pending
            .iter()
            .find(|p| p["material_request_item"] == request_item);
        let limit = found.and_then(|p| p["pending_qty"].as_f64()).unwrap_or(0.0);
        let uom = found.and_then(|p| p["uom"].as_str()).unwrap_or("");
        let qty = row.get("qty").map(flt).and_then(|v| v.to_string().parse().ok());
        let qty: f64 = qty.unwrap_or(0.0);
        if qty <= 0.0 || qty > limit {
            return throw(format!(
                "Quantity for Item {item_code} must be greater than zero and cannot exceed {limit} {uom}"
            ));
        }
        by_supplier
            .entry(supplier.to_string())
            .or_default()
            .insert(request_item.to_string(), qty);
    }
    let today = ctx.now().date().format("%Y-%m-%d").to_string();
    let mut orders = Vec::new();
    for (supplier, wanted) in by_supplier {
        let mut order = make_purchase_order(ctx, &args.source_name, Some(&supplier))?;
        let mut items = Vec::new();
        for item in order.get("items").and_then(Value::as_array).into_iter().flatten() {
            let Some(mut item) = item.as_object().cloned() else {
                continue;
            };
            let Some(qty) = wanted.get(text(&item, "material_request_item")) else {
                continue;
            };
            let factor = match number(&item, "conversion_factor") {
                0.0 => 1.0,
                factor => factor,
            };
            item.insert("qty".into(), json!(qty));
            item.insert("stock_qty".into(), json!(qty * factor));
            if text(&item, "schedule_date").is_empty() {
                item.insert("schedule_date".into(), Value::from(today.as_str()));
            }
            item.insert("idx".into(), Value::from(items.len() as u64 + 1));
            items.push(Value::Object(item));
        }
        order.insert("items".into(), Value::Array(items));
        order.remove("docstatus");
        let saved = create_doc(ctx, "Purchase Order", order)?;
        orders.push(text(&saved, "name").to_string());
    }
    Ok(orders)
}

/// `make_in_transit_stock_entry`.
pub fn make_in_transit_stock_entry(ctx: &mut Ctx<'_>, args: RequestArgs) -> Result<Row> {
    let mut entry = make_stock_entry(ctx, &args.source_name)?;
    let warehouse = Value::from(args.in_transit_warehouse.as_str());
    entry.insert("add_to_transit".into(), Value::from(1));
    entry.insert("to_warehouse".into(), warehouse.clone());
    if let Some(Value::Array(items)) = entry.get_mut("items") {
        for item in items.iter_mut().filter_map(Value::as_object_mut) {
            item.insert("t_warehouse".into(), warehouse.clone());
        }
    }
    Ok(entry)
}

/// Argumen pencarian link.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct QueryArgs {
    #[serde(default)]
    txt: String,
    #[serde(default)]
    start: Value,
    #[serde(default)]
    page_len: Value,
    #[serde(default)]
    filters: Value,
    #[serde(default)]
    supplier: String,
}

impl QueryArgs {
    fn filter(&self, key: &str) -> String {
        parsed(&self.filters)
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    }

    fn matches(&self, value: &str) -> bool {
        value.to_lowercase().contains(&self.txt.to_lowercase())
    }

    fn page<T>(&self, items: Vec<T>) -> Vec<T> {
        let start = usize::try_from(cint(&self.start, 0)).unwrap_or(0);
        let length = usize::try_from(cint(&self.page_len, 20)).unwrap_or(20);
        items.into_iter().skip(start).take(length).collect()
    }
}

/// `get_items_based_on_default_supplier`.
pub fn get_items_based_on_default_supplier(ctx: &mut Ctx<'_>, args: QueryArgs) -> Result<Vec<String>> {
    check(ctx, "Item", Perm::Select, None)?;
    if !ctx.registry.has("Item Default") {
        return Ok(Vec::new());
    }
    let filters = [
        ("default_supplier", Value::from(args.supplier.as_str())),
        ("parenttype", Value::from("Item")),
    ];
    let wanted: Vec<String> = ctx
        .store
        .find("Item Default", &filters)?
        .iter()
        .map(|d| text(d, "parent").to_string())
        .collect();
    let permitted: HashSet<String> = permissions::get_list(ctx, "Item", &[])?
        .iter()
        .map(|i| text(i, "name").to_string())
        .collect();
    let mut seen = HashSet::new();
    Ok(wanted
        .into_iter()
        .filter(|name| permitted.contains(name) && seen.insert(name.clone()))
        .collect())
}

/// `get_material_requests_based_on_supplier`: baris `[nama, tanggal, company]`.
pub fn get_material_requests_based_on_supplier(
    ctx: &mut Ctx<'_>,
    args: QueryArgs,
) -> Result<Vec<[String; 3]>> {
    let supplier = args.filter("supplier");
    let items = get_items_based_on_default_supplier(
        ctx,
        QueryArgs {
            supplier: supplier.clone(),
            ..QueryArgs::default()
        },
    )?;
    if items.is_empty() {
        return throw(format!("{supplier} is not the default supplier for any items."));
    }
    let company = args.filter("company");
    let dates: Vec<String> = parsed(&args.filters)
        .get("transaction_date")
        .and_then(|v| v.get(1))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    let filters = [
        ("docstatus", Value::from(1)),
        ("material_request_type", Value::from("Purchase")),
        ("company", Value::from(company.as_str())),
    ];
    let mut found = Vec::new();
    for request in permissions::get_list(ctx, "Material Request", &filters)? {
        let name = text(&request, "name").to_string();
        let date = text(&request, "transaction_date").to_string();
        let in_period = match dates.as_slice() {
            [from, to] => date >= *from && date <= *to,
            _ => true,
        };
        if number(&request, "per_ordered") >= 99.99
            || text(&request, "status") == "Stopped"
            || !args.matches(&name)
            || !in_period
        {
            continue;
        }
        let wanted = rows_of(ctx, "Material Request Item", &name)?
            .iter()
            .any(|r| items.iter().any(|i| i == text(r, "item_code")));
        if wanted {
            found.push([name, date, company.clone()]);
        }
    }
    found.sort();
    Ok(args.page(found))
}

/// `company_query`.
pub fn company_query(ctx: &mut Ctx<'_>, args: QueryArgs) -> Result<Vec<[String; 1]>> {
    let mut names: Vec<String> = permissions::get_list(ctx, "Company", &[])?
        .iter()
        .map(|c| text(c, "name").to_string())
        .filter(|name| args.matches(name))
        .collect();
    names.sort();
    Ok(args.page(names).into_iter().map(|n| [n]).collect())
}

// --------------------------------------------------------------------------------- Stock Reconciliation

/// `_require_reconciliation_permission`: User Permission yang berlaku untuk Stock Reconciliation.
fn reconciliation_permission(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<()> {
    let rules = permissions::user_permissions(ctx)?;
    let allowed: Vec<&str> = rules
        .get(doctype)
        .into_iter()
        .flatten()
        .filter(|r| r.applicable_for.is_empty() || r.applicable_for == "Stock Reconciliation")
        .map(|r| r.doc.as_str())
        .collect();
    if allowed.is_empty() || allowed.contains(&name) {
        Ok(())
    } else {
        Err(Error::PermissionDenied(format!(
            "No permission for {doctype} {name}"
        )))
    }
}

/// Argumen `get_items`, `get_stock_balance_for`, `get_difference_account`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct ReconciliationArgs {
    #[serde(default)]
    warehouse: String,
    #[serde(default)]
    item_code: String,
    #[serde(default)]
    company: String,
    #[serde(default)]
    posting_date: String,
    #[serde(default)]
    posting_time: String,
    #[serde(default)]
    batch_no: String,
    #[serde(default)]
    purpose: String,
    #[serde(default)]
    ignore_empty_stock: Value,
}

fn moment(ctx: &Ctx<'_>, date: &str, time: &str) -> Result<NaiveDateTime> {
    let now = ctx.now();
    let date = if date.is_empty() {
        now.date()
    } else {
        NaiveDate::parse_from_str(date, "%Y-%m-%d")
            .map_err(|_| Error::validation(format!("Invalid date {date}")))?
    };
    let time = if time.is_empty() {
        now.time()
    } else {
        NaiveTime::parse_from_str(time, "%H:%M:%S%.f")
            .map_err(|_| Error::validation(format!("Invalid time {time}")))?
    };
    Ok(posting_datetime(date, Some(time)))
}

fn serials_in(ctx: &mut Ctx<'_>, item: &str, warehouse: &str, batch: &str) -> Result<String> {
    let serials: Vec<String> = available_serials(ctx, item, warehouse)?
        .into_iter()
        .filter(|s| batch.is_empty() || s.batch_no == batch)
        .map(|s| s.serial_no)
        .collect();
    let mut numbers = Vec::with_capacity(serials.len());
    for serial in serials {
        let number = store::get(ctx.store, "Serial No", &serial)?
            .map(|s| text(&s, "serial_no").to_string())
            .filter(|n| !n.is_empty());
        numbers.push(number.unwrap_or(serial));
    }
    Ok(numbers.join("\n"))
}

/// `get_items_for_stock_reco`: pasangan (item, gudang) dari Bin dan gudang default Item di bawah `warehouse`.
fn reconciliation_pairs(ctx: &mut Ctx<'_>, warehouse: &str, company: &str) -> Result<Vec<(String, String)>> {
    let mut tree = Vec::new();
    for name in child_warehouses(ctx, warehouse)? {
        if store::get(ctx.store, "Warehouse", &name)?.is_some_and(|w| !flag(&w, "is_group")) {
            tree.push(name);
        }
    }
    let mut candidates = Vec::new();
    for name in &tree {
        for bin in ctx
            .store
            .find("Bin", &[("warehouse", Value::from(name.as_str()))])?
        {
            candidates.push((text(&bin, "item_code").to_string(), name.clone()));
        }
    }
    if ctx.registry.has("Item Default") {
        for row in ctx
            .store
            .find("Item Default", &[("company", Value::from(company))])?
        {
            let default = text(&row, "default_warehouse").to_string();
            if tree.contains(&default) {
                candidates.push((text(&row, "parent").to_string(), default));
            }
        }
    }
    let mut seen = HashSet::new();
    let mut pairs = Vec::new();
    for pair in candidates {
        let usable = store::get(ctx.store, "Item", &pair.0)?
            .is_some_and(|i| flag(&i, "is_stock_item") && !flag(&i, "has_variants") && !flag(&i, "disabled"));
        if usable && seen.insert(pair.clone()) {
            pairs.push(pair);
        }
    }
    pairs.sort();
    Ok(pairs)
}

/// `get_items`: isi tabel Stock Reconciliation untuk gudang (dan opsional satu item).
pub fn get_items(ctx: &mut Ctx<'_>, args: ReconciliationArgs) -> Result<Vec<Value>> {
    check(ctx, "Stock Reconciliation", Perm::Write, None)?;
    check(ctx, "Item", Perm::Read, None)?;
    check_named(ctx, "Warehouse", &args.warehouse, Perm::Read)?;
    reconciliation_permission(ctx, "Warehouse", &args.warehouse)?;
    if !args.item_code.is_empty() {
        check_named(ctx, "Item", &args.item_code, Perm::Read)?;
        reconciliation_permission(ctx, "Item", &args.item_code)?;
    }
    let when = moment(ctx, &args.posting_date, &args.posting_time)?;
    let pairs = if args.item_code.is_empty() {
        reconciliation_pairs(ctx, &args.warehouse, &args.company)?
    } else {
        child_warehouses(ctx, &args.warehouse)?
            .into_iter()
            .map(|w| (args.item_code.clone(), w))
            .collect()
    };
    let ignore_empty = cint(&args.ignore_empty_stock, 0) != 0;
    let permitted: HashSet<String> = permissions::get_list(ctx, "Item", &[])?
        .iter()
        .map(|i| text(i, "name").to_string())
        .collect();
    let mut rows = Vec::new();
    for (code, warehouse) in pairs {
        if !permitted.contains(&code) || reconciliation_permission(ctx, "Item", &code).is_err() {
            continue;
        }
        let Some(item) = store::get(ctx.store, "Item", &code)? else {
            continue;
        };
        let balance = balance_at(ctx, &code, &warehouse, when)?;
        let batched = flag(&item, "has_batch_no");
        let batches = if batched {
            available_batches(ctx, &code, &warehouse, when)?
        } else {
            Vec::new()
        };
        let lines: Vec<(String, f64)> = if batches.is_empty() {
            vec![(String::new(), balance.qty)]
        } else {
            batches
        };
        for (batch, qty) in lines {
            if ignore_empty && qty == 0.0 {
                continue;
            }
            let rate = if qty == 0.0 && batched { 0.0 } else { balance.rate };
            let serials = if flag(&item, "has_serial_no") {
                Value::from(serials_in(ctx, &code, &warehouse, &batch)?)
            } else {
                Value::Null
            };
            rows.push(json!({
                "item_code": code,
                "warehouse": warehouse,
                "qty": qty,
                "item_name": text(&item, "item_name"),
                "valuation_rate": rate,
                "current_qty": qty,
                "current_valuation_rate": rate,
                "current_serial_no": serials,
                "serial_no": serials,
                "batch_no": if batch.is_empty() { Value::Null } else { Value::from(batch.as_str()) },
                "stock_uom": text(&item, "stock_uom"),
            }));
        }
    }
    Ok(rows)
}

/// `get_stock_balance_for`: qty, rate, dan nomor seri satu baris Stock Reconciliation.
pub fn get_stock_balance_for(ctx: &mut Ctx<'_>, args: ReconciliationArgs) -> Result<Value> {
    check(ctx, "Stock Reconciliation", Perm::Write, None)?;
    let item = check_named(ctx, "Item", &args.item_code, Perm::Read)?;
    check_named(ctx, "Warehouse", &args.warehouse, Perm::Read)?;
    reconciliation_permission(ctx, "Item", &args.item_code)?;
    reconciliation_permission(ctx, "Warehouse", &args.warehouse)?;
    check_warehouse_company(ctx, &args.warehouse)?;
    check_company(ctx, &args.company)?;
    let serial_fields = frappe_core::single::get_value(ctx, "Stock Settings", "use_serial_batch_fields")?;
    let batched = flag(&item, "has_batch_no");
    if args.batch_no.is_empty() && batched {
        return Ok(
            json!({"qty": 0, "rate": 0, "serial_nos": null, "use_serial_batch_fields": serial_fields}),
        );
    }
    let when = moment(ctx, &args.posting_date, &args.posting_time)?;
    let balance = balance_at(ctx, &args.item_code, &args.warehouse, when)?;
    let qty = if batched {
        available_batches(ctx, &args.item_code, &args.warehouse, when)?
            .into_iter()
            .find(|(batch, _)| *batch == args.batch_no)
            .map_or(0.0, |(_, qty)| qty)
    } else {
        balance.qty
    };
    let serials = if flag(&item, "has_serial_no") {
        Value::from(serials_in(ctx, &args.item_code, &args.warehouse, &args.batch_no)?)
    } else {
        Value::Null
    };
    Ok(json!({"qty": qty, "rate": balance.rate, "serial_nos": serials,
        "use_serial_batch_fields": serial_fields}))
}

/// `get_difference_account`.
pub fn get_difference_account(ctx: &mut Ctx<'_>, args: ReconciliationArgs) -> Result<Value> {
    check(ctx, "Stock Reconciliation", Perm::Read, None)?;
    check_named(ctx, "Company", &args.company, Perm::Select)?;
    reconciliation_permission(ctx, "Company", &args.company)?;
    if matches!(args.purpose.as_str(), "Stock Reconciliation" | "Adjustment Entry") {
        let account = store::get(ctx.store, "Company", &args.company)?
            .map(|c| text(&c, "stock_adjustment_account").to_string())
            .unwrap_or_default();
        if account.is_empty() {
            return throw(format!(
                "Please set Stock Adjustment Account in Company {}",
                args.company
            ));
        }
        return Ok(Value::from(account));
    }
    let filters = [
        ("is_group", Value::from(0)),
        ("company", Value::from(args.company.as_str())),
        ("account_type", Value::from("Temporary")),
    ];
    Ok(ctx
        .store
        .find("Account", &filters)?
        .first()
        .map_or(Value::Null, |a| Value::from(text(a, "name"))))
}

// ------------------------------------------------------------------------------------------ Stock Entry

/// Argumen `get_uom_details` / `get_warehouse_details`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct EntryDetailArgs {
    #[serde(default)]
    item_code: String,
    #[serde(default)]
    uom: String,
    #[serde(default)]
    qty: Value,
    #[serde(default)]
    args: Value,
}

/// `get_uom_details`: faktor konversi dan `transfer_qty`.
pub fn get_uom_details(ctx: &mut Ctx<'_>, args: EntryDetailArgs) -> Result<Value> {
    let factor = get_conversion_factor(ctx, &args.item_code, &args.uom, false)?;
    if factor == 0.0 {
        // tanpa faktor konversi, baris minta UOM diisi ulang
        return Ok(json!({"uom": ""}));
    }
    let qty: f64 = flt(&args.qty).to_string().parse().unwrap_or(0.0);
    Ok(json!({"conversion_factor": factor, "transfer_qty": qty * factor}))
}

/// `get_warehouse_details`: qty dan rate sumber satu baris Stock Entry.
pub fn get_warehouse_details(ctx: &mut Ctx<'_>, args: EntryDetailArgs) -> Result<Value> {
    let inner = parsed(&args.args);
    let get = |key: &str| inner.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    check(ctx, "Item", Perm::Select, None)?;
    check(ctx, "Stock Entry", Perm::Read, None)?;
    let (warehouse, item) = (get("warehouse"), get("item_code"));
    check_warehouse_company(ctx, &warehouse)?;
    check_company(ctx, &get("company"))?;
    if warehouse.is_empty() || item.is_empty() {
        return Ok(json!({}));
    }
    check_named(ctx, "Warehouse", &warehouse, Perm::Read)?;
    let when = moment(ctx, &get("posting_date"), &get("posting_time"))?;
    let qty = balance_at(ctx, &item, &warehouse, when)?.qty;
    let rate = get_incoming_rate(ctx, IncomingArgs { args: inner.clone() })?;
    Ok(json!({"actual_qty": qty, "basic_rate": rate}))
}

// ----------------------------------------------------------------------------------- Quality Inspection

/// `item_query`: item dokumen rujukan yang belum punya Quality Inspection.
pub fn inspection_item_query(ctx: &mut Ctx<'_>, args: QueryArgs) -> Result<Vec<[String; 2]>> {
    let (doctype, name) = (args.filter("reference_doctype"), args.filter("reference_name"));
    if doctype.is_empty() || name.is_empty() {
        return Ok(Vec::new());
    }
    let Some(parent) = store::get(ctx.store, &doctype, &name)? else {
        return Ok(Vec::new());
    };
    check(ctx, &doctype, Perm::Read, Some(&parent))?;
    let child = ctx
        .registry
        .get(&doctype)?
        .field("items")
        .and_then(|f| f.options.clone());
    let Some(child) = child else {
        return Ok(Vec::new());
    };
    if parent.get("docstatus").map_or(0, |v| cint(v, 0)) >= 2 {
        return Ok(Vec::new());
    }
    let inspection_type = args.filter("inspection_type");
    let purpose = text(&parent, "purpose").to_string();
    let incoming = matches!(
        purpose.as_str(),
        "Material Receipt" | "Manufacture" | "Repack" | "Receive from Customer"
    );
    let outgoing = matches!(
        purpose.as_str(),
        "Material Issue"
            | "Material Transfer"
            | "Material Transfer for Manufacture"
            | "Send to Subcontractor"
    );
    if doctype == "Stock Entry" && !incoming && !outgoing {
        return Ok(Vec::new());
    }
    let mut found = BTreeMap::new();
    for row in rows_of(ctx, &child, &name)? {
        let code = text(&row, "item_code").to_string();
        if !args.matches(&code) || !text(&row, "quality_inspection").is_empty() {
            continue;
        }
        if doctype == "Stock Entry" {
            let (source, target) = (text(&row, "s_warehouse"), text(&row, "t_warehouse"));
            if !text(&row, "secondary_item_type").is_empty()
                || !text(&row, "valuation_type").is_empty()
                || (purpose == "Manufacture" && !flag(&row, "is_finished_item"))
                || (purpose != "Manufacture" && incoming && target.is_empty())
                || (outgoing && (source.is_empty() || (!target.is_empty() && source == target)))
            {
                continue;
            }
        } else if inspection_type != "In Process" {
            let field = if inspection_type == "Incoming" {
                "inspection_required_before_purchase"
            } else {
                "inspection_required_before_delivery"
            };
            if !store::get(ctx.store, "Item", &code)?.is_some_and(|i| flag(&i, field)) {
                continue;
            }
        }
        found.insert(code, text(&row, "item_name").to_string());
    }
    Ok(args.page(found.into_iter().map(|(c, n)| [c, n]).collect()))
}

/// `quality_inspection_query`.
pub fn inspection_query(ctx: &mut Ctx<'_>, args: QueryArgs) -> Result<Vec<[String; 1]>> {
    let filters = [("item_code", Value::from(args.filter("item_code")))];
    let reference = args.filter("reference_name");
    let row_reference = args.filter("child_row_reference");
    let mut names: Vec<String> = permissions::get_list(ctx, "Quality Inspection", &filters)?
        .iter()
        .filter(|r| {
            r.get("docstatus").map_or(0, |v| cint(v, 0)) < 2
                && args.matches(text(r, "name"))
                && [
                    ("reference_name", &reference),
                    ("child_row_reference", &row_reference),
                ]
                .iter()
                .all(|(field, wanted)| {
                    let value = text(r, field);
                    value.is_empty() || value == wanted.as_str()
                })
        })
        .map(|r| text(r, "name").to_string())
        .collect();
    names.sort();
    Ok(args.page(names).into_iter().map(|n| [n]).collect())
}

// --------------------------------------------------------------------------------------------- Pick List

/// Argumen endpoint Pick List.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct PickArgs {
    #[serde(default)]
    items: Value,
    #[serde(default)]
    pick_list: String,
    #[serde(default)]
    item_code: String,
    #[serde(default)]
    uom: String,
    #[serde(default)]
    warehouse: String,
    #[serde(default)]
    company: String,
}

fn bin_qty_of(ctx: &mut Ctx<'_>, item: &str, warehouse: &str) -> Result<f64> {
    let filters = [
        ("item_code", Value::from(item)),
        ("warehouse", Value::from(warehouse)),
    ];
    Ok(ctx
        .store
        .find("Bin", &filters)?
        .first()
        .map_or(0.0, |b| number(b, "actual_qty")))
}

/// `pick_list.get_item_details`: UOM, stok gudang, dan stok company sebuah item.
pub fn pick_item_details(ctx: &mut Ctx<'_>, args: PickArgs) -> Result<Value> {
    check(ctx, "Pick List", Perm::Read, None)?;
    check_company(ctx, &args.company)?;
    let item = store::get(ctx.store, "Item", &args.item_code)?.unwrap_or_default();
    let stock_uom = text(&item, "stock_uom").to_string();
    let uom = if args.uom.is_empty() {
        stock_uom.clone()
    } else {
        args.uom.clone()
    };
    let mut details = Row::new();
    details.insert("stock_uom".into(), Value::from(stock_uom));
    details.insert("uom".into(), Value::from(uom));
    if !args.warehouse.is_empty() {
        let qty = bin_qty_of(ctx, &args.item_code, &args.warehouse)?;
        details.insert("actual_qty".into(), json!(qty));
    }
    if !args.company.is_empty() {
        let mut total = 0.0;
        for bin in ctx
            .store
            .find("Bin", &[("item_code", Value::from(args.item_code.as_str()))])?
        {
            let own = store::get(ctx.store, "Warehouse", text(&bin, "warehouse"))?
                .is_some_and(|w| text(&w, "company") == args.company);
            if own {
                total += number(&bin, "actual_qty");
            }
        }
        details.insert("company_total_stock".into(), json!(total));
    }
    if !args.uom.is_empty() {
        let factor = get_conversion_factor(ctx, &args.item_code, &args.uom, false)?;
        details.insert("conversion_factor".into(), json!(factor));
    }
    Ok(Value::Object(details))
}

/// `get_stock_availability`: stok nyata, yang dipegang Pick List lain, dan yang dicadangkan per (item, gudang).
///
/// Belum: pegangan Pick List untuk Work Order tidak mengurangi reservasinya.
pub fn get_stock_availability(ctx: &mut Ctx<'_>, args: PickArgs) -> Result<Vec<Value>> {
    check(ctx, "Pick List", Perm::Read, None)?;
    let keys: BTreeSet<(String, String)> = parsed(&args.items)
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| {
            let get = |key: &str| d.get(key).and_then(Value::as_str).filter(|v| !v.is_empty());
            Some((get("item_code")?.to_string(), get("warehouse")?.to_string()))
        })
        .collect();
    let mut rows = Vec::new();
    for (item, warehouse) in keys {
        let mut holders: BTreeMap<(String, String), (String, f64)> = BTreeMap::new();
        for held in pick_list_holds(ctx, &item, &args.pick_list)? {
            if held.warehouse != warehouse {
                continue;
            }
            let entry = holders
                .entry((held.pick_list, held.batch_no))
                .or_insert((held.status, 0.0));
            entry.1 += held.qty;
        }
        let mut reservations = Vec::new();
        let mut reserved = 0.0;
        if ctx.registry.has("Stock Reservation Entry") {
            let filters = [
                ("docstatus", Value::from(1)),
                ("item_code", Value::from(item.as_str())),
                ("warehouse", Value::from(warehouse.as_str())),
            ];
            for entry in ctx.store.find("Stock Reservation Entry", &filters)? {
                let open = number(&entry, "reserved_qty")
                    - number(&entry, "delivered_qty")
                    - number(&entry, "transferred_qty")
                    - number(&entry, "consumed_qty");
                if number(&entry, "delivered_qty") >= number(&entry, "reserved_qty")
                    || matches!(text(&entry, "status"), "Closed" | "Delivered")
                    || text(&entry, "from_voucher_type") == "Pick List"
                {
                    continue;
                }
                reserved += open;
                reservations.push(json!({
                    "name": text(&entry, "name"),
                    "status": text(&entry, "status"),
                    "item_code": item,
                    "warehouse": warehouse,
                    "voucher_type": text(&entry, "voucher_type"),
                    "voucher_no": text(&entry, "voucher_no"),
                    "reserved_qty": open,
                }));
            }
        }
        let actual = bin_qty_of(ctx, &item, &warehouse)?;
        let picked: f64 = holders.values().map(|(_, qty)| qty).sum();
        let pick_lists: Vec<Value> = holders
            .into_iter()
            .map(|((pick_list, batch), (status, qty))| {
                json!({"pick_list": pick_list, "status": status, "item_code": item, "warehouse": warehouse,
                    "batch_no": batch, "holding_qty": qty})
            })
            .collect();
        rows.push(json!({
            "item_code": item,
            "warehouse": warehouse,
            "actual_qty": actual,
            "picked_qty": picked,
            "reserved_qty": reserved,
            "free_qty": actual - picked - reserved,
            "pick_lists": pick_lists,
            "reservations": reservations,
        }));
    }
    Ok(rows)
}

/// `get_pick_list_query`: Pick List pengiriman yang masih terbuka milik seorang customer.
pub fn get_pick_list_query(ctx: &mut Ctx<'_>, args: QueryArgs) -> Result<Vec<Value>> {
    check(ctx, "Pick List", Perm::Read, None)?;
    let company = args.filter("company");
    if company.is_empty() {
        return throw("Please select a Company");
    }
    check_company(ctx, &company)?;
    let (customer, sales_order) = (args.filter("customer"), args.filter("sales_order"));
    let filters = [
        ("docstatus", Value::from(1)),
        ("purpose", Value::from("Delivery")),
        ("company", Value::from(company.as_str())),
    ];
    let mut found = Vec::new();
    for list in permissions::get_list(ctx, "Pick List", &filters)? {
        let name = text(&list, "name").to_string();
        if !matches!(text(&list, "status"), "Open" | "Partly Delivered") || !args.matches(&name) {
            continue;
        }
        let mut orders: Vec<String> = Vec::new();
        let mut wanted = false;
        for row in rows_of(ctx, "Pick List Item", &name)? {
            let order = text(&row, "sales_order").to_string();
            let owner = if order.is_empty() || !ctx.registry.has("Sales Order") {
                None
            } else {
                store::get(ctx.store, "Sales Order", &order)?.map(|o| text(&o, "customer").to_string())
            };
            let owner = owner.unwrap_or_else(|| text(&list, "customer").to_string());
            if owner != customer || (!sales_order.is_empty() && order != sales_order) {
                continue;
            }
            wanted = true;
            if !order.is_empty() && !orders.contains(&order) {
                orders.push(order);
            }
        }
        if wanted {
            found.push((name, orders.join("<br>")));
        }
    }
    found.sort();
    Ok(args
        .page(found)
        .into_iter()
        .map(|(name, orders)| json!({"name": name, "customer": customer, "sales_order": orders}))
        .collect())
}

// ------------------------------------------------------------------------------- Item dan Landed Cost

/// Argumen endpoint Item dan `make_lcv`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct ItemArgs {
    #[serde(default)]
    item_code: String,
    #[serde(default)]
    company: String,
    #[serde(default)]
    qty: Value,
    #[serde(default)]
    valuation_rate: Value,
    #[serde(default)]
    warehouse: String,
    #[serde(default)]
    doctype: String,
    #[serde(default)]
    docname: String,
}

/// `item.get_item_details`: dokumen Item, ditimpa Item Default milik `company`.
pub fn item_document(ctx: &mut Ctx<'_>, args: ItemArgs) -> Result<Value> {
    let item = check_named(ctx, "Item", &args.item_code, Perm::Read)?;
    let mut out = Row::new();
    if !args.company.is_empty() {
        check_company(ctx, &args.company)?;
        let defaults = rows_of(ctx, "Item Default", &args.item_code)?;
        if let Some(found) = defaults.into_iter().find(|d| text(d, "company") == args.company) {
            out = found;
            out.remove("name");
        }
    }
    out.extend(item);
    Ok(Value::Object(out))
}

/// `make_opening_stock_entry`: Stock Reconciliation `Opening Stock` satu baris, langsung submit.
pub fn make_opening_stock_entry(ctx: &mut Ctx<'_>, args: ItemArgs) -> Result<String> {
    let item = check_named(ctx, "Item", &args.item_code, Perm::Write)?;
    if !flag(&item, "is_stock_item") {
        return throw("Opening Stock can only be set for stock items.");
    }
    if flag(&item, "has_serial_no") || flag(&item, "has_batch_no") {
        return throw(
            "Opening Stock for serialised or batch items must be set via the Stock Reconciliation form.",
        );
    }
    let ledger = [
        ("item_code", Value::from(args.item_code.as_str())),
        ("is_cancelled", Value::from(0)),
    ];
    if !ctx.store.find("Stock Ledger Entry", &ledger)?.is_empty() {
        return throw(format!(
            "Opening Stock cannot be created as stock transactions already exist for item {}.",
            args.item_code
        ));
    }
    let decimal = |value: &Value| -> f64 { flt(value).to_string().parse().unwrap_or(0.0) };
    let (qty, rate) = (decimal(&args.qty), decimal(&args.valuation_rate));
    if qty <= 0.0 {
        return throw("Quantity must be greater than zero.");
    }
    if rate < 0.0 {
        return throw("Valuation Rate cannot be negative.");
    }
    if !args.warehouse.is_empty() {
        let own = store::get(ctx.store, "Warehouse", &args.warehouse)?
            .is_some_and(|w| text(&w, "company") == args.company);
        if !own {
            return throw(format!(
                "Warehouse {} does not belong to Company {}.",
                args.warehouse, args.company
            ));
        }
    }
    let warehouse = opening_warehouse(ctx, &args)?;
    let filters = [
        ("company", Value::from(args.company.as_str())),
        ("account_type", Value::from("Temporary")),
        ("is_group", Value::from(0)),
    ];
    let account = ctx
        .store
        .find("Account", &filters)?
        .first()
        .map(|a| text(a, "name").to_string());
    let Some(account) = account else {
        return throw(format!(
            "Please set a Temporary Opening account for company {} to create an Opening Stock reconciliation.",
            args.company
        ));
    };
    let mut reco: StockReconciliation = serde_json::from_value(json!({
        "purpose": "Opening Stock",
        "company": args.company,
        "expense_account": account,
        "naming_series": "MAT-RECO-.YYYY.-",
        "items": [{"item_code": args.item_code, "warehouse": warehouse, "qty": qty, "valuation_rate": rate,
            "allow_zero_valuation_rate": i32::from(rate == 0.0)}],
    }))?;
    document::insert(ctx, &mut reco)?;
    document::submit(ctx, &mut reco)?;
    Ok(reco.base.name)
}

/// `get_default_warehouse_for_opening_stock`.
fn opening_warehouse(ctx: &mut Ctx<'_>, args: &ItemArgs) -> Result<String> {
    if !args.warehouse.is_empty() {
        return Ok(args.warehouse.clone());
    }
    for default in rows_of(ctx, "Item Default", &args.item_code)? {
        let warehouse = text(&default, "default_warehouse");
        if text(&default, "company") == args.company && !warehouse.is_empty() {
            return Ok(warehouse.to_string());
        }
    }
    let company = store::get(ctx.store, "Company", &args.company)?.unwrap_or_default();
    if !text(&company, "default_warehouse").is_empty() {
        return Ok(text(&company, "default_warehouse").to_string());
    }
    let stores = [
        ("warehouse_name", Value::from("Stores")),
        ("company", Value::from(args.company.as_str())),
    ];
    match ctx.store.find("Warehouse", &stores)?.first() {
        Some(warehouse) => Ok(text(warehouse, "name").to_string()),
        None => throw(format!(
            "No warehouse found for company {}. Please set a Default Warehouse in Item Defaults or Company.",
            args.company
        )),
    }
}

/// `make_lcv`: draft Landed Cost Voucher dari satu Purchase Receipt atau Purchase Invoice.
pub fn make_lcv(ctx: &mut Ctx<'_>, args: ItemArgs) -> Result<Value> {
    if !matches!(args.doctype.as_str(), "Purchase Receipt" | "Purchase Invoice") {
        return Err(Error::PermissionDenied("Invalid document type".into()));
    }
    let source = check_named(ctx, &args.doctype, &args.docname, Perm::Read)?;
    let mut voucher: LandedCostVoucher = serde_json::from_value(json!({
        "company": text(&source, "company"),
        "purchase_receipts": [{
            "receipt_document_type": args.doctype,
            "receipt_document": args.docname,
            "grand_total": source.get("base_grand_total"),
            "supplier": text(&source, "supplier"),
        }],
    }))?;
    voucher.get_items_from_purchase_receipts(ctx)?;
    Ok(serde_json::to_value(&voucher)?)
}

/// Mendaftarkan endpoint di berkas ini.
pub fn register(reg: &mut Registry) -> &mut Registry {
    macro_rules! endpoint {
        ($($path:literal => $function:ident),+ $(,)?) => {
            $(reg.whitelist(concat!("erpnext.stock.doctype.", $path), Method::new($function));)+
        };
    }
    endpoint!(
        "delivery_note.delivery_note.update_delivery_note_status" => update_delivery_note_status,
        "purchase_receipt.purchase_receipt.update_purchase_receipt_status" => update_purchase_receipt_status,
        "material_request.mapper.get_item_default_suppliers" => get_item_default_suppliers,
        "material_request.mapper.make_purchase_orders_by_supplier" => make_purchase_orders_by_supplier,
        "material_request.mapper.make_in_transit_stock_entry" => make_in_transit_stock_entry,
        "material_request.mapper.get_items_based_on_default_supplier" => get_items_based_on_default_supplier,
        "material_request.material_request.get_material_requests_based_on_supplier"
            => get_material_requests_based_on_supplier,
        "company_restriction.company_restriction.company_query" => company_query,
        "stock_reconciliation.stock_reconciliation.get_items" => get_items,
        "stock_reconciliation.stock_reconciliation.get_stock_balance_for" => get_stock_balance_for,
        "stock_reconciliation.stock_reconciliation.get_difference_account" => get_difference_account,
        "stock_entry.stock_entry.get_uom_details" => get_uom_details,
        "stock_entry.stock_entry.get_warehouse_details" => get_warehouse_details,
        "quality_inspection.quality_inspection.item_query" => inspection_item_query,
        "quality_inspection.quality_inspection.quality_inspection_query" => inspection_query,
        "pick_list.pick_list.get_item_details" => pick_item_details,
        "pick_list.pick_list.get_stock_availability" => get_stock_availability,
        "pick_list.pick_list.get_pick_list_query" => get_pick_list_query,
        "item.item.get_item_details" => item_document,
        "item.item.make_opening_stock_entry" => make_opening_stock_entry,
        "purchase_receipt.purchase_receipt.make_lcv" => make_lcv,
    );
    reg
}
