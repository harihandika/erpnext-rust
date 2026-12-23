//! Quick Stock Balance (STK-03-003): Single tanpa logika, ditambah fungsi whitelist `get_stock_item_details`.

use frappe_core::document::Controller;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde::{Deserialize, Serialize};
use frappe_core::meta::serde_json::Value;
use frappe_core::method::Method;
use frappe_core::num::cint;
use frappe_core::{Ctx, Error, Perm, Registry, Result, nestedset, permissions, store};

use erp_stock_core::utils::{balance_qty_on, stock_value_on};
use erp_stock_core::{Item, Warehouse};

use crate::QuickStockBalance;

impl Controller for QuickStockBalance {}

/// Path Python `get_stock_item_details`.
pub const GET_STOCK_ITEM_DETAILS: &str =
    "erpnext.stock.doctype.quick_stock_balance.quick_stock_balance.get_stock_item_details";

/// Argumen `get_stock_item_details`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct StockItemArgs {
    /// Gudang (grup: saldo gudang daun di bawahnya).
    pub warehouse: String,
    /// Tanggal saldo (`YYYY-MM-DD`).
    pub date: String,
    /// Item; diabaikan bila `barcode` diisi.
    #[serde(default)]
    pub item: Option<String>,
    /// Barcode Item.
    #[serde(default)]
    pub barcode: Option<String>,
}

/// Hasil `get_stock_item_details`.
#[derive(Debug, Default, Serialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct StockItemDetails {
    /// Kode Item.
    pub item: String,
    /// Semua barcode Item.
    pub barcodes: Vec<String>,
    /// Saldo qty pada tanggal itu.
    pub qty: f64,
    /// Nilai stok pada tanggal itu.
    pub value: f64,
    /// Gambar Item.
    pub image: Option<String>,
}

fn refuse<T>() -> Result<T> {
    Err(Error::PermissionDenied("Insufficient Permission".into()))
}

fn readable(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<bool> {
    let Some(row) = store::get(ctx.store, doctype, name)? else {
        return Ok(false);
    };
    permissions::has_permission(ctx, doctype, Perm::Read, Some(&row))
}

/// `get_stock_item_details`: qty, nilai, barcode, dan gambar Item di gudang pada tanggal tertentu.
pub fn get_stock_item_details(ctx: &mut Ctx<'_>, args: StockItemArgs) -> Result<StockItemDetails> {
    if !permissions::has_permission(ctx, Item::DOCTYPE, Perm::Read, None)? {
        return refuse();
    }
    let warehouse = args.warehouse.trim().to_string();
    if warehouse.is_empty() || !readable(ctx, Warehouse::DOCTYPE, &warehouse)? {
        return refuse();
    }
    let group = store::get(ctx.store, Warehouse::DOCTYPE, &warehouse)?
        .is_some_and(|w| w.get("is_group").is_some_and(|v| cint(v, 0) != 0));
    if group {
        for child in nestedset::descendants_of(ctx, Warehouse::DOCTYPE, &warehouse)? {
            if !readable(ctx, Warehouse::DOCTYPE, &child)? {
                return refuse();
            }
        }
    }
    let item = match args.barcode.as_deref().filter(|b| !b.is_empty()) {
        Some(barcode) => {
            let rows = ctx
                .store
                .find("Item Barcode", &[("barcode", Value::from(barcode))])?;
            let Some(parent) = rows
                .first()
                .and_then(|r| r.get("parent"))
                .and_then(Value::as_str)
                .map(str::to_string)
            else {
                return Err(Error::validation(
                    "Invalid Barcode. There is no Item attached to this barcode.",
                ));
            };
            if !readable(ctx, Item::DOCTYPE, &parent)? {
                return refuse();
            }
            parent
        }
        None => {
            let item = args.item.unwrap_or_default().trim().to_string();
            if item.is_empty() || !readable(ctx, Item::DOCTYPE, &item)? {
                return refuse();
            }
            item
        }
    };
    let barcodes = ctx
        .store
        .find("Item Barcode", &[("parent", Value::from(item.as_str()))])?
        .iter()
        .filter_map(|r| r.get("barcode").and_then(Value::as_str).map(str::to_string))
        .collect();
    let qty = balance_qty_on(ctx, &item, &warehouse, &args.date)?;
    let value = stock_value_on(ctx, &[warehouse.as_str()], &args.date, Some(&item), None)?;
    let image = store::get(ctx.store, Item::DOCTYPE, &item)?
        .and_then(|r| r.get("image").and_then(Value::as_str).map(str::to_string));
    Ok(StockItemDetails {
        item,
        barcodes,
        qty,
        value,
        image,
    })
}

/// Mendaftarkan fungsi whitelist Quick Stock Balance.
pub fn register(reg: &mut Registry) -> &mut Registry {
    reg.whitelist(GET_STOCK_ITEM_DETAILS, Method::new(get_stock_item_details))
}
