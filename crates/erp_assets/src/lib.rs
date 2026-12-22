//! Modul Assets. Aset tetap: Asset, Asset Category, jadwal penyusutan, perpindahan, perbaikan, kapitalisasi, penyesuaian nilai, pemeliharaan aset, Location (pohon).
//!
//! Lapisan dependensi: 7.
//!
//! Struct 26 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

mod masters;

mod team;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType modul ini dan controller yang sudah ada.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<AssetMaintenanceTeam>()
        .controller::<AssetShiftFactor>();
    Ok(reg)
}

// Dipakai controller yang menyusul.
extern crate erp_accounts_core as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
extern crate erp_transactions as _;
