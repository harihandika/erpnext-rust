//! Modul Selling. Penjualan: Customer, Quotation, Sales Order, Product Bundle, Proforma Invoice, Installation Note, Selling Settings, dan laporan penjualan.
//!
//! Lapisan dependensi: 7.
//!
//! Struct 17 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

// Dipakai controller yang menyusul.
extern crate erp_accounts_core as _;
extern crate erp_crm as _;
extern crate erp_party as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
extern crate erp_transactions as _;
extern crate frappe_core as _;
