//! Dokumen stok: Material Request, Purchase Receipt, Delivery Note, Stock Entry, Stock Reconciliation, Pick List.
//!
//! Lapisan dependensi: 7.
//!
//! Struct 39 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub mod action_api;
pub mod bin_qty;
mod budget;
pub mod closing;
mod common;
pub mod company_restriction;
pub mod delivery_trip;
pub mod endpoints;
mod inspection;
mod internal_transfer;
pub mod item_api;
pub mod landed_cost;
pub mod mappers;
pub mod material_request;
pub mod packing_slip;
pub mod pick_list;
pub mod picking_api;
mod purchase_receipt_gl;
pub mod quality_inspection;
pub mod quick_stock_balance;
pub mod reorder;
pub mod reports;
mod repost;
pub mod reposting;
mod returns;
pub mod sabb_api;
pub mod shipment;
pub mod standard_cost;
pub mod stock_entry;
pub mod stock_reconciliation;
pub mod stock_reservation;
mod tracking;
pub mod trade;
pub mod voucher_api;

mod settings;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType dokumen stok dan controllernya. DocType Setup, akuntansi, dan stok inti didaftarkan
/// terpisah.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<DeliverySettings>()
        .controller::<ItemStandardCost>()
        .controller::<DeliveryTrip>()
        .controller::<Shipment>()
        .controller::<ItemVariantSettings>()
        .controller::<LandedCostVoucher>()
        .controller::<MaterialRequest>()
        .controller::<PackingSlip>()
        .controller::<PickList>()
        .controller::<QualityInspection>()
        .controller::<QuickStockBalance>()
        .controller::<StockRepostingSettings>()
        .controller::<DeliveryNote>()
        .controller::<PurchaseReceipt>()
        .controller::<StockEntry>()
        .controller::<StockReconciliation>()
        .controller::<StockReservationEntry>();
    material_request::register(reg);
    bin_qty::register(reg);
    closing::register(reg);
    mappers::register(reg);
    company_restriction::register(reg);
    delivery_trip::register(reg);
    shipment::register(reg);
    reorder::register(reg);
    endpoints::register(reg);
    reposting::register(reg);
    stock_reservation::register(reg);
    quick_stock_balance::register(reg);
    voucher_api::register(reg);
    sabb_api::register(reg);
    picking_api::register(reg);
    action_api::register(reg);
    item_api::register(reg);
    standard_cost::register(reg);
    reports::register(reg);
    Ok(reg)
}

// Dipakai controller yang menyusul.
extern crate erp_party as _;
extern crate erp_setup as _;
extern crate erp_transactions as _;
