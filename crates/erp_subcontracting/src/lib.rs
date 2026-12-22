//! Modul Subcontracting. Subkontrak (maklon): Subcontracting Order, Subcontracting Receipt, Subcontracting Inward Order, Subcontracting BOM.
//!
//! Lapisan dependensi: 9.
//!
//! Struct 13 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

// Dipakai controller yang menyusul.
extern crate erp_buying as _;
extern crate erp_manufacturing as _;
extern crate erp_setup as _;
extern crate erp_stock as _;
extern crate erp_stock_core as _;
extern crate erp_transactions as _;
extern crate frappe_core as _;
