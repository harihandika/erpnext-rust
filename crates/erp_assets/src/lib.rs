//! Modul Assets. Aset tetap: Asset, Asset Category, jadwal penyusutan, perpindahan, perbaikan, kapitalisasi, penyesuaian nilai, pemeliharaan aset, Location (pohon).
//!
//! Lapisan dependensi: 7.
//!
//! Struct 26 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

// Dipakai controller yang menyusul.
extern crate erp_accounts_core as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
extern crate erp_transactions as _;
extern crate frappe_core as _;
