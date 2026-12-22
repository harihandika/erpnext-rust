//! Modul Manufacturing. Produksi: BOM, Work Order, Job Card, Production Plan, Routing, Operation, Workstation, BOM Creator, Blanket Order, Master Production Schedule, Sales Forecast, Plant Floor, Downtime Entry.
//!
//! Lapisan dependensi: 8.
//!
//! Struct 53 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

mod downtime;
mod masters;

mod settings;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType modul ini dan controller yang sudah ada.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<DowntimeEntry>()
        .controller::<ManufacturingSettings>()
        .controller::<Operation>()
        .controller::<WorkstationOperatingComponent>();
    Ok(reg)
}

// Dipakai controller yang menyusul.
extern crate erp_accounts_core as _;
extern crate erp_setup as _;
extern crate erp_stock as _;
extern crate erp_stock_core as _;
extern crate erp_transactions as _;
