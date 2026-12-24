//! Laporan stok ringkas: Total Stock Summary (STK-07-052), Warehouse Wise Stock Balance (053), Item Shortage
//! Report (019), Batch Item Expiry Status (004), Stock Qty vs Batch Qty (048), Stock Qty vs Serial No Count
//! (049), Serial No Ledger (033), dan Batch-Wise Balance History (006).

use std::collections::{BTreeMap, HashMap};

use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::num::cint;
use frappe_core::report::{Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, permissions};

use super::{column, filter, flag, in_subtrees, json_number, list, number, text};

pub(super) fn result(columns: Vec<frappe_core::report::Column>, rows: Vec<Row>) -> ReportResult {
    ReportResult {
        columns,
        result: rows,
        ..ReportResult::default()
    }
}

pub(super) fn row(pairs: Vec<(&str, Value)>) -> Row {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

/// Dokumen `doctype` yang diizinkan User Permission (`None` = bebas).
pub(super) fn permitted(ctx: &mut Ctx<'_>, doctype: &str) -> Result<Option<Vec<String>>> {
    let rules = permissions::user_permissions(ctx)?;
    Ok(rules
        .get(doctype)
        .map(|rules| rules.iter().map(|r| r.doc.clone()).collect()))
}

/// Gudang pada filter `warehouse` (dengan turunannya), dibatasi User Permission; `None` = semua.
fn warehouse_set(ctx: &mut Ctx<'_>, filters: &Row, all: &[Row]) -> Result<Option<Vec<String>>> {
    let names = list(filters, "warehouse");
    let mut set = if names.is_empty() {
        None
    } else {
        Some(in_subtrees(all, &names)?)
    };
    if let Some(allowed) = permitted(ctx, "Warehouse")? {
        match &mut set {
            Some(set) => set.retain(|w| allowed.contains(w)),
            None => set = Some(allowed),
        }
    }
    Ok(set)
}

pub(super) fn inside(set: Option<&[String]>, warehouse: &str) -> bool {
    set.is_none_or(|s| s.iter().any(|w| w == warehouse))
}

pub(super) fn date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.get(..10)?, "%Y-%m-%d").ok()
}

fn item_row(ctx: &mut Ctx<'_>, code: &str) -> Result<Row> {
    Ok(store::get(ctx.store, "Item", code)?.unwrap_or_default())
}

fn total_stock_summary(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let by_warehouse = filter(filters, "group_by") == Some("Warehouse");
    let company = filter(filters, "company");
    let allowed = permitted(ctx, "Warehouse")?;
    let warehouses = ctx.store.find("Warehouse", &[])?;
    let owner: HashMap<&str, &str> = warehouses
        .iter()
        .map(|w| (text(w, "name"), text(w, "company")))
        .collect();
    let mut totals: BTreeMap<(String, String), Decimal> = BTreeMap::new();
    for bin in ctx.store.find("Bin", &[])? {
        let (warehouse, qty) = (text(&bin, "warehouse"), number(&bin, "actual_qty"));
        let Some(owned) = owner.get(warehouse) else {
            continue;
        };
        let wrong_company = by_warehouse && company.is_some_and(|c| c != *owned);
        if qty.is_zero() || wrong_company || !inside(allowed.as_deref(), warehouse) {
            continue;
        }
        let group = if by_warehouse { warehouse } else { owned };
        *totals
            .entry((group.to_string(), text(&bin, "item_code").to_string()))
            .or_default() += qty;
    }
    let group = if by_warehouse {
        column("warehouse", "Warehouse", "Link", Some("Warehouse"), 150)
    } else {
        column("company", "Company", "Link", Some("Company"), 250)
    };
    let key = group.fieldname.clone();
    let columns = vec![
        group,
        column("item_code", "Item", "Link", Some("Item"), 150),
        column("description", "Description", "Data", None, 300),
        column("actual_qty", "Current Qty", "Float", None, 100),
    ];
    let mut rows = Vec::new();
    for ((group, code), qty) in totals {
        let item = item_row(ctx, &code)?;
        rows.push(row(vec![
            (key.as_str(), group.into()),
            ("item_code", code.into()),
            ("description", text(&item, "description").into()),
            ("actual_qty", json_number(qty)),
        ]));
    }
    Ok(result(columns, rows))
}

fn warehouse_balance(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let company = filter(filters, "company");
    let mut query = vec![("is_cancelled", Value::from(0))];
    if let Some(company) = company {
        query.push(("company", Value::from(company)));
    }
    let mut balance: HashMap<String, Decimal> = HashMap::new();
    for sle in ctx.store.find("Stock Ledger Entry", &query)? {
        *balance.entry(text(&sle, "warehouse").to_string()).or_default() +=
            number(&sle, "stock_value_difference");
    }
    let allowed = permitted(ctx, "Warehouse")?;
    let mut warehouses = ctx.store.find("Warehouse", &[])?;
    warehouses.retain(|w| {
        company.is_none_or(|c| text(w, "company") == c) && inside(allowed.as_deref(), text(w, "name"))
    });
    warehouses.sort_by_key(|w| number(w, "lft"));
    // urutan lft: induk selalu sebelum anak
    let mut indent: HashMap<String, i64> = HashMap::new();
    for w in &warehouses {
        let level = indent.get(text(w, "parent_warehouse")).copied().unwrap_or(-1) + 1;
        indent.insert(text(w, "name").to_string(), level);
    }
    for w in warehouses.iter().rev() {
        let own = balance.get(text(w, "name")).copied().unwrap_or_default();
        let parent = text(w, "parent_warehouse").to_string();
        if indent.contains_key(&parent) {
            *balance.entry(parent).or_default() += own;
        }
    }
    let show_disabled = filter(filters, "show_disabled_warehouses").is_some_and(|v| v != "0")
        || filters
            .get("show_disabled_warehouses")
            .is_some_and(|v| cint(v, 0) != 0);
    let mut columns = vec![
        column("name", "Warehouse", "Link", Some("Warehouse"), 200),
        column("stock_balance", "Stock Balance", "Float", None, 150),
    ];
    if show_disabled {
        columns.push(column("disabled", "Warehouse Disabled?", "Check", None, 200));
    }
    let rows = warehouses
        .iter()
        .filter_map(|w| {
            let name = text(w, "name");
            let value = balance.get(name).copied().unwrap_or_default();
            if !show_disabled && flag(w, "disabled") && value.is_zero() {
                return None;
            }
            Some(row(vec![
                ("name", name.into()),
                ("parent_warehouse", text(w, "parent_warehouse").into()),
                ("is_group", i32::from(flag(w, "is_group")).into()),
                ("disabled", i32::from(flag(w, "disabled")).into()),
                ("indent", indent.get(name).copied().unwrap_or(0).into()),
                ("stock_balance", json_number(value)),
            ]))
        })
        .collect();
    Ok(result(columns, rows))
}

const SHORTAGE_QTY: &[(&str, &str)] = &[
    ("actual_qty", "Actual Quantity"),
    ("ordered_qty", "Ordered Quantity"),
    ("indented_qty", "Requested Quantity"),
    ("planned_qty", "Planned Quantity"),
    ("reserved_qty", "Reserved Quantity"),
    ("reserved_qty_for_production", "Reserved Quantity for Production"),
    (
        "reserved_qty_for_sub_contract",
        "Reserved Quantity for Subcontracting",
    ),
    (
        "reserved_qty_for_production_plan",
        "Reserved Quantity for Production Plan",
    ),
    ("projected_qty", "Projected Quantity"),
];

fn item_shortage(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let warehouses = ctx.store.find("Warehouse", &[])?;
    let set = warehouse_set(ctx, filters, &warehouses)?;
    let company = filter(filters, "company");
    let mut shortage = Vec::new();
    for bin in ctx.store.find("Bin", &[])? {
        if number(&bin, "projected_qty") >= Decimal::ZERO || !inside(set.as_deref(), text(&bin, "warehouse"))
        {
            continue;
        }
        let Some(warehouse) = warehouses
            .iter()
            .find(|w| text(w, "name") == text(&bin, "warehouse"))
        else {
            continue;
        };
        let owner = text(warehouse, "company");
        let item = item_row(ctx, text(&bin, "item_code"))?;
        if company.is_some_and(|c| c != owner) || item.is_empty() || flag(&item, "disabled") {
            continue;
        }
        let mut out = row(vec![
            ("warehouse", text(&bin, "warehouse").into()),
            ("item_code", text(&bin, "item_code").into()),
            ("company", owner.into()),
            ("item_name", text(&item, "item_name").into()),
            ("description", text(&item, "description").into()),
        ]);
        for (field, _) in SHORTAGE_QTY {
            out.insert((*field).to_string(), json_number(number(&bin, field)));
        }
        shortage.push((number(&bin, "projected_qty"), out));
    }
    shortage.sort_by_key(|a| a.0);
    if shortage.is_empty() {
        return Ok(ReportResult::default());
    }
    let mut columns = vec![
        column("warehouse", "Warehouse", "Link", Some("Warehouse"), 150),
        column("item_code", "Item", "Link", Some("Item"), 150),
    ];
    columns.extend(
        SHORTAGE_QTY
            .iter()
            .map(|(field, label)| column(field, label, "Float", None, 120)),
    );
    columns.push(column("company", "Company", "Link", Some("Company"), 120));
    columns.push(column("item_name", "Item Name", "Data", None, 100));
    columns.push(column("description", "Description", "Data", None, 120));
    let top: Vec<&Row> = shortage.iter().take(10).map(|(_, r)| r).collect();
    let chart = json!({
        "data": {
            "labels": top.iter().map(|r| r["item_code"].clone()).collect::<Vec<_>>(),
            "datasets": [{"name": "Projected Qty",
                "values": top.iter().map(|r| r["projected_qty"].clone()).collect::<Vec<_>>()}],
        },
        "type": "bar",
    });
    let mut out = result(columns, shortage.into_iter().map(|(_, r)| r).collect());
    out.chart = Some(chart);
    Ok(out)
}

/// Entri Serial and Batch aktif yang sudah submit.
fn entries(ctx: &mut Ctx<'_>) -> Result<Vec<Row>> {
    ctx.store.find(
        "Serial and Batch Entry",
        &[("is_cancelled", Value::from(0)), ("docstatus", Value::from(1))],
    )
}

fn batch_expiry(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let (Some(from), Some(to)) = (filter(filters, "from_date"), filter(filters, "to_date")) else {
        return Err(Error::validation("'From Date' and 'To Date' are required"));
    };
    let mut batches = ctx.store.find("Batch", &[])?;
    let item = filter(filters, "item");
    let items = permitted(ctx, "Item")?;
    batches.retain(|b| {
        let expiry = text(b, "expiry_date");
        !flag(b, "disabled")
            && number(b, "batch_qty") > Decimal::ZERO
            && expiry >= from
            && expiry <= to
            && item.is_none_or(|i| i == text(b, "item"))
            && inside(items.as_deref(), text(b, "item"))
    });
    batches.sort_by(|a, b| {
        (text(a, "expiry_date"), text(a, "creation")).cmp(&(text(b, "expiry_date"), text(b, "creation")))
    });
    // dengan User Permission gudang, qty batch hanya dari gudang yang diizinkan
    let warehouses = permitted(ctx, "Warehouse")?;
    let mut held: HashMap<String, Decimal> = HashMap::new();
    if warehouses.is_some() {
        for entry in entries(ctx)? {
            if inside(warehouses.as_deref(), text(&entry, "warehouse")) {
                *held.entry(text(&entry, "batch_no").to_string()).or_default() += number(&entry, "qty");
            }
        }
    }
    let today = ctx.now().date();
    let columns = vec![
        column("item", "Item", "Link", Some("Item"), 150),
        column("item_name", "Item Name", "Data", None, 150),
        column("batch", "Batch", "Link", Some("Batch"), 150),
        column("stock_uom", "Stock UOM", "Link", Some("UOM"), 100),
        column("batch_qty", "Quantity", "Float", None, 100),
        column("expiry_date", "Expires On", "Date", None, 100),
        column("expiry_in_days", "Expiry (In Days)", "Int", None, 130),
    ];
    let mut rows = Vec::new();
    for batch in batches {
        let name = text(&batch, "name");
        let qty = if warehouses.is_some() {
            held.get(name).copied().unwrap_or_default()
        } else {
            number(&batch, "batch_qty")
        };
        if qty <= Decimal::ZERO {
            continue;
        }
        let days = date(text(&batch, "expiry_date")).map(|d| (d - today).num_days());
        rows.push(row(vec![
            ("item", text(&batch, "item").into()),
            ("item_name", text(&batch, "item_name").into()),
            ("batch", name.into()),
            ("stock_uom", text(&batch, "stock_uom").into()),
            ("batch_qty", json_number(qty)),
            ("expiry_date", text(&batch, "expiry_date").into()),
            ("expiry_in_days", days.map_or(Value::Null, Value::from)),
        ]));
    }
    Ok(result(columns, rows))
}

fn batch_qty_difference(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let mut stock: HashMap<String, Decimal> = HashMap::new();
    for entry in entries(ctx)? {
        *stock.entry(text(&entry, "batch_no").to_string()).or_default() += number(&entry, "qty");
    }
    let (item, batch_no) = (filter(filters, "item"), filter(filters, "batch"));
    let items = permitted(ctx, "Item")?;
    let mut batches = ctx.store.find("Batch", &[])?;
    batches.retain(|b| {
        !flag(b, "disabled")
            && item.is_none_or(|i| i == text(b, "item"))
            && batch_no.is_none_or(|n| n == text(b, "name"))
            && inside(items.as_deref(), text(b, "item"))
    });
    batches
        .sort_by(|a, b| (text(a, "batch_id"), text(a, "item")).cmp(&(text(b, "batch_id"), text(b, "item"))));
    let columns = vec![
        column("item_code", "Item Code", "Link", Some("Item"), 200),
        column("item_name", "Item Name", "Data", None, 200),
        column("batch", "Batch", "Link", Some("Batch"), 200),
        column("batch_qty", "Batch Qty", "Float", None, 150),
        column("stock_qty", "Stock Qty", "Float", None, 150),
        column("difference", "Difference", "Float", None, 150),
    ];
    let rows = batches
        .iter()
        .filter_map(|b| {
            let name = text(b, "name");
            let batch_qty = number(b, "batch_qty");
            let stock_qty = stock.get(name).copied().unwrap_or_default();
            let difference = stock_qty - batch_qty;
            (!difference.is_zero()).then(|| {
                row(vec![
                    ("item_code", text(b, "item").into()),
                    ("item_name", text(b, "item_name").into()),
                    ("batch", name.into()),
                    ("batch_qty", json_number(batch_qty)),
                    ("stock_qty", json_number(stock_qty)),
                    ("difference", json_number(difference)),
                ])
            })
        })
        .collect();
    Ok(result(columns, rows))
}

fn serial_count(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let company = filter(filters, "company").unwrap_or("");
    let warehouse = filter(filters, "warehouse").unwrap_or("");
    let all = ctx.store.find("Warehouse", &[])?;
    if !all
        .iter()
        .any(|w| text(w, "name") == warehouse && text(w, "company") == company)
    {
        return Err(Error::validation(format!(
            "Warehouse: {warehouse} does not belong to {company}"
        )));
    }
    let set = in_subtrees(&all, &[warehouse.to_string()])?;
    let mut counts: HashMap<String, i64> = HashMap::new();
    for serial in ctx.store.find("Serial No", &[])? {
        if matches!(text(&serial, "status"), "Active" | "Expired")
            && inside(Some(&set), text(&serial, "warehouse"))
        {
            *counts.entry(text(&serial, "item_code").to_string()).or_default() += 1;
        }
    }
    let mut bins: HashMap<String, Decimal> = HashMap::new();
    for bin in ctx.store.find("Bin", &[])? {
        if inside(Some(&set), text(&bin, "warehouse")) {
            *bins.entry(text(&bin, "item_code").to_string()).or_default() += number(&bin, "actual_qty");
        }
    }
    let show_disabled = filters
        .get("show_disabled_items")
        .is_some_and(|v| cint(v, 0) != 0);
    let allowed = permitted(ctx, "Item")?;
    let columns = vec![
        column("item_code", "Item Code", "Link", Some("Item"), 200),
        column("item_name", "Item Name", "Data", None, 200),
        column("total", "Serial No Count", "Float", None, 150),
        column("stock_qty", "Stock Qty", "Float", None, 150),
        column("difference", "Difference", "Float", None, 150),
    ];
    let rows = ctx
        .store
        .find("Item", &[("has_serial_no", Value::from(1))])?
        .iter()
        .filter(|i| (show_disabled || !flag(i, "disabled")) && inside(allowed.as_deref(), text(i, "name")))
        .map(|i| {
            let code = text(i, "name");
            let total = Decimal::from(counts.get(code).copied().unwrap_or(0));
            let stock = bins.get(code).copied().unwrap_or_default();
            row(vec![
                ("item_code", code.into()),
                ("item_name", text(i, "item_name").into()),
                ("total", json_number(total)),
                ("stock_qty", json_number(stock)),
                ("difference", json_number(total - stock)),
            ])
        })
        .collect();
    Ok(result(columns, rows))
}

/// Status nomor seri sesudah satu entri ledger (`get_serial_no_status`).
fn serial_status(ctx: &mut Ctx<'_>, sle: &Row) -> Result<&'static str> {
    if number(sle, "actual_qty") > Decimal::ZERO {
        return Ok("Active");
    }
    let voucher = text(sle, "voucher_type");
    if matches!(voucher, "Purchase Invoice" | "Purchase Receipt") {
        return Ok("Inactive");
    }
    if voucher != "Stock Entry" {
        return Ok("Delivered");
    }
    let entry = store::get(ctx.store, "Stock Entry", text(sle, "voucher_no"))?.unwrap_or_default();
    Ok(match text(&entry, "purpose") {
        "Material Transfer" | "Material Transfer for Manufacture" | "Send to Subcontractor" => "Active",
        "Manufacture" | "Repack" | "Material Consumption for Manufacture" => "Consumed",
        "Material Issue" => "Inactive",
        _ => "Delivered",
    })
}

fn serial_ledger(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let until = filter(filters, "posting_date")
        .map_or_else(|| ctx.now().date().format("%Y-%m-%d").to_string(), str::to_string);
    let mut query = vec![("is_cancelled", Value::from(0))];
    for field in ["item_code", "company"] {
        if let Some(value) = filter(filters, field) {
            query.push((field, Value::from(value)));
        }
    }
    let warehouses = ctx.store.find("Warehouse", &[])?;
    let set = warehouse_set(ctx, filters, &warehouses)?;
    let mut ledger = ctx.store.find("Stock Ledger Entry", &query)?;
    ledger.retain(|s| {
        !text(s, "serial_and_batch_bundle").is_empty()
            && text(s, "posting_date") <= until.as_str()
            && inside(set.as_deref(), text(s, "warehouse"))
    });
    ledger.sort_by(|a, b| {
        (text(a, "posting_datetime"), text(a, "creation"))
            .cmp(&(text(b, "posting_datetime"), text(b, "creation")))
    });
    let serial = filter(filters, "serial_no");
    let mut rows = Vec::new();
    for sle in &ledger {
        let filters = [("parent", Value::from(text(sle, "serial_and_batch_bundle")))];
        let mut found = ctx.store.find("Serial and Batch Entry", &filters)?;
        found.sort_by_key(|e| e.get("idx").map_or(0, |v| cint(v, 0)));
        found
            .retain(|e| !text(e, "serial_no").is_empty() && serial.is_none_or(|s| s == text(e, "serial_no")));
        if found.is_empty() {
            continue;
        }
        let voucher_type = text(sle, "voucher_type");
        let voucher_no = text(sle, "voucher_no");
        let party_field = match voucher_type {
            "Purchase Invoice" | "Purchase Receipt" | "Subcontracting Receipt" => Some("supplier"),
            "Sales Invoice" | "Delivery Note" => Some("customer"),
            _ => None,
        };
        let (party_type, party) = match party_field {
            Some(field) if ctx.registry.has(voucher_type) => {
                let voucher = store::get(ctx.store, voucher_type, voucher_no)?.unwrap_or_default();
                let kind = if field == "supplier" {
                    "Supplier"
                } else {
                    "Customer"
                };
                (kind, text(&voucher, field).to_string())
            }
            _ => ("", String::new()),
        };
        let status = serial_status(ctx, sle)?;
        let qty = if number(sle, "actual_qty") > Decimal::ZERO {
            1
        } else {
            -1
        };
        for entry in found {
            rows.push(row(vec![
                ("posting_date", text(sle, "posting_date").into()),
                ("posting_time", text(sle, "posting_time").into()),
                ("voucher_type", voucher_type.into()),
                ("voucher_no", voucher_no.into()),
                ("company", text(sle, "company").into()),
                ("warehouse", text(sle, "warehouse").into()),
                ("status", status.into()),
                ("serial_no", text(&entry, "serial_no").into()),
                (
                    "valuation_rate",
                    json_number(number(&entry, "stock_value_difference").abs()),
                ),
                ("qty", qty.into()),
                ("party_type", party_type.into()),
                ("party", party.clone().into()),
            ]));
        }
    }
    let columns = vec![
        column("posting_date", "Posting Date", "Date", None, 120),
        column("posting_time", "Posting Time", "Time", None, 90),
        column("voucher_type", "Voucher Type", "Link", Some("DocType"), 160),
        column(
            "voucher_no",
            "Voucher No",
            "Dynamic Link",
            Some("voucher_type"),
            230,
        ),
        column("company", "Company", "Link", Some("Company"), 120),
        column("warehouse", "Warehouse", "Link", Some("Warehouse"), 120),
        column("status", "Status", "Data", None, 90),
        column("serial_no", "Serial No", "Link", Some("Serial No"), 130),
        column("valuation_rate", "Valuation Rate", "Float", None, 130),
        column("qty", "Qty", "Float", None, 150),
        column("party_type", "Party Type", "Link", Some("DocType"), 90),
        column("party", "Party", "Dynamic Link", Some("party_type"), 120),
    ];
    Ok(result(columns, rows))
}

/// Saldo satu (item, gudang, batch).
#[derive(Default)]
struct Balance {
    opening: Decimal,
    received: Decimal,
    issued: Decimal,
    qty: Decimal,
    value: Decimal,
}

fn batch_balance(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let (Some(from), Some(to)) = (filter(filters, "from_date"), filter(filters, "to_date")) else {
        return Err(Error::validation("'From Date' and 'To Date' are required"));
    };
    let warehouses = ctx.store.find("Warehouse", &[])?;
    let set = warehouse_set(ctx, filters, &warehouses)?;
    let company = filter(filters, "company");
    let kind = filter(filters, "warehouse_type");
    let (item, batch_no) = (filter(filters, "item_code"), filter(filters, "batch_no"));
    let mut balances: BTreeMap<(String, String, String), Balance> = BTreeMap::new();
    for entry in entries(ctx)? {
        let warehouse = text(&entry, "warehouse");
        let batch = text(&entry, "batch_no");
        let code = text(&entry, "item_code");
        let posted = text(&entry, "posting_datetime").get(..10).unwrap_or("");
        if batch.is_empty()
            || posted > to
            || !inside(set.as_deref(), warehouse)
            || item.is_some_and(|i| i != code)
            || batch_no.is_some_and(|b| b != batch)
        {
            continue;
        }
        let found = warehouses.iter().find(|w| text(w, "name") == warehouse);
        if company.is_some_and(|c| found.is_none_or(|w| text(w, "company") != c))
            || kind.is_some_and(|k| found.is_none_or(|w| text(w, "warehouse_type") != k))
        {
            continue;
        }
        let balance = balances
            .entry((code.to_string(), warehouse.to_string(), batch.to_string()))
            .or_default();
        let qty = number(&entry, "qty");
        if posted < from {
            balance.opening += qty;
        } else if qty > Decimal::ZERO {
            balance.received += qty;
        } else {
            balance.issued += qty.abs();
        }
        balance.qty += qty;
        balance.value += number(&entry, "stock_value_difference");
    }
    let columns = vec![
        column("item_code", "Item", "Link", Some("Item"), 100),
        column("item_name", "Item Name", "Data", None, 120),
        column("description", "Description", "Data", None, 90),
        column("warehouse", "Warehouse", "Link", Some("Warehouse"), 100),
        column("batch_no", "Batch", "Link", Some("Batch"), 100),
        column("opening_qty", "Opening Qty", "Float", None, 90),
        column("in_qty", "In Qty", "Float", None, 80),
        column("out_qty", "Out Qty", "Float", None, 80),
        column("bal_qty", "Balance Qty", "Float", None, 120),
        column("valuation_rate", "Valuation Rate", "Float", None, 120),
        column("bal_value", "Balance Value", "Currency", None, 120),
        column("stock_uom", "UOM", "Data", None, 90),
    ];
    let mut rows = Vec::new();
    for ((code, warehouse, batch), b) in balances {
        if b.opening.is_zero() && b.received.is_zero() && b.issued.is_zero() && b.qty.is_zero() {
            continue;
        }
        let item = item_row(ctx, &code)?;
        let rate = if b.qty.is_zero() {
            Decimal::ZERO
        } else {
            (b.value / b.qty).round_dp(9)
        };
        rows.push(row(vec![
            ("item_code", code.into()),
            ("item_name", text(&item, "item_name").into()),
            ("description", text(&item, "description").into()),
            ("warehouse", warehouse.into()),
            ("batch_no", batch.into()),
            ("opening_qty", json_number(b.opening)),
            ("in_qty", json_number(b.received)),
            ("out_qty", json_number(b.issued)),
            ("bal_qty", json_number(b.qty)),
            ("valuation_rate", json_number(rate)),
            ("bal_value", json_number(b.value)),
            ("stock_uom", text(&item, "stock_uom").into()),
        ]));
    }
    Ok(result(columns, rows))
}

const fn report(
    name: &'static str,
    ref_doctype: &'static str,
    roles: &'static [&'static str],
    add_total_row: bool,
    execute: fn(&mut Ctx<'_>, &Row) -> Result<ReportResult>,
) -> Report {
    Report {
        name,
        ref_doctype,
        roles,
        add_total_row,
        execute,
    }
}

/// Semua laporan di berkas ini.
pub const REPORTS: [Report; 8] = [
    report(
        "Total Stock Summary",
        "Stock Entry",
        &[
            "Stock User",
            "Manufacturing User",
            "Manufacturing Manager",
            "Stock Manager",
        ],
        false,
        total_stock_summary,
    ),
    report(
        "Warehouse Wise Stock Balance",
        "Stock Ledger Entry",
        &["Stock User", "Accounts Manager"],
        false,
        warehouse_balance,
    ),
    report(
        "Item Shortage Report",
        "Bin",
        &["Sales User", "Purchase User", "Stock User"],
        false,
        item_shortage,
    ),
    report(
        "Batch Item Expiry Status",
        "Stock Ledger Entry",
        &["Stock User", "Accounts Manager"],
        false,
        batch_expiry,
    ),
    report(
        "Stock Qty vs Batch Qty",
        "Item",
        &["Item Manager"],
        false,
        batch_qty_difference,
    ),
    report(
        "Stock Qty vs Serial No Count",
        "Item",
        &["Stock Manager", "Stock User"],
        false,
        serial_count,
    ),
    report(
        "Serial No Ledger",
        "Stock Ledger Entry",
        &["Stock User", "Purchase User", "Sales User"],
        false,
        serial_ledger,
    ),
    report(
        "Batch-Wise Balance History",
        "Stock Ledger Entry",
        &["Stock User", "Accounts Manager"],
        true,
        batch_balance,
    ),
];
