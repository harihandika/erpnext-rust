//! Reorder otomatis (STK-08-004, STK-04-025): Material Request untuk item yang qty proyeksinya sudah di bawah
//! level reorder. Port `stock/reorder_item.py`.
//!
//! Belum: email pemberitahuan dan laporan galat ke System Manager (galat hanya dicatat di log).

use std::collections::{BTreeMap, HashMap};

use frappe_core::meta::chrono::{Duration, NaiveDate};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::num::{cint, flt};
use frappe_core::scheduler::Frequency;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Registry, Result, document, single};

use crate::MaterialRequest;
use crate::common::{decimal, flag, float, text};

/// Method Python yang digantikan [`run`].
pub const REORDER_JOB: &str = "erpnext.stock.reorder_item.reorder_item";

/// Jenis permintaan pada Item Reorder, dalam urutan pemrosesan Python.
const REQUEST_TYPES: [&str; 4] = ["Purchase", "Transfer", "Material Issue", "Manufacture"];

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(flt(v)))
}

/// Satu baris Material Request yang akan dibuat.
struct Need {
    kind: usize,
    company: String,
    item: String,
    warehouse: String,
    qty: f64,
    level: f64,
    original_qty: f64,
    projected: f64,
}

/// Item aktif dan stok (`disabled=0`, `is_stock_item=1`, belum habis masa pakai).
fn live_items(ctx: &mut Ctx<'_>) -> Result<BTreeMap<String, Row>> {
    let today = ctx.now().date().format("%Y-%m-%d").to_string();
    Ok(ctx
        .store
        .find("Item", &[])?
        .into_iter()
        .filter(|i| {
            let end = text(i, "end_of_life");
            !flag(i, "disabled")
                && flag(i, "is_stock_item")
                && (end.is_empty() || end.starts_with("0000") || end > today.as_str())
        })
        .map(|i| (text(&i, "name").to_string(), i))
        .collect())
}

/// Level reorder per item; varian tanpa level sendiri memakai level template.
fn levels(ctx: &mut Ctx<'_>, items: &BTreeMap<String, Row>) -> Result<BTreeMap<String, Vec<Row>>> {
    let mut levels: BTreeMap<String, Vec<Row>> = BTreeMap::new();
    for row in ctx.store.find("Item Reorder", &[])? {
        let parent = text(&row, "parent").to_string();
        if items.contains_key(&parent) {
            levels.entry(parent).or_default().push(row);
        }
    }
    let inherited: Vec<(String, Vec<Row>)> = items
        .iter()
        .filter(|(name, _)| !levels.contains_key(*name))
        .filter_map(|(name, item)| Some((name.clone(), levels.get(text(item, "variant_of"))?.clone())))
        .collect();
    levels.extend(inherited);
    Ok(levels)
}

/// `get_item_warehouse_projected_qty`: qty proyeksi per (item, gudang), gudang grup menjumlah turunannya.
fn projected_quantities(
    ctx: &mut Ctx<'_>,
    items: &BTreeMap<String, Vec<Row>>,
) -> Result<HashMap<(String, String), f64>> {
    let parents: HashMap<String, String> = ctx
        .store
        .find("Warehouse", &[])?
        .iter()
        .map(|w| {
            (
                text(w, "name").to_string(),
                text(w, "parent_warehouse").to_string(),
            )
        })
        .collect();
    let mut projected: HashMap<(String, String), f64> = HashMap::new();
    for bin in ctx.store.find("Bin", &[])? {
        let (item, warehouse) = (text(&bin, "item_code"), text(&bin, "warehouse"));
        if !items.contains_key(item) || warehouse.is_empty() {
            continue;
        }
        let qty = num(&bin, "projected_qty");
        projected
            .entry((item.to_string(), warehouse.to_string()))
            .or_insert(qty);
        let mut parent = parents.get(warehouse).map_or("", String::as_str);
        while !parent.is_empty() {
            *projected
                .entry((item.to_string(), parent.to_string()))
                .or_insert(0.0) += qty;
            parent = parents.get(parent).map_or("", String::as_str);
        }
    }
    Ok(projected)
}

fn default_company(ctx: &mut Ctx<'_>) -> Result<String> {
    let default = single::get_value(ctx, "Global Defaults", "default_company")?;
    if let Some(company) = default.as_ref().and_then(Value::as_str).filter(|c| !c.is_empty()) {
        return Ok(company.to_string());
    }
    Ok(ctx
        .store
        .find("Company", &[])?
        .first()
        .map(|c| text(c, "name").to_string())
        .unwrap_or_default())
}

fn needs(ctx: &mut Ctx<'_>, items: &BTreeMap<String, Row>) -> Result<Vec<Need>> {
    let levels = levels(ctx, items)?;
    if levels.is_empty() {
        return Ok(Vec::new());
    }
    let projected = projected_quantities(ctx, &levels)?;
    let warehouses: HashMap<String, String> = ctx
        .store
        .find("Warehouse", &[])?
        .iter()
        .filter(|w| !flag(w, "disabled"))
        .map(|w| (text(w, "name").to_string(), text(w, "company").to_string()))
        .collect();
    let fallback = default_company(ctx)?;
    let mut needs = Vec::new();
    for (item, rows) in &levels {
        if items.get(item).is_some_and(|i| flag(i, "has_variants")) {
            continue;
        }
        for row in rows {
            let warehouse = text(row, "warehouse");
            let Some(company) = warehouses.get(warehouse) else {
                continue;
            };
            let Some(kind) = REQUEST_TYPES
                .iter()
                .position(|k| *k == text(row, "material_request_type"))
            else {
                continue;
            };
            let level = num(row, "warehouse_reorder_level");
            let original_qty = num(row, "warehouse_reorder_qty");
            let group = text(row, "warehouse_group");
            let checked = if group.is_empty() { warehouse } else { group };
            let projected = projected
                .get(&(item.clone(), checked.to_string()))
                .copied()
                .unwrap_or(0.0);
            if (level == 0.0 && original_qty == 0.0) || projected > level {
                continue;
            }
            let mut qty = original_qty;
            if projected + qty <= level {
                qty += level - projected;
            }
            needs.push(Need {
                kind,
                company: if company.is_empty() {
                    fallback.clone()
                } else {
                    company.clone()
                },
                item: item.clone(),
                warehouse: warehouse.to_string(),
                qty,
                level,
                original_qty,
                projected,
            });
        }
    }
    Ok(needs)
}

fn conversion_factor(ctx: &mut Ctx<'_>, item: &str, uom: &str) -> Result<f64> {
    let filters = [("parent", Value::from(item)), ("uom", Value::from(uom))];
    let factor = ctx
        .store
        .find("UOM Conversion Detail", &filters)?
        .first()
        .map_or(0.0, |r| num(r, "conversion_factor"));
    Ok(if factor == 0.0 { 1.0 } else { factor })
}

fn request(
    ctx: &mut Ctx<'_>,
    items: &BTreeMap<String, Row>,
    needs: &[&Need],
    today: NaiveDate,
) -> Result<String> {
    let kind = REQUEST_TYPES[needs[0].kind];
    let mut rows = Vec::new();
    let mut latest = today;
    for need in needs {
        let item = items.get(&need.item).cloned().unwrap_or_default();
        let stock_uom = text(&item, "stock_uom").to_string();
        let mut uom = stock_uom.clone();
        let mut factor = 1.0;
        let purchase_uom = text(&item, "purchase_uom");
        if kind == "Purchase" && !purchase_uom.is_empty() && purchase_uom != stock_uom {
            uom = purchase_uom.to_string();
            factor = conversion_factor(ctx, &need.item, &uom)?;
        }
        let whole = store::get(ctx.store, "UOM", &uom)?.is_some_and(|u| flag(&u, "must_be_whole_number"));
        let mut qty = need.qty / factor;
        if whole {
            qty = qty.ceil();
        }
        let lead = item.get("lead_time_days").map_or(0, |v| cint(v, 0));
        let schedule = today + Duration::days(lead);
        latest = latest.max(schedule);
        rows.push(json!({
            "item_code": need.item,
            "schedule_date": schedule.format("%Y-%m-%d").to_string(),
            "qty": decimal(qty),
            "conversion_factor": decimal(factor),
            "uom": uom,
            "stock_uom": stock_uom,
            "warehouse": need.warehouse,
            "item_name": text(&item, "item_name"),
            "description": text(&item, "description"),
            "item_group": text(&item, "item_group"),
            "brand": text(&item, "brand"),
            "reorder_qty": decimal(need.original_qty),
            "projected_on_hand": decimal(need.projected),
            "reorder_level": decimal(need.level),
        }));
    }
    let kind = if kind == "Transfer" {
        "Material Transfer"
    } else {
        kind
    };
    let mut doc: MaterialRequest = serde_json::from_value(json!({
        "company": needs[0].company,
        "auto_created_via_reorder": 1,
        "transaction_date": today.format("%Y-%m-%d").to_string(),
        "material_request_type": kind,
        "schedule_date": latest.format("%Y-%m-%d").to_string(),
        "items": rows,
    }))?;
    ctx.with_flags(
        |f| f.ignore_mandatory = true,
        |ctx| {
            ctx.transaction(|ctx| {
                document::insert(ctx, &mut doc)?;
                document::submit(ctx, &mut doc)
            })
        },
    )?;
    Ok(doc.base.name.clone())
}

/// Hasil [`run`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reordered {
    /// Material Request yang dibuat.
    pub created: Vec<String>,
    /// Galat per kelompok yang gagal dibuat.
    pub errors: Vec<String>,
}

/// `reorder_item`: membuat (dan men-submit) Material Request per jenis dan company.
pub fn run(ctx: &mut Ctx<'_>) -> Result<Reordered> {
    let set_up =
        !ctx.store.find("Company", &[])?.is_empty() && !ctx.store.find("Fiscal Year", &[])?.is_empty();
    let auto = single::get_value(ctx, "Stock Settings", "auto_indent")?.is_some_and(|v| cint(&v, 0) != 0);
    if !set_up || !auto {
        return Ok(Reordered::default());
    }
    let items = live_items(ctx)?;
    let needs = needs(ctx, &items)?;
    // urutan Python: jenis, lalu company sesuai kemunculan pertama
    let mut groups: Vec<((usize, &str), Vec<&Need>)> = Vec::new();
    for need in &needs {
        let key = (need.kind, need.company.as_str());
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push(need),
            None => groups.push((key, vec![need])),
        }
    }
    groups.sort_by_key(|(key, _)| key.0);
    let today = ctx.now().date();
    let mut out = Reordered::default();
    for (_, group) in groups {
        match request(ctx, &items, &group, today) {
            Ok(name) => out.created.push(name),
            Err(error) => out.errors.push(error.to_string()),
        }
    }
    Ok(out)
}

/// Galat dicatat di Error Log, seperti `frappe.log_error`.
fn log_errors(ctx: &mut Ctx<'_>, errors: &[String]) -> Result<()> {
    if !ctx.registry.has("Error Log") {
        return Ok(());
    }
    let stamp = ctx.now().format("%Y%m%d%H%M%S%6f").to_string();
    for (i, error) in errors.iter().enumerate() {
        let mut row = Row::new();
        row.insert("name".to_string(), format!("reorder-{stamp}-{i}").into());
        row.insert("method".to_string(), "Unable to create material request".into());
        row.insert("error".to_string(), error.clone().into());
        ctx.store.insert("Error Log", row)?;
    }
    Ok(())
}

/// Mendaftarkan job harian reorder.
pub fn register(reg: &mut Registry) {
    reg.scheduler_event(Frequency::DailyMaintenance, REORDER_JOB, |ctx| {
        let out = run(ctx)?;
        log_errors(ctx, &out.errors)
    });
}
