//! Laporan pergerakan: Available Batch Report (STK-07-001), Item Wise Consumption (022), Landed Cost Report
//! (026), dan Negative Batch Report (028).
//!
//! Label ID fisik serial/batch (`prepare_serial_batch_report`) belum: kolom berisi nama dokumen.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::report::{Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

use super::inventory::{result, row};
use super::{allowed_companies, column, date_range, filter, flag, in_subtrees, json_number, number, text};

/// Laporan di berkas ini.
pub const REPORTS: [Report; 4] = [
    Report {
        name: "Available Batch Report",
        ref_doctype: "Stock Ledger Entry",
        roles: &["Stock User", "Accounts Manager"],
        add_total_row: true,
        execute: available_batches,
    },
    Report {
        name: "Item Wise Consumption",
        ref_doctype: "Stock Ledger Entry",
        roles: &["Stock User", "Accounts Manager"],
        add_total_row: true,
        execute: consumption,
    },
    Report {
        name: "Landed Cost Report",
        ref_doctype: "Landed Cost Voucher",
        roles: &["Stock Manager", "Stock User", "Purchase Manager", "Purchase User"],
        add_total_row: false,
        execute: landed_cost,
    },
    Report {
        name: "Negative Batch Report",
        ref_doctype: "Serial and Batch Bundle",
        roles: &[
            "System Manager",
            "Purchase User",
            "Purchase Manager",
            "Stock User",
            "Stock Manager",
            "Delivery User",
            "Delivery Manager",
            "Manufacturing User",
            "Manufacturing Manager",
        ],
        add_total_row: false,
        execute: negative_batches,
    },
];

type Spec = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    u32,
);

fn table(columns: &[Spec], rows: Vec<Row>) -> ReportResult {
    result(
        columns
            .iter()
            .map(|(f, l, t, o, w)| column(f, l, t, *o, *w))
            .collect(),
        rows,
    )
}

fn value(row: &Row, key: &str) -> Value {
    row.get(key).cloned().unwrap_or(Value::Null)
}

fn permits(companies: Option<&[String]>, company: &str) -> bool {
    companies.is_none_or(|c| c.iter().any(|n| n == company))
}

/// Entri ledger yang tidak batal beserta qty per batch: dari `batch_no` atau baris bundle.
fn batch_movements(ctx: &mut Ctx<'_>) -> Result<Vec<(Row, String, Decimal)>> {
    let ledger = ctx
        .store
        .find("Stock Ledger Entry", &[("is_cancelled", Value::from(0))])?;
    let mut bundles: HashMap<String, Vec<(String, Decimal)>> = HashMap::new();
    if ctx.registry.has("Serial and Batch Entry") {
        for entry in ctx.store.find("Serial and Batch Entry", &[])? {
            let batch = text(&entry, "batch_no");
            if !batch.is_empty() {
                bundles
                    .entry(text(&entry, "parent").to_string())
                    .or_default()
                    .push((batch.to_string(), number(&entry, "qty")));
            }
        }
    }
    let mut out = Vec::new();
    for sle in ledger {
        let batch = text(&sle, "batch_no").to_string();
        if !batch.is_empty() {
            let qty = number(&sle, "actual_qty");
            out.push((sle, batch, qty));
        } else if let Some(entries) = bundles.get(text(&sle, "serial_and_batch_bundle")) {
            for (batch, qty) in entries {
                out.push((sle.clone(), batch.clone(), *qty));
            }
        }
    }
    Ok(out)
}

fn available_batches(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let Some(to_date) = filter(filters, "to_date") else {
        return Err(Error::validation("To Date is mandatory"));
    };
    let companies = allowed_companies(ctx, "Stock Ledger Entry")?;
    let company = filter(filters, "company");
    let item = filter(filters, "item_code");
    let batch_filter = filter(filters, "batch_no");
    let expired = filters
        .get("include_expired_batches")
        .is_some_and(|v| v != &json!(0));
    let show_name = filters.get("show_item_name").is_some_and(|v| v != &json!(0));
    let all = ctx.store.find("Warehouse", &[])?;
    let warehouses: Option<Vec<String>> =
        match (filter(filters, "warehouse"), filter(filters, "warehouse_type")) {
            (Some(name), _) => Some(in_subtrees(&all, &[name.to_string()])?),
            (None, Some(kind)) => Some(
                all.iter()
                    .filter(|w| text(w, "warehouse_type") == kind)
                    .map(|w| text(w, "name").to_string())
                    .collect(),
            ),
            (None, None) => None,
        };
    let groups: HashSet<String> = all
        .iter()
        .filter(|w| flag(w, "is_group"))
        .map(|w| text(w, "name").to_string())
        .collect();
    let batches: HashMap<String, Row> = ctx
        .store
        .find("Batch", &[])?
        .into_iter()
        .map(|b| (text(&b, "name").to_string(), b))
        .collect();
    let mut totals: BTreeMap<(String, String, String, String), Decimal> = BTreeMap::new();
    for (sle, batch, qty) in batch_movements(ctx)? {
        let Some(found) = batches.get(&batch) else {
            continue;
        };
        let (code, warehouse) = (text(&sle, "item_code"), text(&sle, "warehouse"));
        let expiry = text(found, "expiry_date");
        let skipped = company.is_some_and(|c| c != text(&sle, "company"))
            || !permits(companies.as_deref(), text(&sle, "company"))
            || item.is_some_and(|i| i != code)
            || batch_filter.is_some_and(|b| b != batch)
            || (!expired && !expiry.is_empty() && expiry < to_date)
            || text(&sle, "posting_date") > to_date
            || warehouses
                .as_ref()
                .is_some_and(|w| groups.contains(warehouse) || !w.iter().any(|n| n == warehouse));
        if skipped {
            continue;
        }
        let key = (
            text(found, "batch_id").to_string(),
            code.to_string(),
            warehouse.to_string(),
            batch,
        );
        *totals.entry(key).or_default() += qty;
    }
    let out = totals
        .into_iter()
        .filter(|(_, qty)| !qty.is_zero())
        .map(|((_, code, warehouse, batch), qty)| {
            let found = batches.get(&batch);
            let mut out = row(vec![
                ("item_code", json!(code)),
                ("warehouse", json!(warehouse)),
                ("batch_no", json!(batch)),
                (
                    "expiry_date",
                    found.map_or(Value::Null, |b| value(b, "expiry_date")),
                ),
                ("balance_qty", json_number(qty)),
            ]);
            if show_name {
                let name = found.map_or(Value::Null, |b| value(b, "item_name"));
                out.insert("item_name".to_string(), name);
            }
            out
        })
        .collect();
    let mut columns: Vec<Spec> = vec![
        ("item_code", "Item Code", "Link", Some("Item"), 200),
        ("warehouse", "Warehouse", "Link", Some("Warehouse"), 200),
        ("batch_no", "Batch No", "Link", Some("Batch"), 150),
        ("expiry_date", "Expiry Date", "Date", None, 120),
        ("balance_qty", "Balance Qty", "Float", None, 150),
    ];
    if show_name {
        columns.insert(1, ("item_name", "Item Name", "Link", Some("Item"), 200));
    }
    Ok(table(&columns, out))
}

/// `get_suppliers_details`: pemasok per item stok dari Purchase Receipt dan Purchase Invoice.
fn suppliers(ctx: &mut Ctx<'_>) -> Result<HashMap<String, BTreeSet<String>>> {
    let stock: HashSet<String> = ctx
        .store
        .find("Item", &[("is_stock_item", Value::from(1))])?
        .iter()
        .map(|i| text(i, "name").to_string())
        .collect();
    let mut out: HashMap<String, BTreeSet<String>> = HashMap::new();
    for doctype in ["Purchase Receipt", "Purchase Invoice"] {
        let child = format!("{doctype} Item");
        if !ctx.registry.has(doctype) || !ctx.registry.has(&child) {
            continue;
        }
        let companies = allowed_companies(ctx, doctype)?;
        let parents: HashMap<String, String> = ctx
            .store
            .find(doctype, &[("docstatus", Value::from(1))])?
            .iter()
            .filter(|p| doctype != "Purchase Invoice" || flag(p, "update_stock"))
            .filter(|p| permits(companies.as_deref(), text(p, "company")))
            .map(|p| (text(p, "name").to_string(), text(p, "supplier").to_string()))
            .collect();
        for line in ctx.store.find(&child, &[("parenttype", Value::from(doctype))])? {
            let code = text(&line, "item_code");
            let Some(supplier) = parents.get(text(&line, "parent")) else {
                continue;
            };
            if !stock.contains(code) {
                continue;
            }
            // Purchase Invoice hanya mengisi item yang belum punya pemasok dari Purchase Receipt
            if doctype == "Purchase Receipt" {
                out.entry(code.to_string()).or_default().insert(supplier.clone());
            } else {
                out.entry(code.to_string())
                    .or_insert_with(|| BTreeSet::from([supplier.clone()]));
            }
        }
    }
    Ok(out)
}

fn consumption(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let range = match (filter(filters, "from_date"), filter(filters, "to_date")) {
        (Some(_), Some(_)) => Some(date_range(filters)?),
        _ => None,
    };
    let companies = allowed_companies(ctx, "Stock Ledger Entry")?;
    let mut ledger = ctx
        .store
        .find("Stock Ledger Entry", &[("is_cancelled", Value::from(0))])?;
    ledger.sort_by(|a, b| {
        (text(a, "item_code"), text(a, "posting_datetime"))
            .cmp(&(text(b, "item_code"), text(b, "posting_datetime")))
    });
    let transfers: HashSet<String> = if ctx.registry.has("Stock Entry Detail") {
        ctx.store
            .find("Stock Entry Detail", &[])?
            .iter()
            .filter(|d| !text(d, "s_warehouse").is_empty() && !text(d, "t_warehouse").is_empty())
            .map(|d| text(d, "name").to_string())
            .collect()
    } else {
        HashSet::new()
    };
    // (konsumsi qty, konsumsi nilai, kirim qty, kirim nilai)
    let mut totals: BTreeMap<String, [Decimal; 4]> = BTreeMap::new();
    for sle in ledger {
        let kind = text(&sle, "voucher_type");
        let sales = matches!(kind, "Delivery Note" | "Sales Invoice");
        let qty = number(&sle, "actual_qty");
        let date = text(&sle, "posting_date");
        let skipped = !(qty < Decimal::ZERO || sales)
            || kind == "Stock Reconciliation"
            || range.is_some_and(|(from, to)| date < from || date > to)
            || !permits(companies.as_deref(), text(&sle, "company"))
            || (kind == "Stock Entry" && transfers.contains(text(&sle, "voucher_detail_no")));
        if skipped {
            continue;
        }
        let value = number(&sle, "stock_value_difference");
        let total = totals.entry(text(&sle, "item_code").to_string()).or_default();
        if sales {
            total[2] -= qty;
            total[3] -= value;
        } else if !matches!(kind, "Purchase Receipt" | "Purchase Invoice") {
            total[0] -= qty;
            total[1] -= value;
        }
    }
    let suppliers = suppliers(ctx)?;
    let supplier = filter(filters, "supplier");
    let mut out = Vec::new();
    for (code, total) in totals {
        let own = suppliers.get(&code);
        if supplier.is_some_and(|s| !own.is_some_and(|o| o.contains(s))) || total.iter().all(Decimal::is_zero)
        {
            continue;
        }
        let Some(item) = store::get(ctx.store, "Item", &code)? else {
            continue;
        };
        let names: Vec<&str> = own.into_iter().flatten().map(String::as_str).collect();
        out.push(row(vec![
            ("item", json!(code)),
            ("item_name", value(&item, "item_name")),
            ("description", value(&item, "description")),
            ("uom", value(&item, "stock_uom")),
            ("consumed_qty", json_number(total[0])),
            ("consumed_amount", json_number(total[1])),
            ("delivered_qty", json_number(total[2])),
            ("delivered_amount", json_number(total[3])),
            ("total_qty", json_number(total[0] + total[2])),
            ("total_amount", json_number(total[1] + total[3])),
            ("supplier(s)", json!(names.join(","))),
        ]));
    }
    Ok(table(
        &[
            ("item", "Item", "Link", Some("Item"), 100),
            ("item_name", "Item Name", "Data", None, 100),
            ("description", "Description", "Data", None, 150),
            ("uom", "UOM", "Link", Some("UOM"), 90),
            ("consumed_qty", "Consumed Qty", "Float", None, 110),
            ("consumed_amount", "Consumed Amount", "Currency", None, 130),
            ("delivered_qty", "Delivered Qty", "Float", None, 110),
            ("delivered_amount", "Delivered Amount", "Currency", None, 130),
            ("total_qty", "Total Qty", "Float", None, 110),
            ("total_amount", "Total Amount", "Currency", None, 130),
            ("supplier(s)", "Supplier(s)", "Data", None, 250),
        ],
        out,
    ))
}

fn landed_cost(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let company = filter(filters, "company").unwrap_or("");
    let range = match (filter(filters, "from_date"), filter(filters, "to_date")) {
        (Some(_), Some(_)) => Some(date_range(filters)?),
        _ => None,
    };
    let currency = store::get(ctx.store, "Company", company)?
        .map(|c| value(&c, "default_currency"))
        .unwrap_or_default();
    let mut vouchers = ctx
        .store
        .find("Landed Cost Voucher", &[("docstatus", Value::from(1))])?;
    vouchers.retain(|v| {
        let date = text(v, "posting_date");
        text(v, "company") == company && range.is_none_or(|(from, to)| date >= from && date <= to)
    });
    vouchers.sort_by(|a, b| text(a, "name").cmp(text(b, "name")));
    let by_index = |mut rows: Vec<Row>| {
        rows.sort_by_key(|r| number(r, "idx"));
        rows
    };
    let kind = filter(filters, "raw_material_voucher_type");
    let no = filter(filters, "raw_material_voucher_no");
    let mut out = Vec::new();
    for voucher in vouchers {
        let name = text(&voucher, "name").to_string();
        let parent = [("parent", Value::from(name.as_str()))];
        let receipts = by_index(ctx.store.find("Landed Cost Purchase Receipt", &parent)?);
        let items = ctx.store.find("Landed Cost Item", &parent)?;
        let mut first = true;
        for receipt in receipts {
            let (doctype, document) = (
                text(&receipt, "receipt_document_type"),
                text(&receipt, "receipt_document"),
            );
            if kind.is_some_and(|k| k != doctype) || no.is_some_and(|n| n != document) {
                continue;
            }
            let charges: Decimal = items
                .iter()
                .filter(|i| {
                    text(i, "receipt_document_type") == doctype && text(i, "receipt_document") == document
                })
                .map(|i| number(i, "applicable_charges"))
                .sum();
            let mut line = row(vec![
                ("landed_cost", json_number(charges)),
                ("voucher_type", json!(doctype)),
                ("voucher_no", json!(document)),
                ("currency", currency.clone()),
            ]);
            if first {
                line.insert("name".to_string(), name.clone().into());
                first = false;
            }
            out.push(line);
        }
        if first {
            continue;
        }
        if ctx.registry.has("Landed Cost Vendor Invoice") {
            for invoice in by_index(ctx.store.find("Landed Cost Vendor Invoice", &parent)?) {
                out.push(row(vec![("vendor_invoice", value(&invoice, "vendor_invoice"))]));
            }
        }
    }
    Ok(table(
        &[
            ("name", "Landed Cost Id", "Link", Some("Landed Cost Voucher"), 150),
            ("landed_cost", "Landed Cost", "Currency", Some("currency"), 120),
            ("currency", "Currency", "Link", Some("Currency"), 80),
            (
                "voucher_type",
                "Purchase Voucher Type",
                "Link",
                Some("DocType"),
                200,
            ),
            (
                "voucher_no",
                "Purchase Voucher No",
                "Dynamic Link",
                Some("voucher_type"),
                220,
            ),
            (
                "vendor_invoice",
                "Vendor Invoice",
                "Link",
                Some("Purchase Invoice"),
                200,
            ),
        ],
        out,
    ))
}

fn negative_batches(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let companies = allowed_companies(ctx, "Warehouse")?;
    let company = filter(filters, "company");
    let wanted = filter(filters, "warehouse");
    let item = filter(filters, "item_code");
    let warehouses: HashSet<String> = ctx
        .store
        .find("Warehouse", &[])?
        .iter()
        .filter(|w| !flag(w, "disabled") && !flag(w, "is_group"))
        .filter(|w| company.is_none_or(|c| c == text(w, "company")))
        .filter(|w| wanted.is_none_or(|n| n == text(w, "name")))
        .filter(|w| permits(companies.as_deref(), text(w, "company")))
        .map(|w| text(w, "name").to_string())
        .collect();
    let batches: HashSet<String> = ctx
        .store
        .find("Batch", &[])?
        .iter()
        .filter(|b| item.is_none_or(|i| i == text(b, "item")))
        .map(|b| text(b, "name").to_string())
        .collect();
    let mut movements = batch_movements(ctx)?;
    movements.sort_by(|a, b| {
        (text(&a.0, "posting_datetime"), text(&a.0, "creation"))
            .cmp(&(text(&b.0, "posting_datetime"), text(&b.0, "creation")))
    });
    let precision = match ctx.numbers.float_precision.unwrap_or(0) {
        0 => 2,
        p => p,
    };
    let mut balances: HashMap<(String, String), Decimal> = HashMap::new();
    let mut reported: HashSet<(String, String)> = HashSet::new();
    let mut out = Vec::new();
    for (sle, batch, qty) in movements {
        let warehouse = text(&sle, "warehouse").to_string();
        if !warehouses.contains(&warehouse) || !batches.contains(&batch) {
            continue;
        }
        let key = (warehouse.clone(), batch.clone());
        let balance = balances.entry(key.clone()).or_default();
        let previous = *balance;
        *balance += qty;
        if frappe_core::num::rounded(*balance, precision, ctx.numbers.rounding) < Decimal::ZERO
            && reported.insert(key)
        {
            out.push(row(vec![
                ("posting_date", value(&sle, "posting_datetime")),
                ("batch_no", json!(batch)),
                ("item_code", value(&sle, "item_code")),
                ("warehouse", json!(warehouse)),
                ("previous_qty", json_number(previous)),
                ("actual_qty", json_number(qty)),
                ("qty_after_transaction", json_number(*balance)),
                ("voucher_type", value(&sle, "voucher_type")),
                ("voucher_no", value(&sle, "voucher_no")),
            ]));
        }
    }
    Ok(table(
        &[
            ("posting_date", "Posting Datetime", "Datetime", None, 160),
            ("batch_no", "Batch No", "Link", Some("Batch"), 120),
            ("item_code", "Item Code", "Link", Some("Item"), 150),
            ("warehouse", "Warehouse", "Link", Some("Warehouse"), 160),
            ("previous_qty", "Previous Qty", "Float", None, 130),
            ("actual_qty", "Transaction Qty", "Float", None, 130),
            (
                "qty_after_transaction",
                "Qty After Transaction",
                "Float",
                None,
                180,
            ),
            ("voucher_type", "Document Type", "Link", Some("DocType"), 130),
            (
                "voucher_no",
                "Document No",
                "Dynamic Link",
                Some("voucher_type"),
                130,
            ),
        ],
        out,
    ))
}
