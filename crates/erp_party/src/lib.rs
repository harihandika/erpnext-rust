//! Master pihak: Customer dan Supplier, plus default pihak (port accounts/party.py). Dipakai Selling, Buying, Accounts, dan Stock.
//!
//! Lapisan dependensi: 5.
//!
//! Struct 10 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

// Dipakai controller yang menyusul.
extern crate erp_accounts_core as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
extern crate frappe_core as _;
