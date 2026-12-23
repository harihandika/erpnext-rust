//! Laporan harga: Item Price Stock (STK-07-017) dan Item Prices (STK-07-018).

use std::collections::{BTreeMap, HashMap};

use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::report::{Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, permissions};

use super::inventory::{permitted, result, row};
use super::{allowed_companies, allowed_warehouses, column, filter, flag, json_number, number, text};

const ITEM_ROLES: &[&str] = &[
    "Item Manager",
    "Stock Manager",
    "Stock User",
    "Sales User",
    "Purchase User",
    "Maintenance User",
    "Accounts User",
    "Manufacturing User",
];

/// Laporan di berkas ini.
pub const REPORTS: [Report; 2] = [
    Report {
        name: "Item Price Stock",
        ref_doctype: "Item",
        roles: ITEM_ROLES,
        add_total_row: false,
        execute: item_price_stock,
    },
    Report {
        name: "Item Prices",
        ref_doctype: "Stock Ledger Entry",
        roles: &["Stock User", "Accounts Manager"],
        add_total_row: false,
        execute: item_prices,
    },
];

/// Item Price berlaku pada `today`.
fn valid(price: &Row, today: &str) -> bool {
    let (from, upto) = (text(price, "valid_from"), text(price, "valid_upto"));
    (from.is_empty() || from <= today) && (upto.is_empty() || upto >= today)
}

fn value(row: &Row, key: &str) -> Value {
    row.get(key).cloned().unwrap_or(Value::Null)
}

fn item_price_stock(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    if !permissions::has_permission(ctx, "Item Price", permissions::Perm::Read, None)? {
        return Err(Error::PermissionDenied(
            "You do not have permission to read Item Price".to_string(),
        ));
    }
    let today = ctx.now().date().format("%Y-%m-%d").to_string();
    let warehouses = allowed_warehouses(ctx)?;
    let items = permitted(ctx, "Item")?;
    let bins = ctx.store.find("Bin", &[])?;
    let wanted = filter(filters, "item_code");
    let mut out = Vec::new();
    for price in ctx.store.find("Item Price", &[])? {
        let code = text(&price, "item_code").to_string();
        if !valid(&price, &today)
            || wanted.is_some_and(|w| w != code)
            || items.as_ref().is_some_and(|i| !i.contains(&code))
        {
            continue;
        }
        let Some(item) = store::get(ctx.store, "Item", &code)? else {
            continue;
        };
        let mut stock: Vec<Option<&Row>> = bins
            .iter()
            .filter(|b| {
                text(b, "item_code") == code
                    && warehouses
                        .as_ref()
                        .is_none_or(|w| w.iter().any(|n| n == text(b, "warehouse")))
            })
            .map(Some)
            .collect();
        if stock.is_empty() {
            stock.push(None);
        }
        for bin in stock {
            let side = |key: &str| {
                if flag(&price, key) {
                    (value(&price, "price_list"), value(&price, "price_list_rate"))
                } else {
                    (json!(""), json!(0.0))
                }
            };
            let (buying_list, buying_rate) = side("buying");
            let (selling_list, selling_rate) = side("selling");
            out.push(row(vec![
                ("item_code", json!(code)),
                ("item_name", value(&price, "item_name")),
                ("brand", value(&price, "brand")),
                ("warehouse", bin.map_or(Value::Null, |b| value(b, "warehouse"))),
                (
                    "stock_available",
                    bin.map_or(json!(0), |b| json_number(number(b, "actual_qty"))),
                ),
                ("stock_uom", value(&item, "stock_uom")),
                ("buying_price_list", buying_list),
                ("buying_rate", buying_rate),
                ("selling_price_list", selling_list),
                ("selling_rate", selling_rate),
                ("uom", value(&price, "uom")),
                ("currency", value(&price, "currency")),
                ("customer", value(&price, "customer")),
                ("supplier", value(&price, "supplier")),
            ]));
        }
    }
    let columns = [
        ("item_code", "Item Code", "Link", Some("Item"), 120),
        ("item_name", "Item Name", "Data", None, 120),
        ("brand", "Brand", "Data", None, 100),
        ("warehouse", "Warehouse", "Link", Some("Warehouse"), 120),
        ("stock_available", "Stock Available", "Float", None, 120),
        ("stock_uom", "Stock UOM", "Link", Some("UOM"), 80),
        (
            "buying_price_list",
            "Buying Price List",
            "Link",
            Some("Price List"),
            120,
        ),
        ("buying_rate", "Buying Rate", "Currency", Some("currency"), 120),
        (
            "selling_price_list",
            "Selling Price List",
            "Link",
            Some("Price List"),
            120,
        ),
        ("selling_rate", "Selling Rate", "Currency", Some("currency"), 120),
        ("currency", "Currency", "Link", Some("Currency"), 80),
        ("uom", "Price UOM", "Link", Some("UOM"), 80),
        ("customer", "Customer", "Link", Some("Customer"), 120),
        ("supplier", "Supplier", "Link", Some("Supplier"), 120),
    ];
    Ok(result(
        columns
            .iter()
            .map(|(f, l, t, o, w)| column(f, l, t, *o, *w))
            .collect(),
        out,
    ))
}

/// `round(x, 2)` Python lalu `repr` float-nya (`10.0`, `12.35`).
fn python_round2(value: f64) -> String {
    let rounded: f64 = format!("{value:.2}").parse().unwrap_or(value);
    let text = format!("{rounded}");
    if text.contains('.') {
        text
    } else {
        format!("{text}.0")
    }
}

fn float(row: &Row, key: &str) -> f64 {
    number(row, key).to_string().parse().unwrap_or(0.0)
}

/// `get_price_list`: label harga per item, `(Selling, Buying)`.
fn price_labels(ctx: &mut Ctx<'_>, today: &str) -> Result<HashMap<String, [Vec<String>; 2]>> {
    let mut lists: HashMap<String, String> = HashMap::new();
    for list in ctx.store.find("Price List", &[("enabled", Value::from(1))])? {
        let code = text(&list, "currency").to_string();
        if let Some(currency) = store::get(ctx.store, "Currency", &code)? {
            let symbol = text(&currency, "symbol").to_string();
            lists.insert(text(&list, "name").to_string(), symbol);
        }
    }
    let mut out: HashMap<String, [Vec<String>; 2]> = HashMap::new();
    for price in ctx.store.find("Item Price", &[])? {
        let list = text(&price, "price_list");
        let Some(symbol) = lists.get(list) else {
            continue;
        };
        if !valid(&price, today) {
            continue;
        }
        let currency = if symbol.is_empty() {
            text(&price, "currency")
        } else {
            symbol
        };
        let mut label = format!(
            "{currency} {} - {list}",
            python_round2(float(&price, "price_list_rate"))
        );
        if !text(&price, "uom").is_empty() {
            label.push_str(&format!(" / {}", text(&price, "uom")));
        }
        let details: Vec<&str> = ["customer", "supplier", "batch_no"]
            .iter()
            .map(|k| text(&price, k))
            .filter(|v| !v.is_empty())
            .collect();
        if !details.is_empty() {
            label.push_str(&format!(" ({})", details.join(", ")));
        }
        let side = usize::from(flag(&price, "buying"));
        out.entry(text(&price, "item_code").to_string()).or_default()[side].push(label);
    }
    Ok(out)
}

/// `get_last_purchase_rate`: harga (per stok UOM) transaksi pembelian terakhir per item.
fn last_purchase_rates(ctx: &mut Ctx<'_>) -> Result<HashMap<String, Decimal>> {
    let mut entries: Vec<(String, String, String, Decimal)> = Vec::new();
    for (doctype, date_field) in [
        ("Purchase Order", "transaction_date"),
        ("Purchase Receipt", "posting_date"),
        ("Purchase Invoice", "posting_date"),
    ] {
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
            .filter(|p| doctype == "Purchase Order" || !flag(p, "is_return"))
            .filter(|p| {
                companies
                    .as_ref()
                    .is_none_or(|c| c.iter().any(|n| n == text(p, "company")))
            })
            .map(|p| (text(p, "name").to_string(), text(p, date_field).to_string()))
            .collect();
        for line in ctx.store.find(&child, &[("parenttype", Value::from(doctype))])? {
            let Some(date) = parents.get(text(&line, "parent")) else {
                continue;
            };
            let factor = number(&line, "conversion_factor");
            if factor.is_zero() {
                continue;
            }
            entries.push((
                text(&line, "item_code").to_string(),
                date.clone(),
                text(&line, "creation").to_string(),
                number(&line, "base_rate") / factor,
            ));
        }
    }
    entries.sort_by(|a, b| (&a.0, &a.1, &a.2).cmp(&(&b.0, &b.1, &b.2)));
    Ok(entries
        .into_iter()
        .map(|(item, _, _, rate)| (item, rate))
        .collect())
}

fn bom_rates(ctx: &mut Ctx<'_>) -> Result<HashMap<String, Decimal>> {
    let mut out = HashMap::new();
    if !ctx.registry.has("BOM") {
        return Ok(out);
    }
    let companies = allowed_companies(ctx, "BOM")?;
    let filters = [("is_active", Value::from(1)), ("is_default", Value::from(1))];
    for bom in ctx.store.find("BOM", &filters)? {
        let quantity = number(&bom, "quantity");
        let permitted = companies
            .as_ref()
            .is_none_or(|c| c.iter().any(|n| n == text(&bom, "company")));
        if permitted && !quantity.is_zero() {
            out.entry(text(&bom, "item").to_string())
                .or_insert_with(|| number(&bom, "base_total_cost") / quantity);
        }
    }
    Ok(out)
}

/// Rata-rata tertimbang `valuation_rate` Bin bersaldo positif.
fn valuation_rates(ctx: &mut Ctx<'_>) -> Result<HashMap<String, Decimal>> {
    let warehouses = allowed_warehouses(ctx)?;
    let mut totals: HashMap<String, (Decimal, Decimal)> = HashMap::new();
    for bin in ctx.store.find("Bin", &[])? {
        let qty = number(&bin, "actual_qty");
        let allowed = warehouses
            .as_ref()
            .is_none_or(|w| w.iter().any(|n| n == text(&bin, "warehouse")));
        if qty > Decimal::ZERO && allowed {
            let total = totals.entry(text(&bin, "item_code").to_string()).or_default();
            total.0 += qty * number(&bin, "valuation_rate");
            total.1 += qty;
        }
    }
    Ok(totals.into_iter().map(|(k, (v, q))| (k, v / q)).collect())
}

fn item_prices(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let today = ctx.now().date().format("%Y-%m-%d").to_string();
    let which = filter(filters, "items");
    let items = permitted(ctx, "Item")?;
    let mut masters: BTreeMap<String, Row> = BTreeMap::new();
    for item in ctx.store.find("Item", &[])? {
        let name = text(&item, "name").to_string();
        let skipped = match which {
            Some("Enabled Items only") => flag(&item, "disabled"),
            Some("Disabled Items only") => !flag(&item, "disabled"),
            _ => false,
        };
        if !skipped && items.as_ref().is_none_or(|i| i.contains(&name)) {
            masters.insert(name, item);
        }
    }
    let labels = price_labels(ctx, &today)?;
    let purchases = last_purchase_rates(ctx)?;
    let boms = bom_rates(ctx)?;
    let valuations = valuation_rates(ctx)?;
    let precision = match ctx.numbers.currency_precision.unwrap_or(0) {
        0 => 2,
        p => p,
    };
    let money = |map: &HashMap<String, Decimal>, key: &str| {
        let value = map.get(key).copied().unwrap_or(Decimal::ZERO);
        json_number(frappe_core::num::rounded(value, precision, ctx.numbers.rounding))
    };
    let mut out = Vec::new();
    for (name, item) in &masters {
        let side = |index: usize| {
            labels
                .get(name)
                .filter(|l| !l[index].is_empty())
                .map_or(Value::Null, |l| json!(l[index].join(", ")))
        };
        out.push(row(vec![
            ("item", json!(name)),
            ("item_name", value(item, "item_name")),
            ("item_group", value(item, "item_group")),
            ("brand", value(item, "brand")),
            ("description", value(item, "description")),
            ("uom", value(item, "stock_uom")),
            ("last_purchase_rate", money(&purchases, name)),
            ("valuation_rate", money(&valuations, name)),
            ("sales_price_list", side(0)),
            ("purchase_price_list", side(1)),
            ("bom_rate", money(&boms, name)),
        ]));
    }
    let columns = [
        ("item", "Item", "Link", Some("Item"), 100),
        ("item_name", "Item Name", "Data", None, 150),
        ("item_group", "Item Group", "Link", Some("Item Group"), 125),
        ("brand", "Brand", "Data", None, 100),
        ("description", "Description", "Data", None, 150),
        ("uom", "UOM", "Link", Some("UOM"), 80),
        ("last_purchase_rate", "Last Purchase Rate", "Currency", None, 90),
        ("valuation_rate", "Valuation Rate", "Currency", None, 80),
        ("sales_price_list", "Sales Price List", "Data", None, 180),
        ("purchase_price_list", "Purchase Price List", "Data", None, 180),
        ("bom_rate", "BOM Rate", "Currency", None, 90),
    ];
    Ok(result(
        columns
            .iter()
            .map(|(f, l, t, o, w)| column(f, l, t, *o, *w))
            .collect(),
        out,
    ))
}
