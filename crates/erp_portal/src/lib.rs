//! Modul Portal. Pengaturan portal web (Website Attribute, Website Filter Field) untuk tampilan item/pesanan di portal pelanggan.
//!
//! Lapisan dependensi: 5.
//!
//! Struct 2 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

// Dipakai controller yang menyusul.
extern crate erp_stock_core as _;
extern crate frappe_core as _;
