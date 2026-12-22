//! Modul Manufacturing. Produksi: BOM, Work Order, Job Card, Production Plan, Routing, Operation, Workstation, BOM Creator, Blanket Order, Master Production Schedule, Sales Forecast, Plant Floor, Downtime Entry.
//!
//! Lapisan dependensi: 8.
//!
//! Struct 53 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

// Dipakai controller yang menyusul.
extern crate erp_accounts_core as _;
extern crate erp_setup as _;
extern crate erp_stock as _;
extern crate erp_stock_core as _;
extern crate erp_transactions as _;
extern crate frappe_core as _;
