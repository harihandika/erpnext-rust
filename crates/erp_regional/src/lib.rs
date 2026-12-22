//! Modul Regional. Aturan khusus negara: UAE VAT, South Africa VAT, impor faktur supplier (Italia), Lower Deduction Certificate (India), dan regional_overrides.
//!
//! Lapisan dependensi: 8.
//!
//! Struct 6 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

// Dipakai controller yang menyusul.
extern crate erp_accounts as _;
extern crate erp_accounts_core as _;
extern crate erp_transactions as _;
extern crate frappe_core as _;
