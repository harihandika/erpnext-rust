//! Modul Maintenance. Pemeliharaan purna jual: Maintenance Schedule dan Maintenance Visit untuk item yang dijual ke pelanggan.
//!
//! Lapisan dependensi: 5.
//!
//! Struct 5 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

pub mod api;
pub mod reports;
pub mod schedule;
mod util;
pub mod visit;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType dan controller Maintenance.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<MaintenanceSchedule>()
        .controller::<MaintenanceVisit>();
    api::register(reg);
    reports::register(reg);
    Ok(reg)
}

// Dipakai lewat DocType-nya (Serial No, Serial and Batch Bundle, Stock Ledger Entry).
extern crate erp_setup as _;
extern crate erp_stock_core as _;
