//! Laporan Stock Balance (STK-07-042). Port inti `stock/report/stock_balance/stock_balance.py`.
//!
//! Satu baris per (item, gudang): saldo awal, masuk, keluar, dan saldo akhir (qty dan nilai) dari Stock Ledger
//! Entry sampai `to_date`. Voucher pembukaan (Stock Entry `is_opening`, Stock Reconciliation `Opening Stock`) ikut
//! saldo awal; Stock Reconciliation dihitung dari selisih terhadap saldo berjalan.
//!
//! Belum: Stock Closing Balance, Inventory Dimension, Adjustment Entry (netting), rate pool, `reserved_stock` dari
//! Stock Reservation Entry (selalu 0), umur stok, atribut varian, dan kolom UOM alternatif.

use std::collections::{HashMap, HashSet};

use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::query::{Kind, Op, StoreQuery};
use frappe_core::report::{Column, Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, single};

use super::{
    active_entries, column, condition, filter, flag, in_subtrees, include_uom, json_number, list, number,
    reposting_message, sle_query, text, with_iso_dates,
};
use crate::common::{Precision, decimal, float};

/// Definisi laporan.
pub const REPORT: Report = Report {
    name: "Stock Balance",
    ref_doctype: "Stock Ledger Entry",
    roles: &["Stock User", "Accounts Manager"],
    add_total_row: true,
    execute,
};

/// Kolom yang ikut dikonversi `include_uom`.
const CONVERTIBLE: &[(&str, &str)] = &[
    ("bal_qty", "qty"),
    ("opening_qty", "qty"),
    ("in_qty", "qty"),
    ("out_qty", "qty"),
    ("val_rate", "rate"),
    ("reserved_stock", "qty"),
];

const CURRENCY: &str = "Company:company:default_currency";

fn columns(filters: &Row) -> Vec<Column> {
    let valuation = filter(filters, "valuation_field_type").unwrap_or("Currency");
    let valuation_options = (valuation == "Currency").then_some(CURRENCY);
    vec![
        column("item_code", "Item", "Link", Some("Item"), 100),
        column("item_name", "Item Name", "Data", None, 150),
        column("item_group", "Item Group", "Link", Some("Item Group"), 100),
        column("warehouse", "Warehouse", "Link", Some("Warehouse"), 100),
        column("stock_uom", "Stock UOM", "Link", Some("UOM"), 90),
        column("bal_qty", "Balance Qty", "Float", None, 100),
        column("bal_val", "Balance Value", "Currency", Some(CURRENCY), 100),
        column("opening_qty", "Opening Qty", "Float", None, 100),
        column("opening_val", "Opening Value", "Currency", Some(CURRENCY), 110),
        column("in_qty", "In Qty", "Float", None, 80),
        column("in_val", "In Value", "Float", None, 80),
        column("out_qty", "Out Qty", "Float", None, 80),
        column("out_val", "Out Value", "Float", None, 80),
        column("val_rate", "Valuation Rate", valuation, valuation_options, 90),
        column("reserved_stock", "Reserved Stock", "Float", None, 80),
        column("company", "Company", "Link", Some("Company"), 100),
    ]
}

#[derive(Debug, Default)]
struct Balance {
    item_code: String,
    warehouse: String,
    company: String,
    item_name: String,
    item_group: String,
    stock_uom: String,
    opening_qty: Decimal,
    opening_val: Decimal,
    in_qty: Decimal,
    in_val: Decimal,
    out_qty: Decimal,
    out_val: Decimal,
    bal_qty: Decimal,
    bal_val: Decimal,
    val_rate: Decimal,
}

/// Item yang lolos filter `item_group` (beserta turunannya) dan `brand`, diingat per kode.
struct Items {
    groups: Option<Vec<String>>,
    brand: Option<String>,
    seen: HashMap<String, Option<Row>>,
}

impl Items {
    fn new(ctx: &mut Ctx<'_>, filters: &Row) -> Result<Items> {
        let groups = match filter(filters, "item_group") {
            Some(group) => {
                let range = store::get(ctx.store, "Item Group", group)?
                    .map(|g| (number(&g, "lft"), number(&g, "rgt")));
                let mut names = vec![group.to_string()];
                if let Some((lft, rgt)) = range {
                    names.extend(
                        ctx.store
                            .find("Item Group", &[])?
                            .iter()
                            .filter(|g| number(g, "lft") > lft && number(g, "rgt") < rgt)
                            .map(|g| text(g, "name").to_string()),
                    );
                }
                Some(names)
            }
            None => None,
        };
        Ok(Items {
            groups,
            brand: filter(filters, "brand").map(str::to_string),
            seen: HashMap::new(),
        })
    }

    fn get(&mut self, ctx: &mut Ctx<'_>, code: &str) -> Result<Option<&Row>> {
        if self.seen.contains_key(code) {
            return Ok(self.seen.get(code).and_then(Option::as_ref));
        }
        let found = store::get(ctx.store, "Item", code)?.filter(|item| {
            self.groups
                .as_ref()
                .is_none_or(|g| g.iter().any(|g| g == text(item, "item_group")))
                && self.brand.as_ref().is_none_or(|b| b == text(item, "brand"))
        });
        Ok(self.seen.entry(code.to_string()).or_insert(found).as_ref())
    }
}

/// Nama voucher pembukaan stok per jenis dokumen.
pub(super) type OpeningVouchers = HashMap<&'static str, HashSet<String>>;

/// `get_opening_vouchers`: dibaca sekaligus, karena satu periode bisa memuat puluhan ribu voucher.
pub(super) fn opening_vouchers(ctx: &mut Ctx<'_>, to_date: &str) -> Result<OpeningVouchers> {
    let mut found = HashMap::new();
    for (kind, field, expected) in [
        ("Stock Entry", "is_opening", "Yes"),
        ("Stock Reconciliation", "purpose", "Opening Stock"),
    ] {
        let query = StoreQuery {
            columns: vec!["name".into()],
            conditions: vec![
                condition("docstatus", Kind::Number, Op::Eq, 1),
                condition("posting_date", Kind::Date, Op::Le, to_date),
                condition(field, Kind::Text, Op::Eq, expected),
            ],
            ..StoreQuery::default()
        };
        let rows = ctx.store.query(kind, &query)?;
        found.insert(kind, rows.iter().map(|r| text(r, "name").to_string()).collect());
    }
    Ok(found)
}

/// Apakah voucher entri ini pembukaan stok.
pub(super) fn is_opening(vouchers: &OpeningVouchers, entry: &Row) -> bool {
    vouchers
        .get(text(entry, "voucher_type"))
        .is_some_and(|names| names.contains(text(entry, "voucher_no")))
}

/// Kolom Stock Ledger Entry yang dipakai laporan ini dan Serial and Batch Wise Stock Balance.
const ENTRY_FIELDS: &[&str] = &[
    "item_code",
    "warehouse",
    "company",
    "posting_date",
    "posting_datetime",
    "creation",
    "voucher_type",
    "voucher_no",
    "actual_qty",
    "qty_after_transaction",
    "stock_value",
    "stock_value_difference",
    "valuation_rate",
    "is_adjustment_entry",
    "batch_no",
    "serial_no",
    "serial_and_batch_bundle",
];

/// Stock Ledger Entry aktif sampai `to_date` (`YYYY-MM-DD`) menurut filter company dan gudang, urut posting.
pub(super) fn entries(ctx: &mut Ctx<'_>, filters: &Row, to_date: &str) -> Result<Vec<Row>> {
    let mut query = sle_query(ENTRY_FIELDS);
    query
        .conditions
        .push(condition("posting_date", Kind::Date, Op::Le, to_date));
    if let Some(company) = filter(filters, "company") {
        query
            .conditions
            .push(condition("company", Kind::Text, Op::Eq, company));
    }
    let codes = list(filters, "item_code");
    let warehouses = list(filters, "warehouse");
    let kind = filter(filters, "warehouse_type");
    let allowed = if !warehouses.is_empty() || kind.is_some() {
        let all = ctx.store.find("Warehouse", &[])?;
        let mut names = if warehouses.is_empty() {
            all.iter().map(|w| text(w, "name").to_string()).collect()
        } else {
            in_subtrees(&all, &warehouses)?
        };
        if let Some(kind) = kind {
            let matching: HashSet<_> = all
                .iter()
                .filter(|w| text(w, "warehouse_type") == kind)
                .map(|w| text(w, "name"))
                .collect();
            names.retain(|name| matching.contains(name.as_str()));
        }
        Some(names)
    } else {
        None
    };
    let mut rows = active_entries(
        ctx,
        query,
        (!codes.is_empty()).then_some(codes.as_slice()),
        allowed.as_deref(),
    )?;
    rows.sort_by(|a, b| {
        (text(a, "posting_datetime"), text(a, "creation"))
            .cmp(&(text(b, "posting_datetime"), text(b, "creation")))
    });
    Ok(rows)
}

pub(super) fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let filters = &with_iso_dates(filters)?;
    let (Some(from_date), Some(to_date)) = (filter(filters, "from_date"), filter(filters, "to_date")) else {
        return Err(Error::validation("From Date and To Date are required"));
    };
    if from_date > to_date {
        return Err(Error::validation("From Date must be before To Date"));
    }
    let message = reposting_message(ctx)?;
    let currency = match filter(filters, "company") {
        Some(company) => store::get(ctx.store, "Company", company)?
            .map(|c| text(&c, "default_currency").to_string())
            .unwrap_or_default(),
        None if ctx.registry.has("Global Defaults") => {
            single::get_value(ctx, "Global Defaults", "default_currency")?
                .as_str()
                .unwrap_or("")
                .to_string()
        }
        None => String::new(),
    };
    let precision = Precision::of(ctx);
    let round = |value: Decimal| precision.qty(float(value));

    let mut items = Items::new(ctx, filters)?;
    let vouchers = opening_vouchers(ctx, to_date)?;
    let mut index: HashMap<(String, String), usize> = HashMap::new();
    let mut balances: Vec<Balance> = Vec::new();
    for entry in entries(ctx, filters, to_date)? {
        let code = text(&entry, "item_code");
        let Some(item) = items.get(ctx, code)? else {
            continue;
        };
        let warehouse = text(&entry, "warehouse");
        let at = *index
            .entry((code.to_string(), warehouse.to_string()))
            .or_insert_with(|| {
                balances.push(Balance {
                    item_code: code.to_string(),
                    warehouse: warehouse.to_string(),
                    company: text(&entry, "company").to_string(),
                    item_name: text(item, "item_name").to_string(),
                    item_group: text(item, "item_group").to_string(),
                    stock_uom: text(item, "stock_uom").to_string(),
                    ..Balance::default()
                });
                balances.len() - 1
            });
        let row = &mut balances[at];
        let voucher_type = text(&entry, "voucher_type");
        let reconciled = voucher_type == "Stock Reconciliation"
            && !flag(&entry, "is_adjustment_entry")
            && text(&entry, "batch_no").is_empty();
        let (qty, value) = if reconciled {
            (
                number(&entry, "qty_after_transaction") - row.bal_qty,
                number(&entry, "stock_value") - row.bal_val,
            )
        } else {
            (
                number(&entry, "actual_qty"),
                number(&entry, "stock_value_difference"),
            )
        };
        row.val_rate = number(&entry, "valuation_rate");
        let date = text(&entry, "posting_date");
        if date < from_date || is_opening(&vouchers, &entry) {
            row.opening_qty += qty;
            row.opening_val += value;
        } else {
            if round(qty) >= 0.0 {
                row.in_qty += qty;
            } else {
                row.out_qty += qty.abs();
            }
            if round(value) >= 0.0 {
                row.in_val += value;
            } else {
                row.out_val += value.abs();
            }
        }
        row.bal_qty += qty;
        row.bal_val += value;
    }

    let include_zero = flag(filters, "include_zero_stock_items");
    let uom = filter(filters, "include_uom");
    let mut rows = Vec::new();
    let mut factors = Vec::new();
    for b in balances {
        let numbers = [
            ("opening_qty", b.opening_qty),
            ("opening_val", b.opening_val),
            ("in_qty", b.in_qty),
            ("in_val", b.in_val),
            ("out_qty", b.out_qty),
            ("out_val", b.out_val),
            ("bal_qty", b.bal_qty),
            ("bal_val", b.bal_val),
        ];
        // `filter_items_with_no_transactions`: baris tanpa angka dibuang
        if numbers.iter().all(|(_, v)| round(*v) == 0.0) {
            continue;
        }
        if !include_zero && round(b.bal_qty) == 0.0 && round(b.bal_val) == 0.0 {
            continue;
        }
        if let Some(uom) = uom {
            let factor = ctx
                .store
                .find(
                    "UOM Conversion Detail",
                    &[("parent", Value::from(b.item_code.as_str()))],
                )?
                .iter()
                .find(|d| text(d, "uom") == uom)
                .map(|d| number(d, "conversion_factor"));
            factors.push(factor);
        }
        let mut row = Row::new();
        for (field, value) in [
            ("item_code", &b.item_code),
            ("warehouse", &b.warehouse),
            ("company", &b.company),
            ("item_name", &b.item_name),
            ("item_group", &b.item_group),
            ("stock_uom", &b.stock_uom),
            ("currency", &currency),
        ] {
            row.insert(field.into(), Value::from(value.as_str()));
        }
        for (field, value) in numbers {
            row.insert(field.into(), json_number(decimal(round(value))));
        }
        row.insert("val_rate".into(), json_number(b.val_rate));
        row.insert("reserved_stock".into(), Value::from(0));
        rows.push(row);
    }
    let mut columns = columns(filters);
    include_uom(&mut columns, &mut rows, uom, CONVERTIBLE, &factors);
    Ok(ReportResult {
        columns,
        result: rows,
        message,
        ..ReportResult::default()
    })
}
