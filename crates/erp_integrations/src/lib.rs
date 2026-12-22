//! Modul ERPNext Integrations. Integrasi pihak ketiga: Plaid (sinkronisasi transaksi bank).
//!
//! Lapisan dependensi: 8.
//!
//! Struct 1 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

// Dipakai controller yang menyusul.
extern crate erp_accounts as _;
extern crate frappe_core as _;
