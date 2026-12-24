//! Pick List (STK-05-007). Port inti `stock/doctype/pick_list/pick_list.py`.
//!
//! Draf tanpa `pick_manually` mencari lokasi dari saldo Bin (dikurangi yang dipegang Pick List lain); submit mengisi
//! `picked_qty` Sales Order Item dan Material Request Item; Stock Entry memperbarui `transferred_qty` dan status.
//!
//! Item batch/serial: lokasi dipecah per batch (atau nomor seri) dan diisikan ke `batch_no`/`serial_no` baris.
//!
//! Belum: Product Bundle, Work Order, Stock Reservation, Delivery Note (delivery status),
//! pemotongan qty yang dipegang melebihi sisa pesanan, dan mapper (`make_delivery_note`, `make_stock_entry`).

use erp_setup::controllers::validate_uoms_are_enabled;
use erp_stock_core::batch::serial_nos;
use erp_stock_core::bundle::{available_batches, available_serials};
use erp_stock_core::putaway::py_float;
use erp_transactions::status_updater::{UpdateRule, get_status, set_status, update_qty};
use erp_transactions::uom::conversion_factor;
use frappe_core::document::Controller;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, single};

use crate::common::{Precision, decimal, flag, float, number, row_of, s, set, text, throw};
use crate::reports::in_subtrees;
use crate::{PickList, PickListItem};

fn bold(text: &str) -> String {
    format!("<strong>{text}</strong>")
}

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

fn int(row: &Row, key: &str) -> i64 {
    row.get(key).map_or(0, |v| frappe_core::num::cint(v, 0))
}

fn setting(ctx: &mut Ctx<'_>, field: &str) -> Result<f64> {
    if !ctx.registry.has("Stock Settings") {
        return Ok(0.0);
    }
    Ok(float(frappe_core::num::flt(&single::get_value(
        ctx,
        "Stock Settings",
        field,
    )?)))
}

/// Status pindah barang (`get_transfer_status`); `None` untuk tujuan Delivery atau belum ada yang dipindah.
fn transfer_status(purpose: &str, rows: &[(f64, f64)]) -> Option<&'static str> {
    if purpose == "Delivery" {
        return None;
    }
    let picked: f64 = rows.iter().map(|(p, _)| p).sum();
    let moved: f64 = rows.iter().map(|(_, t)| t).sum();
    if picked == 0.0 || moved <= 0.0 {
        return None;
    }
    Some(if rows.iter().all(|(p, t)| t >= p) {
        "Completed"
    } else {
        "Partially Transferred"
    })
}

/// Hitung ulang `status` Pick List tersimpan (`update_pick_list_status`).
fn refresh_status(ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
    let doc = row_of(ctx, PickList::DOCTYPE, name)?;
    let rows: Vec<(f64, f64)> = ctx
        .store
        .find("Pick List Item", &[("parent", Value::from(name))])?
        .iter()
        .map(|r| (num(r, "picked_qty"), num(r, "transferred_qty")))
        .collect();
    let transfer = transfer_status(text(&doc, "purpose"), &rows);
    let method = move |m: &str| match m {
        "is_fully_transferred" => transfer == Some("Completed"),
        "is_partially_transferred" => transfer == Some("Partially Transferred"),
        _ => false,
    };
    set_status(ctx, PickList::DOCTYPE, name, &method, true)
}

/// Lokasi stok sebuah item: gudang dan sisa qty (stock UOM), per batch untuk item batch.
#[derive(Debug, Clone)]
struct Location {
    warehouse: String,
    qty: f64,
    batch_no: String,
    serial_nos: Vec<String>,
}

/// Stok yang dipegang satu baris Pick List.
#[derive(Debug, Clone)]
pub(crate) struct Held {
    pub(crate) pick_list: String,
    pub(crate) status: String,
    pub(crate) warehouse: String,
    pub(crate) qty: f64,
    pub(crate) batch_no: String,
    serials: Vec<String>,
}

/// Lokasi item batch/serial: isi setiap gudang di `bins` dipecah per batch, dikurangi pegangan Pick List.
fn tracked_locations(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    bins: &[Location],
    has_serial: bool,
    taken: &[Held],
) -> Result<Vec<Location>> {
    let now = ctx.now();
    let mut out: Vec<Location> = Vec::new();
    for bin in bins {
        if has_serial {
            for serial in available_serials(ctx, item_code, &bin.warehouse)? {
                if taken.iter().any(|h| h.serials.contains(&serial.serial_no)) {
                    continue;
                }
                match out
                    .iter_mut()
                    .find(|l| l.warehouse == bin.warehouse && l.batch_no == serial.batch_no)
                {
                    Some(location) => {
                        location.qty += 1.0;
                        location.serial_nos.push(serial.serial_no);
                    }
                    None => out.push(Location {
                        warehouse: bin.warehouse.clone(),
                        qty: 1.0,
                        batch_no: serial.batch_no,
                        serial_nos: vec![serial.serial_no],
                    }),
                }
            }
        } else {
            for (batch_no, qty) in available_batches(ctx, item_code, &bin.warehouse, now)? {
                let used: f64 = taken
                    .iter()
                    .filter(|h| h.warehouse == bin.warehouse && h.batch_no == batch_no)
                    .map(|h| h.qty)
                    .sum();
                out.push(Location {
                    warehouse: bin.warehouse.clone(),
                    qty: qty - used,
                    batch_no,
                    serial_nos: Vec::new(),
                });
            }
        }
    }
    Ok(out)
}

/// Baris Pick List lain (bukan `own`) yang masih memegang stok item ini (`get_open_pick_list_items_query`), sebagai
/// gudang, qty, batch, dan nomor seri yang dipegang.
pub(crate) fn held(ctx: &mut Ctx<'_>, item_code: &str, own: &str) -> Result<Vec<Held>> {
    let mut out = Vec::new();
    for row in ctx
        .store
        .find("Pick List Item", &[("item_code", Value::from(item_code))])?
    {
        let parent = text(&row, "parent");
        let (picked, stock) = (num(&row, "picked_qty"), num(&row, "stock_qty"));
        if parent == own || int(&row, "docstatus") == 2 || (picked <= 0.0 && stock <= 0.0) {
            continue;
        }
        let list = row_of(ctx, PickList::DOCTYPE, parent)?;
        if matches!(text(&list, "status"), "Completed" | "Cancelled") {
            continue;
        }
        let order_row = text(&row, "sales_order_item");
        if !order_row.is_empty() && ctx.registry.has("Sales Order Item") {
            let item = row_of(ctx, "Sales Order Item", order_row)?;
            if !item.is_empty() {
                let order = row_of(ctx, "Sales Order", text(&item, "parent"))?;
                if num(&item, "delivered_qty") >= num(&item, "qty")
                    || flag(&item, "closed")
                    || text(&order, "status") == "Closed"
                {
                    continue;
                }
            }
        }
        let request_row = text(&row, "material_request_item");
        if !request_row.is_empty() && ctx.registry.has("Material Request Item") {
            let item = row_of(ctx, "Material Request Item", request_row)?;
            if !item.is_empty() {
                let request = row_of(ctx, "Material Request", text(&item, "parent"))?;
                if num(&item, "ordered_qty") >= num(&item, "stock_qty")
                    || text(&request, "status") == "Stopped"
                {
                    continue;
                }
            }
        }
        let holding = if picked > 0.0 && int(&row, "docstatus") == 1 {
            (picked - num(&row, "delivered_qty") - num(&row, "transferred_qty")).max(0.0)
        } else {
            stock
        };
        out.push(Held {
            pick_list: parent.to_string(),
            status: text(&list, "status").to_string(),
            warehouse: text(&row, "warehouse").to_string(),
            qty: holding,
            batch_no: text(&row, "batch_no").to_string(),
            serials: serial_nos(text(&row, "serial_no")),
        });
    }
    Ok(out)
}

/// `get_locations_based_on_required_qty` / `prioritize_locations`.
fn choose(mut locations: Vec<Location>, required: f64, priority: &[String], keep_all: bool) -> Vec<Location> {
    // urutan stabil: gudang prioritas lebih dulu
    locations.sort_by_key(|l| !priority.contains(&l.warehouse));
    if keep_all {
        return locations;
    }
    let mut required = required;
    let mut out = Vec::new();
    for mut location in locations {
        if location.qty >= required {
            location.qty = required;
            out.push(location);
            break;
        }
        required -= location.qty;
        out.push(location);
    }
    out
}

impl PickList {
    fn purpose_is(&self, purpose: &str) -> bool {
        s(&self.purpose) == purpose
    }

    fn submitted(&self) -> bool {
        self.base.docstatus == DocStatus::Submitted
    }

    /// Work Order dan Product Bundle belum didukung.
    fn check_supported(&self) -> Result<()> {
        if set(&self.work_order).is_some() {
            return throw("Pick List for a Work Order is not supported yet");
        }
        for row in &self.locations {
            if set(&row.product_bundle_item).is_some() {
                return throw("Pick List with Product Bundle is not supported yet");
            }
        }
        Ok(())
    }

    /// `set_stock_qty`: UOM, faktor konversi (baris pesanan lebih dulu), dan `stock_qty`.
    fn set_stock_qty(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let p = Precision::of(ctx);
        for row in &mut self.locations {
            let item_code = s(&row.item_code).to_string();
            if item_code.is_empty() {
                continue;
            }
            let stock_uom = text(&row_of(ctx, "Item", &item_code)?, "stock_uom").to_string();
            row.stock_uom = Some(stock_uom.clone());
            let uom = set(&row.uom).unwrap_or(&stock_uom).to_string();
            row.uom = Some(uom.clone());
            let ordered = set(&row.sales_order_item)
                .map(|n| ("Sales Order Item", n))
                .or_else(|| set(&row.material_request_item).map(|n| ("Material Request Item", n)));
            let mut factor = None;
            if let Some((doctype, name)) = ordered {
                if ctx.registry.has(doctype) {
                    let source = row_of(ctx, doctype, name)?;
                    if text(&source, "item_code") == item_code && text(&source, "uom") == uom {
                        factor = Some(decimal(num(&source, "conversion_factor")));
                    }
                }
            }
            row.conversion_factor = if uom == stock_uom {
                Decimal::ONE
            } else {
                match factor {
                    Some(f) => f,
                    None => conversion_factor(ctx, &item_code, &uom, &stock_uom)?,
                }
            };
            row.stock_qty = decimal(p.qty(float(row.qty) * float(row.conversion_factor)));
        }
        Ok(())
    }

    fn check_whole_numbers(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let p = Precision::of(ctx);
        for row in &self.locations {
            for (uom, qty) in [
                (s(&row.uom), row.qty),
                (s(&row.stock_uom), row.stock_qty),
                (s(&row.stock_uom), row.picked_qty),
            ] {
                validate_uoms_are_enabled(ctx, &[uom])?;
                let qty = p.qty(float(qty));
                if qty.fract() != 0.0 && flag(&row_of(ctx, "UOM", uom)?, "must_be_whole_number") {
                    return Err(Error::validation_kind(
                        "UOMMustBeIntegerError",
                        format!(
                            "Row {}: Quantity ({}) cannot be a fraction. To allow this, disable '{}' in UOM {}.",
                            row.base.idx,
                            py_float(qty),
                            bold("Must be Whole Number"),
                            bold(uom)
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    /// `validate_free_stock_qty`: qty yang diambil tidak boleh melebihi saldo dikurangi pegangan Pick List lain.
    fn check_free_stock(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let p = Precision::of(ctx);
        let mut wanted: Vec<(String, String, f64, i64)> = Vec::new();
        for row in &self.locations {
            let qty = if !row.picked_qty.is_zero() || self.scan_mode || !self.submitted() {
                float(row.picked_qty)
            } else {
                float(row.stock_qty)
            };
            if qty == 0.0 {
                continue;
            }
            let (item, warehouse) = (s(&row.item_code), s(&row.warehouse));
            match wanted.iter_mut().find(|w| w.0 == item && w.1 == warehouse) {
                Some(found) => found.2 += qty,
                None => wanted.push((item.to_string(), warehouse.to_string(), qty, row.base.idx)),
            }
        }
        for (item, warehouse, qty, idx) in wanted {
            let actual: f64 = ctx
                .store
                .find(
                    "Bin",
                    &[
                        ("item_code", Value::from(item.as_str())),
                        ("warehouse", Value::from(warehouse.as_str())),
                    ],
                )?
                .iter()
                .map(|b| num(b, "actual_qty"))
                .sum();
            let taken: f64 = held(ctx, &item, &self.base.name)?
                .iter()
                .filter(|h| h.warehouse == warehouse)
                .map(|h| h.qty)
                .sum();
            let (qty, free) = (p.qty(qty), p.qty(actual - taken));
            if qty > free {
                return throw(format!(
                    "At Row #{idx}: The picked quantity {} for the item {} is greater than available stock {} in the warehouse {}.",
                    py_float(qty),
                    bold(&item),
                    py_float(free),
                    bold(&warehouse)
                ));
            }
        }
        Ok(())
    }

    /// Baris yang menunjuk Sales Order harus cocok dengan pesanannya.
    fn check_sales_order_rows(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !ctx.registry.has("Sales Order") {
            return Ok(());
        }
        for row in &self.locations {
            let Some(order) = set(&row.sales_order) else {
                continue;
            };
            let parent = row_of(ctx, "Sales Order", order)?;
            if text(&parent, "company") != s(&self.company) {
                return throw(format!(
                    "Row #{}: Company does not match Sales Order {order}",
                    row.base.idx
                ));
            }
            if let Some(detail) = set(&row.sales_order_item) {
                let item = row_of(ctx, "Sales Order Item", detail)?;
                if text(&item, "parent") != order || text(&item, "item_code") != s(&row.item_code) {
                    return throw(format!(
                        "Row #{}: Item Code does not match Sales Order {order}",
                        row.base.idx
                    ));
                }
            }
        }
        Ok(())
    }

    /// `set_item_locations`: susun ulang baris yang belum diambil menurut saldo gudang.
    pub fn set_item_locations(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.purpose_is("Material Transfer for Manufacture") && self.for_qty.is_zero() {
            return throw("Qty of Finished Goods Item should be greater than 0.");
        }
        let p = Precision::of(ctx);

        // `aggregate_item_qty`
        let mut grouped: Vec<(Vec<String>, PickListItem)> = Vec::new();
        for row in &self.locations {
            if !row.picked_qty.is_zero() {
                continue;
            }
            let Some(item_code) = set(&row.item_code) else {
                return throw(format!("Row #{}: Item Code is Mandatory", row.base.idx));
            };
            if !flag(&row_of(ctx, "Item", item_code)?, "is_stock_item") {
                continue;
            }
            let reference = set(&row.sales_order_item).or_else(|| set(&row.material_request_item));
            let key: Vec<String> = [item_code, s(&row.uom), s(&row.warehouse), reference.unwrap_or("")]
                .map(str::to_string)
                .to_vec();
            match grouped.iter_mut().find(|(k, _)| *k == key) {
                Some((_, found)) => {
                    found.qty += row.qty;
                    found.stock_qty += row.stock_qty;
                }
                None => grouped.push((key, row.clone())),
            }
        }

        let kept: Vec<PickListItem> = self
            .locations
            .iter()
            .filter(|r| !r.picked_qty.is_zero())
            .cloned()
            .collect();

        let all = ctx.store.find("Warehouse", &[])?;
        let from: Vec<String> = match set(&self.parent_warehouse) {
            Some(parent) => in_subtrees(&all, &[parent.to_string()])?,
            None => Vec::new(),
        };
        let company = s(&self.company).to_string();
        let usable = |warehouse: &str| {
            let Some(found) = all.iter().find(|w| text(w, "name") == warehouse) else {
                return false;
            };
            let inside = if from.is_empty() {
                text(found, "company") == company
            } else {
                from.iter().any(|w| w == warehouse)
            };
            inside
                && !(text(found, "company") == company && text(found, "warehouse_type") == "Transit")
                && (self.consider_rejected_warehouses || !flag(found, "is_rejected_warehouse"))
        };

        // total stock_qty per item (`item_count_map`)
        let required = |item_code: &str| -> f64 {
            grouped
                .iter()
                .filter(|(_, r)| s(&r.item_code) == item_code)
                .map(|(_, r)| float(r.stock_qty))
                .sum()
        };

        let mut available: Vec<(String, Vec<Location>)> = Vec::new();
        let mut updated: Vec<(Vec<String>, PickListItem)> = Vec::new();
        for (key, source) in &grouped {
            let item_code = s(&source.item_code).to_string();
            let at = match available.iter().position(|(code, _)| *code == item_code) {
                Some(at) => at,
                None => {
                    let mut bins = ctx
                        .store
                        .find("Bin", &[("item_code", Value::from(item_code.as_str()))])?;
                    bins.sort_by(|a, b| text(a, "creation").cmp(text(b, "creation")));
                    let mut locations: Vec<Location> = bins
                        .iter()
                        .filter(|b| num(b, "actual_qty") > 0.0 && usable(text(b, "warehouse")))
                        .map(|b| Location {
                            warehouse: text(b, "warehouse").to_string(),
                            qty: num(b, "actual_qty"),
                            batch_no: String::new(),
                            serial_nos: Vec::new(),
                        })
                        .collect();

                    // kurangi yang dipegang Pick List lain dan baris yang sudah diambil di daftar ini
                    let mut taken = held(ctx, &item_code, &self.base.name)?;
                    taken.extend(kept.iter().filter(|r| s(&r.item_code) == item_code).map(|r| {
                        let qty = if r.stock_qty.is_zero() {
                            r.picked_qty
                        } else {
                            r.stock_qty
                        };
                        Held {
                            pick_list: self.base.name.clone(),
                            status: String::new(),
                            warehouse: s(&r.warehouse).to_string(),
                            qty: float(qty),
                            batch_no: s(&r.batch_no).to_string(),
                            serials: serial_nos(s(&r.serial_no)),
                        }
                    }));
                    let item = row_of(ctx, "Item", &item_code)?;
                    if flag(&item, "has_serial_no") || flag(&item, "has_batch_no") {
                        let has_serial = flag(&item, "has_serial_no");
                        locations = tracked_locations(ctx, &item_code, &locations, has_serial, &taken)?;
                        for location in &mut locations {
                            location.qty = p.qty(location.qty);
                        }
                    } else {
                        for location in &mut locations {
                            let used: f64 = taken
                                .iter()
                                .filter(|h| h.warehouse == location.warehouse)
                                .map(|h| h.qty)
                                .sum();
                            location.qty = p.qty(location.qty - used);
                        }
                    }
                    locations.retain(|l| l.qty > 0.0);

                    let keep_all = flag(&row_of(ctx, "UOM", s(&source.uom))?, "must_be_whole_number");
                    let priority: Vec<String> =
                        set(&source.warehouse).map(str::to_string).into_iter().collect();
                    let locations = choose(locations, required(&item_code), &priority, keep_all);
                    available.push((item_code.clone(), locations));
                    available.len() - 1
                }
            };

            // `get_items_with_location_and_quantity`
            let whole = flag(&row_of(ctx, "UOM", s(&source.uom))?, "must_be_whole_number");
            let factor = if source.conversion_factor.is_zero() {
                1.0
            } else {
                float(source.conversion_factor)
            };
            let mut remaining = float(source.stock_qty);
            let locations = &mut available[at].1;
            while p.qty(remaining) > 0.0 && !locations.is_empty() {
                let mut location = locations.remove(0);
                let mut stock_qty = remaining.min(location.qty);
                let serialized = !location.serial_nos.is_empty();
                if serialized {
                    stock_qty = stock_qty.floor();
                    if stock_qty == 0.0 {
                        continue;
                    }
                }
                let mut qty = stock_qty / factor;
                if whole {
                    qty = qty.floor();
                    stock_qty = qty * factor;
                    if stock_qty == 0.0 {
                        continue;
                    }
                }
                let mut row = source.clone();
                row.base.name = String::new();
                row.qty = decimal(qty);
                row.stock_qty = decimal(stock_qty);
                row.warehouse = Some(location.warehouse.clone());
                if serialized || !location.batch_no.is_empty() {
                    // cint: qty nomor seri sudah dibulatkan ke bawah di atas
                    let count = (stock_qty.trunc().max(0.0) as usize).min(location.serial_nos.len());
                    let taken_serials: Vec<String> = location.serial_nos.drain(..count).collect();
                    row.batch_no = (!location.batch_no.is_empty()).then(|| location.batch_no.clone());
                    row.serial_no = serialized.then(|| taken_serials.join("\n"));
                    row.serial_and_batch_bundle = None;
                    row.use_serial_batch_fields = true;
                }
                let mut merge = key.clone();
                merge.push(location.warehouse.clone());
                merge.push(location.batch_no.clone());
                match updated.iter_mut().find(|(k, _)| *k == merge) {
                    Some((_, found)) => {
                        found.qty += row.qty;
                        found.stock_qty += row.stock_qty;
                        if let (Some(all), Some(more)) = (found.serial_no.as_mut(), row.serial_no.as_ref()) {
                            all.push('\n');
                            all.push_str(more);
                        }
                    }
                    None => updated.push((merge, row)),
                }
                remaining -= stock_qty;
                location.qty = p.qty(location.qty - stock_qty);
                if location.qty > 0.0 {
                    locations.insert(0, location);
                }
            }
        }

        let mut rows = kept;
        rows.extend(updated.into_iter().map(|(_, row)| row));
        for (i, row) in (1_i64..).zip(rows.iter_mut()) {
            row.base.idx = i;
        }
        self.locations = rows;
        Ok(())
    }

    fn status_now(&self, ctx: &Ctx<'_>) -> Result<String> {
        let row = match serde_json::to_value(self)? {
            Value::Object(row) => row,
            _ => Row::new(),
        };
        let rows: Vec<(f64, f64)> = self
            .locations
            .iter()
            .map(|r| (float(r.picked_qty), float(r.transferred_qty)))
            .collect();
        let transfer = transfer_status(s(&self.purpose), &rows);
        let method = move |m: &str| match m {
            "is_fully_transferred" => transfer == Some("Completed"),
            "is_partially_transferred" => transfer == Some("Partially Transferred"),
            _ => false,
        };
        Ok(get_status(PickList::DOCTYPE, &row, ctx.now().date(), &method))
    }

    /// `update_reference_qty`, `update_sales_order_picking_status`, dan `update_prevdoc_status`.
    fn update_references(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let p = Precision::of(ctx);
        let mut orders: Vec<&str> = Vec::new();
        if ctx.registry.has("Sales Order Item") {
            let allowance = 1.0 + setting(ctx, "over_picking_allowance")? / 100.0;
            let mut done: Vec<&str> = Vec::new();
            for row in &self.locations {
                if let Some(order) = set(&row.sales_order) {
                    if !orders.contains(&order) {
                        orders.push(order);
                    }
                }
                let Some(detail) = set(&row.sales_order_item) else {
                    continue;
                };
                if done.contains(&detail) {
                    continue;
                }
                done.push(detail);
                let picked: f64 = ctx
                    .store
                    .find("Pick List Item", &[("sales_order_item", Value::from(detail))])?
                    .iter()
                    .filter(|r| int(r, "docstatus") == 1)
                    .map(|r| num(r, "picked_qty"))
                    .sum();
                let ordered = num(&row_of(ctx, "Sales Order Item", detail)?, "stock_qty");
                if ordered != 0.0 && p.qty(picked) > p.qty(ordered * allowance) {
                    return throw(format!(
                        "You are picking more than required quantity for the item {}. Check if there is any other pick list created for the sales order {}.",
                        s(&row.item_code),
                        s(&row.sales_order)
                    ));
                }
                store::set_value(
                    ctx.store,
                    "Sales Order Item",
                    detail,
                    &[("picked_qty", number(decimal(picked)))],
                )?;
            }
        }
        for order in orders {
            update_picking_status(ctx, order)?;
        }
        if ctx.registry.has("Material Request Item") {
            let rows = ctx.store.find(
                "Pick List Item",
                &[("parent", Value::from(self.base.name.as_str()))],
            )?;
            let rule = UpdateRule {
                source_dt: "Pick List Item",
                join_field: "material_request_item",
                source_field: "picked_qty",
                target_dt: "Material Request Item",
                target_field: "picked_qty",
                target_parent_dt: "Material Request",
                target_ref_field: "stock_qty",
                percent_join_field: "material_request",
                ..UpdateRule::default()
            };
            update_qty(ctx, &self.base.name, self.submitted(), &rows, &[rule], &|_| false)?;
        }
        Ok(())
    }
}

/// `SalesOrder.update_picking_status`: `per_picked` dari baris item stok yang belum ditutup.
fn update_picking_status(ctx: &mut Ctx<'_>, order: &str) -> Result<()> {
    let items = ctx
        .store
        .find("Sales Order Item", &[("parent", Value::from(order))])?;
    let open: Vec<&Row> = items.iter().filter(|r| !flag(r, "closed")).collect();
    let basis: Vec<&Row> = if open.is_empty() {
        items.iter().collect()
    } else {
        open
    };
    let (mut picked, mut total) = (0.0, 0.0);
    for item in basis {
        if flag(&row_of(ctx, "Item", text(item, "item_code"))?, "is_stock_item") {
            picked += num(item, "picked_qty");
            total += num(item, "stock_qty");
        }
    }
    let mut percent = 0.0;
    if picked != 0.0 && total != 0.0 {
        percent = picked / total * 100.0;
        let allowance = setting(ctx, "over_picking_allowance")?;
        if picked > total + total * allowance / 100.0 {
            return throw(format!(
                "Total Picked Quantity {} is more than ordered qty {}. You can set the Over Picking Allowance in Stock Settings.",
                py_float(picked),
                py_float(total + total * allowance / 100.0)
            ));
        }
    }
    store::set_value(
        ctx.store,
        "Sales Order",
        order,
        &[("per_picked", number(decimal(percent)))],
    )
}

impl Controller for PickList {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.check_supported()?;
        self.set_stock_qty(ctx)?;
        self.check_whole_numbers(ctx)?;
        if self.purpose_is("Material Transfer for Manufacture") && self.for_qty.is_zero() {
            return throw("Qty of Finished Goods Item should be greater than 0.");
        }
        self.check_free_stock(ctx)?;
        self.check_sales_order_rows(ctx)
    }

    fn before_save(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.status = Some(self.status_now(ctx)?);
        if !self.pick_manually {
            self.set_item_locations(ctx)?;
        }
        for row in &self.locations {
            if let Some(order) = set(&row.sales_order) {
                if ctx.registry.has("Sales Order")
                    && num(&row_of(ctx, "Sales Order", order)?, "per_picked") == 100.0
                {
                    return throw(format!(
                        "Row #{}: item {} has been picked already.",
                        row.base.idx,
                        s(&row.item_code)
                    ));
                }
            }
            let Some(warehouse) = set(&row.warehouse) else {
                return Err(Error::validation_kind(
                    "MissingWarehouseValidationError",
                    format!("Row {}: Warehouse is required", row.base.idx),
                ));
            };
            let company = text(&row_of(ctx, "Warehouse", warehouse)?, "company").to_string();
            if company != s(&self.company) {
                return Err(Error::validation_kind(
                    "IncorrectWarehouseValidationError",
                    format!(
                        "Row {}: Warehouse {} is linked to company {}. Please select a warehouse belonging to company {}.",
                        row.base.idx,
                        bold(warehouse),
                        bold(&company),
                        bold(s(&self.company))
                    ),
                ));
            }
        }
        Ok(())
    }

    fn before_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        for row in &mut self.locations {
            if self.scan_mode && row.picked_qty < row.stock_qty {
                return throw(format!(
                    "Row {} picked quantity is less than the required quantity, additional {} {} required.",
                    row.base.idx,
                    py_float(float(row.stock_qty - row.picked_qty)),
                    s(&row.stock_uom)
                ));
            }
            if !self.scan_mode && row.picked_qty.is_zero() {
                row.picked_qty = row.stock_qty;
            }
        }
        self.status = Some(self.status_now(ctx)?);
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        refresh_status(ctx, &self.base.name)?;
        self.update_references(ctx)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        refresh_status(ctx, &self.base.name)?;
        self.update_references(ctx)
    }

    fn ignore_linked_doctypes(&self) -> &[&str] {
        &[
            "Serial and Batch Bundle",
            "Stock Reservation Entry",
            "Delivery Note",
        ]
    }
}

/// Baris Stock Entry yang merujuk baris Pick List.
#[derive(Debug)]
pub(crate) struct TransferLine<'a> {
    pub(crate) idx: usize,
    pub(crate) pick_item: &'a str,
    pub(crate) item_code: &'a str,
    pub(crate) source: &'a str,
    pub(crate) qty: f64,
}

/// `validate_against_pick_list` Stock Entry: item, gudang asal, dan batas qty yang dipindahkan.
pub(crate) fn check_stock_entry(ctx: &mut Ctx<'_>, lines: &[TransferLine<'_>]) -> Result<()> {
    let p = Precision::of(ctx);
    let mut moved: Vec<(&str, f64)> = Vec::new();
    for line in lines {
        let TransferLine {
            idx,
            pick_item,
            item_code,
            source,
            qty,
        } = *line;
        let picked = row_of(ctx, "Pick List Item", pick_item)?;
        if picked.is_empty() {
            continue;
        }
        let list = text(&picked, "parent").to_string();
        if text(&picked, "item_code") != item_code {
            return throw(format!(
                "Row #{idx}: Item {} is not the item {} picked in {list}.",
                bold(item_code),
                bold(text(&picked, "item_code"))
            ));
        }
        if !source.is_empty() && text(&picked, "warehouse") != source {
            return throw(format!(
                "Row #{idx}: Item {} was picked from {}, not {}.",
                bold(item_code),
                bold(text(&picked, "warehouse")),
                bold(source)
            ));
        }
        let total = match moved.iter_mut().find(|(n, _)| *n == pick_item) {
            Some(found) => {
                found.1 += qty;
                found.1
            }
            None => {
                moved.push((pick_item, qty));
                qty
            }
        };
        let transferred = p.qty(num(&picked, "transferred_qty") + total);
        let allowed = p.qty(num(&picked, "picked_qty"));
        if transferred > allowed {
            return throw(format!(
                "Row #{idx}: Item {} is transferred more than the {} allowed in {list}.",
                bold(item_code),
                py_float(allowed)
            ));
        }
    }
    Ok(())
}

/// Perbarui `transferred_qty` dan status Pick List setelah Stock Entry `name` disubmit atau dibatalkan.
pub(crate) fn update_from_stock_entry(ctx: &mut Ctx<'_>, name: &str, submitting: bool) -> Result<()> {
    let rows: Vec<Row> = ctx
        .store
        .find("Stock Entry Detail", &[("parent", Value::from(name))])?
        .into_iter()
        .filter(|r| !text(r, "pick_list_item").is_empty())
        .collect();
    let list = text(&row_of(ctx, "Stock Entry", name)?, "pick_list").to_string();
    if !rows.is_empty() {
        let rule = UpdateRule {
            source_dt: "Stock Entry Detail",
            join_field: "pick_list_item",
            source_field: "transfer_qty",
            target_dt: "Pick List Item",
            target_field: "transferred_qty",
            target_parent_dt: "Pick List",
            target_ref_field: "picked_qty",
            ..UpdateRule::default()
        };
        update_qty(ctx, name, submitting, &rows, &[rule], &|_| false)?;
    }
    if list.is_empty() {
        return Ok(());
    }
    refresh_status(ctx, &list)
}
