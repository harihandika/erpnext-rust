//! Modul Support. Layanan pelanggan: Issue, Service Level Agreement, Warranty Claim, Issue Priority/Type.
//!
//! Lapisan dependensi: 3.
//!
//! Struct 11 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

// Dipakai controller yang menyusul.
extern crate erp_setup as _;
extern crate frappe_core as _;
