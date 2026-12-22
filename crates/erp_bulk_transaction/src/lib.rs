//! Modul Bulk Transaction. Membuat dokumen secara massal dari list view (mis. banyak Sales Order -> Sales Invoice) dan mencatat hasilnya di log.
//!
//! Lapisan dependensi: 2.
//!
//! Struct 2 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

// Dipakai controller yang menyusul.
extern crate frappe_core as _;
