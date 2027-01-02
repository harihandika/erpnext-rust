//! Laporan nomor seri dan batch: Available Serial No (STK-07-002), Serial and Batch Summary (STK-07-038), dan
//! Batch Split Tree (STK-07-005).

use std::collections::{BTreeMap, HashMap, HashSet};

use erp_stock_core::batch::serial_nos;
use erp_stock_core::bundle;
use frappe_core::float::rounded;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::{FromPrimitive, ToPrimitive};
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::report::{Column, Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result, nestedset};

use super::inventory::{inside, permitted, result, row};
use super::{
    column, date_range, filter, flag, json_number, list, number, reposting_message, stock_ledger, text,
    with_iso_dates,
};

/// Laporan di berkas ini.
pub const REPORTS: [Report; 3] = [
    Report {
        name: "Available Serial No",
        ref_doctype: "Stock Ledger Entry",
        roles: &["Stock User", "Accounts Manager"],
        add_total_row: false,
        execute: available_serial_no,
    },
    Report {
        name: "Serial and Batch Summary",
        ref_doctype: "Serial and Batch Bundle",
        roles: &[
            "System Manager",
            "Sales User",
            "Purchase User",
            "Stock User",
            "Maintenance User",
        ],
        add_total_row: false,
        execute: summary,
    },
    Report {
        name: "Batch Split Tree",
        ref_doctype: "Batch",
        roles: &[
            "Stock User",
            "Stock Manager",
            "Manufacturing User",
            "Manufacturing Manager",
        ],
        add_total_row: false,
        execute: batch_split_tree,
    },
];

/// Voucher yang hanya memesan serial/batch, tidak tampil kecuali diminta.
const RESERVING: [&str; 2] = ["Pick List", "POS Invoice"];

/// Kolom berisi nama dokumen Serial No/Batch: (fieldname, DocType, field nomor fisik, banyak baris).
type Labelled<'a> = (&'a str, &'a str, &'a str, bool);

/// `prepare_serial_batch_report`: kolom nama dokumen mendapat pasangan `<fieldname>_number` berisi nomor
/// fisiknya; kolom nama tetap ada sesudahnya.
pub(super) fn add_number_labels(
    ctx: &mut Ctx<'_>,
    columns: &mut Vec<Column>,
    rows: &mut [Row],
    labelled: &[Labelled<'_>],
) -> Result<()> {
    for &(fieldname, doctype, number_field, multiple) in labelled {
        let Some(at) = columns.iter().position(|c| c.fieldname == fieldname) else {
            continue;
        };
        let mut id = columns[at].clone();
        id.label = format!("{} ID", id.label);
        let shown = &mut columns[at];
        shown.fieldname = format!("{fieldname}_number");
        shown.fieldtype = "Data".into();
        shown.options = None;
        columns.insert(at + 1, id);
        let mut numbers: HashMap<String, String> = HashMap::new();
        for line in rows.iter_mut() {
            let value = text(line, fieldname);
            let names: Vec<String> = if multiple {
                serial_nos(value)
            } else if value.is_empty() {
                Vec::new()
            } else {
                vec![value.to_string()]
            };
            let mut labels = Vec::with_capacity(names.len());
            for name in names {
                if !numbers.contains_key(&name) {
                    let label = store::get(ctx.store, doctype, &name)?
                        .map(|d| text(&d, number_field).to_string())
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| name.clone());
                    numbers.insert(name.clone(), label);
                }
                labels.push(numbers.get(&name).cloned().unwrap_or(name));
            }
            line.insert(format!("{fieldname}_number"), Value::from(labels.join("\n")));
        }
    }
    Ok(())
}

/// Nomor seri sebuah entri ledger: dari field lama atau dari bundle-nya.
fn entry_serials(ctx: &mut Ctx<'_>, entry: &Row) -> Result<Vec<String>> {
    let legacy = text(entry, "serial_no");
    if !legacy.is_empty() {
        return Ok(serial_nos(legacy));
    }
    let package = text(entry, "serial_and_batch_bundle");
    if package.is_empty() {
        return Ok(Vec::new());
    }
    let mut lines = bundle::entries_of(ctx, package)?;
    lines.sort_by_key(|l| l.get("idx").map_or(0, |v| cint(v, 0)));
    Ok(lines
        .iter()
        .map(|l| text(l, "serial_no").to_string())
        .filter(|s| !s.is_empty())
        .collect())
}

type Stock = HashMap<(String, String), Vec<String>>;

fn apply(balance: &mut Vec<String>, serials: &[String], incoming: bool) {
    for serial in serials {
        if !incoming {
            balance.retain(|s| s != serial);
        } else if !balance.contains(serial) {
            balance.push(serial.clone());
        }
    }
}

/// `get_serial_nos_in_stock`: nomor seri yang masih ada sebelum `from_date` per (item, gudang).
fn serials_before(
    ctx: &mut Ctx<'_>,
    from: &str,
    pairs: &HashSet<(String, String)>,
    opening: &[String],
) -> Result<Stock> {
    let since = format!("{from} 00:00:00");
    let mut quantities: BTreeMap<(String, String, String), i64> = BTreeMap::new();
    let entries = ctx
        .store
        .find("Stock Ledger Entry", &[("is_cancelled", Value::from(0))])?;
    for entry in entries {
        let key = (
            text(&entry, "item_code").to_string(),
            text(&entry, "warehouse").to_string(),
        );
        let earlier = text(&entry, "posting_datetime") < since.as_str()
            || opening.iter().any(|v| v == text(&entry, "voucher_no"));
        if !earlier || !pairs.contains(&key) {
            continue;
        }
        let change = if number(&entry, "actual_qty") > Decimal::ZERO {
            1
        } else {
            -1
        };
        for serial in entry_serials(ctx, &entry)? {
            *quantities
                .entry((key.0.clone(), key.1.clone(), serial))
                .or_default() += change;
        }
    }
    let mut stock: Stock = HashMap::new();
    for ((item, warehouse, serial), qty) in quantities {
        if qty > 0 {
            stock.entry((item, warehouse)).or_default().push(serial);
        }
    }
    Ok(stock)
}

fn serial_columns() -> Vec<Column> {
    const COLUMNS: [(&str, &str, &str, Option<&str>, u32); 19] = [
        ("date", "Date", "Datetime", None, 150),
        ("item_code", "Item", "Link", Some("Item"), 100),
        ("item_name", "Item Name", "Data", None, 100),
        ("stock_uom", "UOM", "Link", Some("UOM"), 60),
        ("in_qty", "In Qty", "Float", None, 80),
        ("out_qty", "Out Qty", "Float", None, 80),
        ("qty_after_transaction", "Balance Qty", "Float", None, 100),
        ("warehouse", "Warehouse", "Link", Some("Warehouse"), 150),
        ("serial_no", "Serial No (In/Out)", "Data", None, 150),
        ("balance_serial_no", "Balance Serial No", "Data", None, 150),
        (
            "incoming_rate",
            "Incoming Rate",
            "Currency",
            Some("Company:company:default_currency"),
            110,
        ),
        (
            "valuation_rate",
            "Avg Rate (Balance Stock)",
            "Currency",
            Some("Company:company:default_currency"),
            180,
        ),
        (
            "in_out_rate",
            "Valuation Rate",
            "Currency",
            Some("Company:company:default_currency"),
            140,
        ),
        (
            "stock_value",
            "Balance Value",
            "Currency",
            Some("Company:company:default_currency"),
            110,
        ),
        (
            "stock_value_difference",
            "Value Change",
            "Currency",
            Some("Company:company:default_currency"),
            110,
        ),
        (
            "serial_and_batch_bundle",
            "Serial and Batch Bundle",
            "Link",
            Some("Serial and Batch Bundle"),
            100,
        ),
        ("voucher_type", "Voucher Type", "Link", Some("DocType"), 110),
        (
            "voucher_no",
            "Voucher #",
            "Dynamic Link",
            Some("voucher_type"),
            100,
        ),
        ("company", "Company", "Link", Some("Company"), 110),
    ];
    COLUMNS
        .iter()
        .map(|(name, label, kind, options, width)| column(name, label, kind, *options, *width))
        .collect()
}

fn available_serial_no(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let filters = &with_iso_dates(filters)?;
    let (from, _) = date_range(filters)?;
    let message = reposting_message(ctx)?;
    let mut columns = serial_columns();
    let wanted = filter(filters, "item_code");
    let items: Vec<String> = ctx
        .store
        .find("Item", &[("has_serial_no", Value::from(1))])?
        .iter()
        .map(|i| text(i, "name").to_string())
        .filter(|name| wanted.is_none_or(|w| w == name))
        .collect();
    let mut data = Vec::new();
    let all = ctx.store.find("Warehouse", &[])?;
    let warehouses = stock_ledger::permitted_warehouses(ctx, &all, list(filters, "warehouse"))?;
    let mut entries = match &warehouses {
        Some(warehouses) if !items.is_empty() => {
            stock_ledger::entries(ctx, filters, Some(&items), &all, warehouses)?
        }
        _ => Vec::new(),
    };
    if let (Some(warehouses), false) = (&warehouses, entries.is_empty()) {
        let before = entries.clone();
        let opening = stock_ledger::opening(ctx, filters, &all, warehouses, &mut entries)?;
        // voucher `Opening Stock` yang dipindahkan ke saldo awal
        let moved: Vec<String> = before
            .iter()
            .map(|e| text(e, "voucher_no").to_string())
            .filter(|v| !entries.iter().any(|e| text(e, "voucher_no") == v))
            .collect();
        data.extend(opening);
        let pairs: HashSet<(String, String)> = before
            .iter()
            .map(|e| (text(e, "item_code").to_string(), text(e, "warehouse").to_string()))
            .collect();
        let mut stock = serials_before(ctx, from, &pairs, &moved)?;
        let precision = ctx.numbers.float_precision.filter(|p| *p > 0).unwrap_or(3);
        let rounding = ctx.numbers.rounding;
        let mut details: HashMap<String, Row> = HashMap::new();
        for mut entry in entries {
            let code = text(&entry, "item_code").to_string();
            if !details.contains_key(&code) {
                let item = store::get(ctx.store, "Item", &code)?.unwrap_or_default();
                details.insert(code.clone(), item);
            }
            for field in ["item_name", "description", "item_group", "brand", "stock_uom"] {
                let value = details.get(&code).and_then(|i| i.get(field)).cloned();
                entry.insert(field.into(), value.unwrap_or(Value::Null));
            }
            let actual = number(&entry, "actual_qty");
            entry.insert("in_qty".into(), json_number(actual.max(Decimal::ZERO)));
            entry.insert("out_qty".into(), json_number(actual.min(Decimal::ZERO)));
            if !actual.is_zero() {
                let rate = (number(&entry, "stock_value_difference") / actual)
                    .to_f64()
                    .unwrap_or(0.0);
                let rate = Decimal::from_f64(rounded(rate, precision, rounding)).unwrap_or_default();
                entry.insert("in_out_rate".into(), json_number(rate));
            } else if text(&entry, "voucher_type") == "Stock Reconciliation" {
                let rate = entry.get("valuation_rate").cloned().unwrap_or(Value::Null);
                entry.insert("in_out_rate".into(), rate);
            }
            let serials = entry_serials(ctx, &entry)?;
            let key = (code, text(&entry, "warehouse").to_string());
            let balance = stock.entry(key).or_default();
            apply(balance, &serials, actual > Decimal::ZERO);
            let balance = balance.join("\n");
            entry.insert("serial_no".into(), Value::from(serials.join("\n")));
            entry.insert("balance_serial_no".into(), Value::from(balance));
            data.push(entry);
        }
    }
    add_number_labels(
        ctx,
        &mut columns,
        &mut data,
        &[
            ("serial_no", "Serial No", "serial_no", true),
            ("balance_serial_no", "Serial No", "serial_no", true),
        ],
    )?;
    let mut report = result(columns, data);
    report.message = message;
    Ok(report)
}

/// `get_descendants_of` + dirinya untuk tiap gudang filter.
fn with_descendants(ctx: &mut Ctx<'_>, warehouses: &[String]) -> Result<HashSet<String>> {
    let mut found = HashSet::new();
    for warehouse in warehouses {
        found.extend(nestedset::descendants_of(ctx, "Warehouse", warehouse)?);
        found.insert(warehouse.clone());
    }
    Ok(found)
}

fn summary(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let range = match (filter(filters, "from_date"), filter(filters, "to_date")) {
        (Some(_), Some(_)) => {
            let (from, to) = date_range(filters)?;
            Some((format!("{from} 00:00:00"), format!("{to} 23:59:59.999999")))
        }
        _ => None,
    };
    let voucher_type = filter(filters, "voucher_type");
    let voucher_nos = list(filters, "voucher_no");
    let chosen = list(filters, "warehouse");
    let warehouses = (!chosen.is_empty())
        .then(|| with_descendants(ctx, &chosen))
        .transpose()?;
    let companies = permitted(ctx, "Company")?;

    let mut wanted = vec![("docstatus", Value::from(1)), ("is_cancelled", Value::from(0))];
    for key in ["item_code", "serial_no", "batch_no"] {
        if let Some(value) = filter(filters, key) {
            wanted.push((key, Value::from(value)));
        }
    }
    let entries = ctx.store.find("Serial and Batch Entry", &wanted)?;
    let mut bundles: HashMap<String, Row> = HashMap::new();
    let mut data: Vec<(String, i64, Row)> = Vec::new();
    for entry in &entries {
        let parent = text(entry, "parent").to_string();
        if !bundles.contains_key(&parent) {
            let found = store::get(ctx.store, "Serial and Batch Bundle", &parent)?.unwrap_or_default();
            bundles.insert(parent.clone(), found);
        }
        let Some(package) = bundles.get(&parent) else {
            continue;
        };
        let at = text(entry, "posting_datetime");
        let kind = text(package, "voucher_type");
        if package.is_empty()
            || voucher_type.map_or_else(|| RESERVING.contains(&kind), |v| v != kind)
            || (!voucher_nos.is_empty() && !voucher_nos.iter().any(|v| v == text(package, "voucher_no")))
            || filter(filters, "company").is_some_and(|c| c != text(package, "company"))
            || !inside(companies.as_deref(), text(package, "company"))
            || warehouses
                .as_ref()
                .is_some_and(|w| !w.contains(text(entry, "warehouse")))
            || range
                .as_ref()
                .is_some_and(|(from, to)| at < from.as_str() || at > to.as_str())
        {
            continue;
        }
        let from_package = |key: &str| package.get(key).cloned().unwrap_or(Value::Null);
        let from_entry = |key: &str| entry.get(key).cloned().unwrap_or(Value::Null);
        let line = row(vec![
            ("voucher_type", from_package("voucher_type")),
            ("posting_date", from_package("posting_datetime")),
            ("name", Value::from(parent.as_str())),
            ("company", from_package("company")),
            ("voucher_no", from_package("voucher_no")),
            ("item_code", from_package("item_code")),
            ("item_name", from_package("item_name")),
            ("serial_no", from_entry("serial_no")),
            ("batch_no", from_entry("batch_no")),
            ("warehouse", from_entry("warehouse")),
            ("incoming_rate", from_entry("incoming_rate")),
            ("stock_value_difference", from_entry("stock_value_difference")),
            ("qty", from_entry("qty")),
        ]);
        let idx = entry.get("idx").map_or(0, |v| cint(v, 0));
        data.push((text(package, "posting_datetime").to_string(), idx, line));
    }
    data.sort_by(|a, b| (&a.0, text(&a.2, "name"), a.1).cmp(&(&b.0, text(&b.2, "name"), b.1)));
    let mut data: Vec<Row> = data.into_iter().map(|(_, _, line)| line).collect();

    let mut columns = summary_columns(ctx, filters, &data)?;
    add_number_labels(
        ctx,
        &mut columns,
        &mut data,
        &[
            ("serial_no", "Serial No", "serial_no", false),
            ("batch_no", "Batch", "batch_id", false),
        ],
    )?;
    Ok(result(columns, data))
}

fn summary_columns(ctx: &mut Ctx<'_>, filters: &Row, data: &[Row]) -> Result<Vec<Column>> {
    let mut columns = vec![
        column("company", "Company", "Link", Some("Company"), 120),
        column(
            "name",
            "Serial and Batch Bundle",
            "Link",
            Some("Serial and Batch Bundle"),
            110,
        ),
        column("posting_date", "Posting Date", "Date", None, 100),
    ];
    // item tunggal menentukan kolom Serial No / Batch No yang relevan
    let mut single = filter(filters, "item_code").map(str::to_string);
    if single.is_none() && filter(filters, "voucher_type").is_some() {
        let codes: HashSet<&str> = data.iter().map(|d| text(d, "item_code")).collect();
        if codes.len() == 1 {
            single = codes.into_iter().next().map(str::to_string);
        }
    }
    let item = match single {
        Some(code) => store::get(ctx.store, "Item", &code)?,
        None => None,
    };
    let voucher_nos = list(filters, "voucher_no");
    if voucher_nos.is_empty() {
        columns.push(column(
            "voucher_type",
            "Voucher Type",
            "Link",
            Some("DocType"),
            120,
        ));
        columns.push(column(
            "voucher_no",
            "Voucher No",
            "Dynamic Link",
            Some("voucher_type"),
            160,
        ));
    }
    if filter(filters, "item_code").is_none() {
        columns.push(column("item_code", "Item Code", "Link", Some("Item"), 120));
        columns.push(column("item_name", "Item Name", "Data", None, 120));
    }
    let warehouses = list(filters, "warehouse");
    let show_warehouse = match warehouses.as_slice() {
        [one] => flag(
            &store::get(ctx.store, "Warehouse", one)?.unwrap_or_default(),
            "is_group",
        ),
        _ => true,
    };
    if show_warehouse {
        columns.push(column("warehouse", "Warehouse", "Link", Some("Warehouse"), 120));
    }
    if item.as_ref().is_none_or(|i| flag(i, "has_serial_no")) {
        columns.push(column("serial_no", "Serial No", "Link", Some("Serial No"), 120));
    }
    if item.as_ref().is_none_or(|i| flag(i, "has_batch_no")) {
        columns.push(column("batch_no", "Batch No", "Link", Some("Batch"), 120));
    }
    columns.push(column("qty", "Qty", "Float", None, 120));
    columns.push(column("incoming_rate", "Incoming Rate", "Float", None, 120));
    columns.push(column(
        "stock_value_difference",
        "Change in Stock Value",
        "Float",
        None,
        120,
    ));
    Ok(columns)
}

fn batch_line(batch: &Row, indent: u32) -> Row {
    let get = |key: &str| batch.get(key).cloned().unwrap_or(Value::Null);
    let mut line = row(vec![("batch_no", get("name")), ("indent", Value::from(indent))]);
    for key in [
        "item",
        "item_name",
        "batch_qty",
        "stock_uom",
        "reference_doctype",
        "reference_name",
        "manufacturing_date",
    ] {
        line.insert(key.into(), get(key));
    }
    line
}

fn add_tree(data: &mut Vec<Row>, children: &HashMap<String, Vec<Row>>, batch: &Row, indent: u32) {
    data.push(batch_line(batch, indent));
    // batas kedalaman menjaga dari rantai parent_batch yang melingkar
    if indent >= 100 {
        return;
    }
    for child in children.get(text(batch, "name")).into_iter().flatten() {
        add_tree(data, children, child, indent + 1);
    }
}

fn batch_split_tree(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let mut columns = vec![
        column("batch_no", "Batch", "Link", Some("Batch"), 260),
        column("item", "Item Code", "Link", Some("Item"), 160),
        column("item_name", "Item Name", "Data", None, 160),
        column("batch_qty", "Batch Qty", "Float", None, 110),
        column("stock_uom", "Stock UOM", "Link", Some("UOM"), 100),
        column("reference_doctype", "Created Via", "Link", Some("DocType"), 120),
        column(
            "reference_name",
            "Reference",
            "Dynamic Link",
            Some("reference_doctype"),
            160,
        ),
        column("manufacturing_date", "Manufacturing Date", "Date", None, 130),
    ];
    let allowed = permitted(ctx, "Item")?;
    let batches = ctx.store.find("Batch", &[])?;
    let visible = |b: &&Row| inside(allowed.as_deref(), text(b, "item"));
    let by_name: HashMap<&str, &Row> = batches.iter().map(|b| (text(b, "name"), b)).collect();
    // anak hasil pemecahan: punya induk dan dokumen rujukan
    let mut children: HashMap<String, Vec<Row>> = HashMap::new();
    for batch in batches.iter().filter(visible) {
        let parent = text(batch, "parent_batch");
        if !parent.is_empty() && !text(batch, "reference_name").is_empty() {
            children
                .entry(parent.to_string())
                .or_default()
                .push(batch.clone());
        }
    }
    for found in children.values_mut() {
        found.sort_by_key(|b| (text(b, "creation").to_string(), text(b, "name").to_string()));
    }

    let mut roots: Vec<&Row> = match filter(filters, "batch") {
        Some(name) => by_name.get(name).copied().into_iter().filter(visible).collect(),
        None => batches
            .iter()
            .filter(visible)
            .filter(|b| text(b, "parent_batch").is_empty() && children.contains_key(text(b, "name")))
            .collect(),
    };
    if let (None, Some(item)) = (filter(filters, "batch"), filter(filters, "item_code")) {
        // batch item itu beserta leluhurnya
        let mut matching: HashSet<&str> = HashSet::new();
        for batch in batches.iter().filter(visible).filter(|b| text(b, "item") == item) {
            let mut current = batch;
            while matching.insert(text(current, "name")) && !text(current, "reference_name").is_empty() {
                match by_name.get(text(current, "parent_batch")) {
                    Some(parent) if visible(parent) => current = parent,
                    _ => break,
                }
            }
        }
        roots.retain(|r| matching.contains(text(r, "name")));
    }
    roots.sort_by_key(|b| (text(b, "batch_id").to_string(), text(b, "name").to_string()));
    let mut data = Vec::new();
    for root in roots {
        add_tree(&mut data, &children, root, 0);
    }
    add_number_labels(
        ctx,
        &mut columns,
        &mut data,
        &[("batch_no", "Batch", "batch_id", false)],
    )?;
    Ok(result(columns, data))
}
