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

// Dipakai controller yang menyusul.
extern crate erp_setup as _;
extern crate erp_stock_core as _;
extern crate frappe_core as _;
