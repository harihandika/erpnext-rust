//! Laporan struktur item: BOM Search (STK-07-003), Item Variant Details (020), Item Where Used (021), dan
//! Product Bundle Balance (029).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::ToPrimitive;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::report::{Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, nestedset, permissions, single};

use erp_stock_core::item::item_conversion_factor;

use super::inventory::{permitted, result, row};
use super::{
    allowed_companies, allowed_warehouses, column, filter, flag, in_subtrees, json_number, list, number,
    scrub, text,
};

/// Laporan di berkas ini.
pub const REPORTS: [Report; 4] = [
    Report {
        name: "BOM Search",
        ref_doctype: "BOM",
        roles: &["Manufacturing Manager", "Manufacturing User"],
        add_total_row: false,
        execute: bom_search,
    },
    Report {
        name: "Item Variant Details",
        ref_doctype: "Item",
        roles: &[
            "Maintenance User",
            "Accounts User",
            "Stock User",
            "Stock Manager",
            "Purchase User",
            "Sales User",
            "Manufacturing User",
            "Item Manager",
        ],
        add_total_row: false,
        execute: variant_details,
    },
    Report {
        name: "Item Where Used",
        ref_doctype: "Item",
        roles: &[
            "Stock User",
            "Stock Manager",
            "Manufacturing User",
            "Manufacturing Manager",
            "Item Manager",
        ],
        add_total_row: false,
        execute: where_used,
    },
    Report {
        name: "Product Bundle Balance",
        ref_doctype: "Stock Ledger Entry",
        roles: &["Stock User"],
        add_total_row: false,
        execute: bundle_balance,
    },
];

type Spec = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    u32,
);

fn columns(specs: &[Spec]) -> Vec<frappe_core::report::Column> {
    specs
        .iter()
        .map(|(f, l, t, o, w)| column(f, l, t, *o, *w))
        .collect()
}

fn value(row: &Row, key: &str) -> Value {
    row.get(key).cloned().unwrap_or(Value::Null)
}

fn names(rows: &[Row]) -> HashSet<String> {
    rows.iter().map(|r| text(r, "name").to_string()).collect()
}

/// Baris tabel anak `doctype` tersubmit (atau kosong bila DocType tidak terdaftar).
fn submitted_lines(ctx: &mut Ctx<'_>, doctype: &str, parenttype: &str) -> Result<Vec<Row>> {
    if !ctx.registry.has(doctype) {
        return Ok(Vec::new());
    }
    let filters = [
        ("parenttype", Value::from(parenttype)),
        ("docstatus", Value::from(1)),
    ];
    let mut rows = ctx.store.find(doctype, &filters)?;
    rows.sort_by(|a, b| (text(a, "parent"), number(a, "idx")).cmp(&(text(b, "parent"), number(b, "idx"))));
    Ok(rows)
}

fn bom_search(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let wanted: Vec<&str> = filters
        .iter()
        .filter(|(k, _)| k.as_str() != "search_sub_assemblies")
        .filter_map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty())
        .collect();
    let items = permitted(ctx, "Item")?;
    let companies = allowed_companies(ctx, "BOM")?;
    let mut sources = vec![("Product Bundle Item", "Product Bundle"), ("BOM Item", "BOM")];
    if filters
        .get("search_sub_assemblies")
        .is_some_and(|v| v != &json!(0))
    {
        sources.push(("BOM Explosion Item", "BOM"));
    }
    let mut found: Vec<((String, &str), HashSet<String>)> = Vec::new();
    for (child, parent) in sources {
        if !ctx.registry.has(child) || !ctx.registry.has(parent) {
            continue;
        }
        let allowed: HashSet<String> = ctx
            .store
            .find(parent, &[("docstatus", Value::from(1))])?
            .iter()
            .filter(|p| {
                if parent == "BOM" {
                    companies
                        .as_ref()
                        .is_none_or(|c| c.iter().any(|n| n == text(p, "company")))
                } else {
                    items
                        .as_ref()
                        .is_none_or(|i| i.iter().any(|n| n == text(p, "new_item_code")))
                }
            })
            .map(|p| text(p, "name").to_string())
            .collect();
        for line in ctx.store.find(child, &[("parenttype", Value::from(parent))])? {
            let name = text(&line, "parent").to_string();
            if !allowed.contains(&name) {
                continue;
            }
            let code = text(&line, "item_code").to_string();
            match found.iter_mut().find(|((n, p), _)| *n == name && *p == parent) {
                Some((_, codes)) => {
                    codes.insert(code);
                }
                None => found.push(((name, parent), HashSet::from([code]))),
            }
        }
    }
    let rows = found
        .into_iter()
        .filter(|(_, codes)| wanted.iter().all(|w| codes.contains(*w)))
        .map(|((name, parent), _)| row(vec![("parent", json!(name)), ("doctype", json!(parent))]))
        .collect();
    Ok(result(
        columns(&[
            ("parent", "BOM", "Dynamic Link", Some("doctype"), 200),
            ("doctype", "Type", "Data", None, 130),
        ]),
        rows,
    ))
}

/// `frappe.get_list` yang mengembalikan kosong bila tanpa hak baca.
fn permitted_list(ctx: &mut Ctx<'_>, doctype: &str, filters: &[(&str, Value)]) -> Result<Vec<Row>> {
    if !ctx.registry.has(doctype)
        || !permissions::has_permission(ctx, doctype, permissions::Perm::Read, None)?
    {
        return Ok(Vec::new());
    }
    permissions::get_list(ctx, doctype, filters)
}

fn used_row(section: &str, kind: &str, doctype: &str, name: &Value, related: &Value) -> Row {
    row(vec![
        ("section", json!(section)),
        ("reference_type", json!(kind)),
        ("document_type", json!(doctype)),
        ("document_name", name.clone()),
        ("related_item", related.clone()),
    ])
}

fn copy(out: &mut Row, source: &Row, pairs: &[(&str, &str)]) {
    for (to, from) in pairs {
        out.insert((*to).to_string(), value(source, from));
    }
}

fn sort_by(rows: &mut [Row], keys: &[&str]) {
    rows.sort_by(|a, b| {
        let left: Vec<&str> = keys.iter().map(|k| text(a, k)).collect();
        let right: Vec<&str> = keys.iter().map(|k| text(b, k)).collect();
        left.cmp(&right)
    });
}

/// `get_where_used_data`: item dipakai sebagai komponen.
fn components(ctx: &mut Ctx<'_>, item: &str, company: Option<&str>) -> Result<Vec<Row>> {
    let mut boms: HashMap<String, Row> = HashMap::new();
    let mut query = vec![("docstatus", Value::from(1))];
    if let Some(company) = company {
        query.push(("company", Value::from(company)));
    }
    for bom in permitted_list(ctx, "BOM", &query)? {
        boms.insert(text(&bom, "name").to_string(), bom);
    }
    let mut bom_rows = Vec::new();
    let mut secondary = Vec::new();
    for (doctype, kind, details, target) in [
        ("BOM Item", "BOM Component", "bom_no", &mut bom_rows),
        (
            "BOM Secondary Item",
            "BOM Secondary Item",
            "secondary_item_type",
            &mut secondary,
        ),
    ] {
        for line in submitted_lines(ctx, doctype, "BOM")? {
            let Some(bom) = boms
                .get(text(&line, "parent"))
                .filter(|_| text(&line, "item_code") == item)
            else {
                continue;
            };
            let mut out = used_row(
                "Where Used",
                kind,
                "BOM",
                &value(&line, "parent"),
                &value(bom, "item"),
            );
            copy(
                &mut out,
                &line,
                &[
                    ("row_index", "idx"),
                    ("quantity", "qty"),
                    ("uom", "uom"),
                    ("stock_quantity", "stock_qty"),
                    ("stock_uom", "stock_uom"),
                    ("details", details),
                ],
            );
            copy(
                &mut out,
                bom,
                &[
                    ("company", "company"),
                    ("is_default", "is_default"),
                    ("is_active", "is_active"),
                ],
            );
            target.push(out);
        }
    }
    let mut out = bom_rows;
    let bundles: HashMap<String, Row> =
        permitted_list(ctx, "Product Bundle", &[("docstatus", Value::from(1))])?
            .into_iter()
            .map(|b| (text(&b, "name").to_string(), b))
            .collect();
    for line in submitted_lines(ctx, "Product Bundle Item", "Product Bundle")? {
        let Some(bundle) = bundles
            .get(text(&line, "parent"))
            .filter(|_| text(&line, "item_code") == item)
        else {
            continue;
        };
        let mut found = used_row(
            "Where Used",
            "Product Bundle Component",
            "Product Bundle",
            &value(&line, "parent"),
            &value(bundle, "new_item_code"),
        );
        copy(
            &mut found,
            &line,
            &[
                ("row_index", "idx"),
                ("quantity", "qty"),
                ("uom", "uom"),
                ("stock_quantity", "qty"),
                ("stock_uom", "uom"),
            ],
        );
        copy(
            &mut found,
            bundle,
            &[("is_active", "is_active"), ("disabled", "disabled")],
        );
        out.push(found);
    }
    out.append(&mut secondary);
    for (key, kind, order, qty, uom) in [
        (
            "service_item",
            "Subcontracting Service Item",
            &["finished_good", "name"][..],
            "service_item_qty",
            "service_item_uom",
        ),
        (
            "finished_good",
            "Subcontracting Finished Good",
            &["name"][..],
            "finished_good_qty",
            "finished_good_uom",
        ),
    ] {
        let mut rows = permitted_list(ctx, "Subcontracting BOM", &[(key, Value::from(item))])?;
        sort_by(&mut rows, order);
        for bom in rows {
            let mut found = used_row(
                "Where Used",
                kind,
                "Subcontracting BOM",
                &value(&bom, "name"),
                &value(&bom, "finished_good"),
            );
            copy(
                &mut found,
                &bom,
                &[("quantity", qty), ("uom", uom), ("is_active", "is_active")],
            );
            out.push(found);
        }
    }
    Ok(out)
}

/// `get_reference_data`: dokumen yang menunjuk item sebagai induk.
fn references(ctx: &mut Ctx<'_>, item: &str, company: Option<&str>) -> Result<Vec<Row>> {
    let mut query = vec![("item", Value::from(item)), ("docstatus", Value::from(1))];
    if let Some(company) = company {
        query.push(("company", Value::from(company)));
    }
    let mut boms = permitted_list(ctx, "BOM", &query)?;
    boms.sort_by(|a, b| {
        (!flag(a, "is_default"), text(a, "name")).cmp(&(!flag(b, "is_default"), text(b, "name")))
    });
    let mut out = Vec::new();
    for bom in boms {
        let mut found = used_row(
            "References",
            "BOM Output",
            "BOM",
            &value(&bom, "name"),
            &value(&bom, "item"),
        );
        copy(
            &mut found,
            &bom,
            &[
                ("quantity", "quantity"),
                ("uom", "uom"),
                ("company", "company"),
                ("is_default", "is_default"),
                ("is_active", "is_active"),
            ],
        );
        out.push(found);
    }
    let parent = [
        ("new_item_code", Value::from(item)),
        ("docstatus", Value::from(1)),
    ];
    let mut bundles = permitted_list(ctx, "Product Bundle", &parent)?;
    sort_by(&mut bundles, &["name"]);
    for bundle in bundles {
        let mut found = used_row(
            "References",
            "Product Bundle Parent",
            "Product Bundle",
            &value(&bundle, "name"),
            &value(&bundle, "new_item_code"),
        );
        copy(
            &mut found,
            &bundle,
            &[("is_active", "is_active"), ("disabled", "disabled")],
        );
        out.push(found);
    }
    let mut variants = permitted_list(ctx, "Item", &[("variant_of", Value::from(item))])?;
    sort_by(&mut variants, &["name"]);
    for variant in variants {
        let name = value(&variant, "name");
        let mut found = used_row("References", "Item Variant", "Item", &name, &name);
        copy(&mut found, &variant, &[("disabled", "disabled")]);
        out.push(found);
    }
    for (key, other, kind) in [
        ("item_code", "alternative_item_code", "Item Alternative"),
        ("alternative_item_code", "item_code", "Alternative For Item"),
    ] {
        let mut rows = permitted_list(ctx, "Item Alternative", &[(key, Value::from(item))])?;
        sort_by(&mut rows, &[other]);
        for alternative in rows {
            out.push(used_row(
                "References",
                kind,
                "Item Alternative",
                &value(&alternative, "name"),
                &value(&alternative, other),
            ));
        }
    }
    Ok(out)
}

fn where_used(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let mut data = Vec::new();
    if let Some(item) = filter(filters, "item") {
        let found = store::get(ctx.store, "Item", item)?;
        if !permissions::has_permission(ctx, "Item", permissions::Perm::Read, found.as_ref())? {
            return Err(Error::PermissionDenied(format!(
                "You do not have permission to read Item {item}"
            )));
        }
        let company = filter(filters, "company");
        let section = filter(filters, "section");
        if section.is_none_or(|s| s == "Where Used") {
            data = components(ctx, item, company)?;
        }
        if section.is_none_or(|s| s == "References") {
            data.extend(references(ctx, item, company)?);
        }
        let allowed = names(&permitted_list(ctx, "Item", &[])?);
        data.retain(|r| allowed.contains(text(r, "related_item")));
    }
    let specs: [Spec; 15] = [
        ("section", "Section", "Data", None, 110),
        ("reference_type", "Reference Type", "Data", None, 180),
        ("document_type", "Document Type", "Link", Some("DocType"), 160),
        (
            "document_name",
            "Document",
            "Dynamic Link",
            Some("document_type"),
            220,
        ),
        ("related_item", "Related Item", "Link", Some("Item"), 180),
        ("row_index", "Row", "Int", None, 70),
        ("quantity", "Qty", "Float", None, 90),
        ("uom", "UOM", "Link", Some("UOM"), 90),
        ("stock_quantity", "Stock Qty", "Float", None, 100),
        ("stock_uom", "Stock UOM", "Link", Some("UOM"), 110),
        ("company", "Company", "Link", Some("Company"), 160),
        ("is_default", "Default", "Check", None, 80),
        ("is_active", "Active", "Check", None, 80),
        ("disabled", "Disabled", "Check", None, 90),
        ("details", "Details", "Data", None, 160),
    ];
    // kolom opsional disembunyikan bila tidak ada nilainya
    let optional = ["stock_quantity", "stock_uom", "company", "is_default", "details"];
    let shown: Vec<Spec> = specs
        .into_iter()
        .filter(|(field, _, kind, ..)| {
            !optional.contains(field)
                || data.is_empty()
                || data.iter().any(|r| {
                    r.get(*field).is_some_and(|v| {
                        if *kind == "Check" {
                            flag(r, field)
                        } else {
                            !v.is_null() && v != &json!("")
                        }
                    })
                })
        })
        .collect();
    Ok(result(columns(&shown), data))
}

/// Saldo terakhir per item-gudang: `(qty_after_transaction, company)`.
type Balances = HashMap<String, Vec<(String, Decimal, String)>>;

fn balances(ctx: &mut Ctx<'_>, filters: &Row, items: &BTreeSet<String>) -> Result<Balances> {
    let warehouses = match filter(filters, "warehouse") {
        Some(name) => {
            let all = ctx.store.find("Warehouse", &[])?;
            Some(in_subtrees(&all, &[name.to_string()])?)
        }
        None => None,
    };
    let company = filter(filters, "company");
    let until = filter(filters, "date");
    let mut ledger = ctx
        .store
        .find("Stock Ledger Entry", &[("is_cancelled", Value::from(0))])?;
    ledger.sort_by(|a, b| {
        (text(a, "posting_datetime"), text(a, "creation"))
            .cmp(&(text(b, "posting_datetime"), text(b, "creation")))
    });
    let mut latest: BTreeMap<(String, String), (Decimal, String)> = BTreeMap::new();
    for sle in ledger {
        let (code, warehouse) = (text(&sle, "item_code"), text(&sle, "warehouse"));
        if !items.contains(code)
            || company.is_some_and(|c| c != text(&sle, "company"))
            || until.is_some_and(|d| text(&sle, "posting_date") > d)
            || warehouses
                .as_ref()
                .is_some_and(|w| !w.iter().any(|n| n == warehouse))
        {
            continue;
        }
        latest.insert(
            (code.to_string(), warehouse.to_string()),
            (
                number(&sle, "qty_after_transaction"),
                text(&sle, "company").to_string(),
            ),
        );
    }
    let mut out = Balances::new();
    for ((code, warehouse), (qty, company)) in latest {
        out.entry(code).or_default().push((warehouse, qty, company));
    }
    Ok(out)
}

fn bundle_balance(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let mut rows = Vec::new();
    if ctx.registry.has("Product Bundle") && ctx.registry.has("Product Bundle Item") {
        let bundles: Vec<Row> = ctx
            .store
            .find("Product Bundle", &[("docstatus", Value::from(1))])?
            .into_iter()
            .filter(|b| flag(b, "is_active") && !flag(b, "disabled"))
            .collect();
        let items: HashMap<String, Row> = ctx
            .store
            .find("Item", &[])?
            .into_iter()
            .map(|i| (text(&i, "name").to_string(), i))
            .collect();
        let item_code = filter(filters, "item_code");
        let brand = filter(filters, "brand");
        let groups = match (item_code, filter(filters, "item_group")) {
            (None, Some(group)) => {
                let mut groups = vec![group.to_string()];
                groups.extend(nestedset::descendants_of(ctx, "Item Group", group)?);
                Some(groups)
            }
            _ => None,
        };
        let parents: Vec<(&Row, &Row)> = bundles
            .iter()
            .filter_map(|b| items.get(text(b, "new_item_code")).map(|i| (b, i)))
            .filter(|(_, item)| {
                !flag(item, "disabled")
                    && match item_code {
                        Some(code) => text(item, "item_code") == code,
                        None => {
                            brand.is_none_or(|b| b == text(item, "brand"))
                                && groups
                                    .as_ref()
                                    .is_none_or(|g| g.iter().any(|n| n == text(item, "item_group")))
                        }
                    }
            })
            .collect();
        let lines = submitted_lines(ctx, "Product Bundle Item", "Product Bundle")?;
        // komponen tiap item induk, lintas semua bundle item itu
        let components = |parent: &str| -> Vec<&Row> {
            lines
                .iter()
                .filter(|l| {
                    bundles
                        .iter()
                        .any(|b| text(b, "name") == text(l, "parent") && text(b, "new_item_code") == parent)
                        && text(l, "item_code") != parent
                        && items.contains_key(text(l, "item_code"))
                })
                .collect()
        };
        let wanted: BTreeSet<String> = parents
            .iter()
            .flat_map(|(_, p)| components(text(p, "name")))
            .map(|l| text(l, "item_code").to_string())
            .collect();
        let stock = balances(ctx, filters, &wanted)?;
        for (bundle, parent) in parents {
            let parent_code = text(parent, "name");
            let required = components(parent_code);
            let mut needs = Vec::new();
            for line in &required {
                let code = text(line, "item_code");
                let stock_uom = items.get(code).map_or("", |i| text(i, "stock_uom"));
                let uom = text(line, "uom");
                let factor = if uom.is_empty() || uom == stock_uom {
                    Decimal::ONE
                } else {
                    item_conversion_factor(ctx, code, uom)?
                        .filter(|f| !f.is_zero())
                        .unwrap_or(Decimal::ONE)
                };
                needs.push((number(line, "qty") * factor).round_dp(9));
            }
            let mut warehouses: Vec<(&str, &str)> = Vec::new();
            for line in &required {
                for (warehouse, qty, company) in stock.get(text(line, "item_code")).into_iter().flatten() {
                    if *qty > Decimal::ZERO {
                        match warehouses.iter_mut().find(|(w, _)| w == warehouse) {
                            Some(found) => found.1 = company,
                            None => warehouses.push((warehouse, company)),
                        }
                    }
                }
            }
            for (warehouse, company) in warehouses {
                let mut children = Vec::new();
                let mut fewest: Option<Decimal> = None;
                for (line, need) in required.iter().zip(&needs) {
                    let code = text(line, "item_code");
                    let item = items.get(code);
                    let actual = stock
                        .get(code)
                        .into_iter()
                        .flatten()
                        .find(|(w, ..)| w == warehouse)
                        .map_or(Decimal::ZERO, |(_, qty, _)| *qty);
                    let possible = if need.is_zero() {
                        Decimal::ZERO
                    } else {
                        (actual / *need).floor().max(Decimal::ZERO)
                    };
                    fewest = Some(fewest.map_or(possible, |f| f.min(possible)));
                    let detail = |key| item.map_or(Value::Null, |i| value(i, key));
                    children.push(row(vec![
                        ("indent", json!(1)),
                        ("parent_item", json!(parent_code)),
                        ("item_code", json!(code)),
                        ("item_name", detail("item_name")),
                        ("item_group", detail("item_group")),
                        ("brand", detail("brand")),
                        ("description", value(line, "description")),
                        ("warehouse", json!(warehouse)),
                        ("uom", detail("stock_uom")),
                        ("actual_qty", json_number(actual)),
                        ("minimum_qty", json_number(*need)),
                        ("company", json!(company)),
                        ("bundle_qty", json!(possible.to_i64().unwrap_or(0))),
                    ]));
                }
                rows.push(row(vec![
                    ("indent", json!(0)),
                    ("item_code", json!(parent_code)),
                    ("item_name", value(parent, "item_name")),
                    ("item_group", value(parent, "item_group")),
                    ("brand", value(parent, "brand")),
                    ("description", value(bundle, "description")),
                    ("warehouse", json!(warehouse)),
                    ("uom", value(parent, "stock_uom")),
                    ("company", json!(company)),
                    ("bundle_qty", json!(fewest.and_then(|f| f.to_i64()).unwrap_or(0))),
                ]));
                rows.append(&mut children);
            }
        }
    }
    Ok(result(
        columns(&[
            ("item_code", "Item", "Link", Some("Item"), 300),
            ("warehouse", "Warehouse", "Link", Some("Warehouse"), 100),
            ("uom", "UOM", "Link", Some("UOM"), 70),
            ("bundle_qty", "Bundle Qty", "Float", None, 100),
            ("actual_qty", "Actual Qty", "Float", None, 100),
            ("minimum_qty", "Minimum Qty", "Float", None, 100),
            ("item_group", "Item Group", "Link", Some("Item Group"), 100),
            ("brand", "Brand", "Link", Some("Brand"), 100),
            ("description", "Description", "Data", None, 140),
            ("company", "Company", "Link", Some("Company"), 100),
        ]),
        rows,
    ))
}

/// Mata uang laporan: milik Company bawaan.
fn report_currency(ctx: &mut Ctx<'_>) -> Result<String> {
    let company = single::get_value(ctx, "Global Defaults", "default_company")?;
    let company = company.as_str().unwrap_or("");
    let currency = store::get(ctx.store, "Company", company)?
        .map(|c| text(&c, "default_currency").to_string())
        .unwrap_or_default();
    if currency.is_empty() {
        let fallback = single::get_value(ctx, "Global Defaults", "default_currency")?;
        return Ok(fallback.as_str().unwrap_or("").to_string());
    }
    Ok(currency)
}

/// Rata-rata harga Price List per item (`side` = `buying`/`selling`).
fn average_prices(
    ctx: &mut Ctx<'_>,
    variants: &BTreeMap<String, Row>,
    side: &str,
    currency: &str,
) -> Result<HashMap<String, Decimal>> {
    let today = ctx.now().date().format("%Y-%m-%d").to_string();
    let mut totals: HashMap<String, (Decimal, Decimal)> = HashMap::new();
    for price in ctx.store.find("Item Price", &[(side, Value::from(1))])? {
        let Some(item) = variants.get(text(&price, "item_code")) else {
            continue;
        };
        let uom = text(&price, "uom");
        let (from, upto) = (text(&price, "valid_from"), text(&price, "valid_upto"));
        if text(&price, "currency") != currency
            || !text(&price, "customer").is_empty()
            || !text(&price, "supplier").is_empty()
            || !(uom.is_empty() || uom == text(item, "stock_uom"))
            || !(from.is_empty() || from <= today.as_str())
            || !(upto.is_empty() || upto >= today.as_str())
        {
            continue;
        }
        let total = totals.entry(text(&price, "item_code").to_string()).or_default();
        total.0 += number(&price, "price_list_rate");
        total.1 += Decimal::ONE;
    }
    Ok(totals.into_iter().map(|(k, (sum, n))| (k, sum / n)).collect())
}

fn variant_details(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let items = list(filters, "item");
    let item_groups = list(filters, "item_group");
    if !items.is_empty() && !item_groups.is_empty() {
        return Err(Error::validation("Select either Items or Item Groups, not both"));
    }
    let mut templates: BTreeMap<String, String> = BTreeMap::new();
    if !items.is_empty() || !item_groups.is_empty() {
        let mut groups = item_groups.clone();
        for group in &item_groups {
            groups.extend(nestedset::descendants_of(ctx, "Item Group", group)?);
        }
        for item in permissions::get_list(ctx, "Item", &[("has_variants", Value::from(1))])? {
            let name = text(&item, "name").to_string();
            let picked = if items.is_empty() {
                !flag(&item, "disabled") && groups.iter().any(|g| g == text(&item, "item_group"))
            } else {
                items.contains(&name)
            };
            if picked {
                templates.insert(name, text(&item, "item_group").to_string());
            }
        }
    }
    let mut variants: BTreeMap<String, Row> = BTreeMap::new();
    if !templates.is_empty() {
        for item in permissions::get_list(ctx, "Item", &[])? {
            if templates.contains_key(text(&item, "variant_of")) && !flag(&item, "disabled") {
                variants.insert(text(&item, "name").to_string(), item);
            }
        }
    }

    // atribut template menentukan kolom tambahan
    let mut attribute_rows = if templates.is_empty() {
        Vec::new()
    } else {
        ctx.store
            .find("Item Variant Attribute", &[("parenttype", Value::from("Item"))])?
    };
    attribute_rows.sort_by_key(|r| number(r, "idx"));
    let mut attributes: Vec<String> = Vec::new();
    for attribute in &attribute_rows {
        let name = text(attribute, "attribute").to_string();
        if templates.contains_key(text(attribute, "parent")) && !attributes.contains(&name) {
            attributes.push(name);
        }
    }

    let selected = list(filters, "warehouse");
    let mut warehouses: Vec<String> = Vec::new();
    if !selected.is_empty() {
        let all = ctx.store.find("Warehouse", &[])?;
        warehouses = in_subtrees(&all, &selected)?;
    }

    let mut open_orders: HashMap<String, BTreeSet<String>> = HashMap::new();
    if !variants.is_empty() && ctx.registry.has("Sales Order") && ctx.registry.has("Sales Order Item") {
        let orders = names(
            &permissions::get_list(ctx, "Sales Order", &[("docstatus", Value::from(1))])?
                .into_iter()
                .filter(|o| !matches!(text(o, "status"), "Closed" | "Completed"))
                .collect::<Vec<Row>>(),
        );
        for line in ctx.store.find("Sales Order Item", &[])? {
            let code = text(&line, "item_code");
            if variants.contains_key(code)
                && orders.contains(text(&line, "parent"))
                && (warehouses.is_empty() || warehouses.iter().any(|w| w == text(&line, "warehouse")))
                && number(&line, "delivered_qty") < number(&line, "qty")
            {
                open_orders
                    .entry(code.to_string())
                    .or_default()
                    .insert(text(&line, "parent").to_string());
            }
        }
    }

    // (stok, dalam produksi)
    let mut stock: HashMap<String, (Decimal, Decimal)> = HashMap::new();
    let permitted_warehouses = permitted(ctx, "Warehouse")?;
    let company_warehouses = allowed_warehouses(ctx)?;
    for bin in ctx.store.find("Bin", &[])? {
        let (code, warehouse) = (text(&bin, "item_code"), text(&bin, "warehouse"));
        let allowed =
            |set: &Option<Vec<String>>| set.as_ref().is_none_or(|s| s.iter().any(|w| w == warehouse));
        if variants.contains_key(code)
            && (warehouses.is_empty() || warehouses.iter().any(|w| w == warehouse))
            && allowed(&permitted_warehouses)
            && allowed(&company_warehouses)
        {
            let total = stock.entry(code.to_string()).or_default();
            total.0 += number(&bin, "actual_qty");
            total.1 += number(&bin, "planned_qty");
        }
    }

    let currency = report_currency(ctx)?;
    let buying = average_prices(ctx, &variants, "buying", &currency)?;
    let selling = average_prices(ctx, &variants, "selling", &currency)?;

    let mut data = Vec::new();
    for (template, item_group) in &templates {
        let own: Vec<(&String, &Row)> = variants
            .iter()
            .filter(|(_, v)| text(v, "variant_of") == template)
            .collect();
        if own.is_empty() {
            continue;
        }
        let uoms: BTreeSet<&str> = own.iter().map(|(_, v)| text(v, "stock_uom")).collect();
        let orders: BTreeSet<&String> = own
            .iter()
            .flat_map(|(name, _)| open_orders.get(*name).into_iter().flatten())
            .collect();
        let shared = uoms.len() == 1;
        let sum = |pick: fn(&(Decimal, Decimal)) -> Decimal| {
            own.iter()
                .map(|(name, _)| stock.get(*name).map_or(Decimal::ZERO, pick))
                .sum::<Decimal>()
        };
        let total = |value: Decimal| {
            if shared { json_number(value) } else { Value::Null }
        };
        data.push(row(vec![
            ("variant_name", json!(template)),
            ("item_group", json!(item_group)),
            ("indent", json!(0)),
            ("open_orders", json!(orders.len())),
            (
                "stock_uom",
                if shared {
                    json!(uoms.first().copied().unwrap_or(""))
                } else {
                    Value::Null
                },
            ),
            ("current_stock", total(sum(|s| s.0))),
            ("in_production", total(sum(|s| s.1))),
        ]));
        for (name, variant) in own {
            let (actual, planned) = stock.get(name).copied().unwrap_or_default();
            let price =
                |map: &HashMap<String, Decimal>| json_number(map.get(name).copied().unwrap_or(Decimal::ZERO));
            let mut out = row(vec![
                ("variant_name", json!(name)),
                ("template", json!(template)),
                ("item_group", value(variant, "item_group")),
                ("indent", json!(1)),
                ("stock_uom", value(variant, "stock_uom")),
                ("current_stock", json_number(actual)),
                ("in_production", json_number(planned)),
                (
                    "open_orders",
                    json!(open_orders.get(name).map_or(0, BTreeSet::len)),
                ),
                ("avg_buying_price_list_rate", price(&buying)),
                ("avg_selling_price_list_rate", price(&selling)),
                ("currency", json!(currency)),
            ]);
            for attribute in attribute_rows.iter().filter(|a| text(a, "parent") == name) {
                out.insert(
                    scrub(text(attribute, "attribute")),
                    value(attribute, "attribute_value"),
                );
            }
            data.push(out);
        }
    }

    let mut shown = columns(&[
        ("variant_name", "Item", "Link", Some("Item"), 200),
        ("item_group", "Item Group", "Link", Some("Item Group"), 150),
    ]);
    for attribute in &attributes {
        shown.push(column(&scrub(attribute), attribute, "Data", None, 100));
    }
    shown.extend(columns(&[
        (
            "avg_buying_price_list_rate",
            "Avg. Buying Price List Rate",
            "Currency",
            Some("currency"),
            150,
        ),
        (
            "avg_selling_price_list_rate",
            "Avg. Selling Price List Rate",
            "Currency",
            Some("currency"),
            150,
        ),
        ("stock_uom", "Stock UOM", "Link", Some("UOM"), 100),
        ("current_stock", "Current Stock", "Float", None, 120),
        ("in_production", "In Production", "Float", None, 150),
        ("open_orders", "Open Sales Orders", "Float", None, 150),
    ]));
    Ok(result(shown, data))
}
