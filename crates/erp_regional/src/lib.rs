//! Modul Regional. Aturan khusus negara: UAE VAT, South Africa VAT, impor faktur supplier (Italia), Lower Deduction Certificate (India), dan regional_overrides.
//!
//! Lapisan dependensi: 8.
//!
//! Struct 6 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

mod masters;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType modul ini dan controller yang sudah ada.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<SouthAfricaVatSettings>()
        .controller::<UaeVatSettings>();
    Ok(reg)
}

// Dipakai controller yang menyusul.
extern crate erp_accounts as _;
extern crate erp_accounts_core as _;
extern crate erp_transactions as _;
