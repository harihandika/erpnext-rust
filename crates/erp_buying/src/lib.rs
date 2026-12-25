//! Modul Buying. Pembelian: Supplier, Request for Quotation, Supplier Quotation, Purchase Order, Supplier Scorecard, Buying Settings.
//!
//! Lapisan dependensi: 7.
//!
//! Struct 16 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub mod mappers;
pub mod purchase_order;

mod plain;
mod settings;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType modul ini, controllernya, dan mapper Purchase Order. DocType Setup, akuntansi, dan stok
/// didaftarkan terpisah.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<SupplierScorecardStanding>()
        .controller::<BuyingSettings>()
        .controller::<PurchaseOrder>();
    mappers::register(reg);
    Ok(reg)
}

// Dipakai controller yang menyusul.
extern crate erp_accounts_core as _;
extern crate erp_party as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
