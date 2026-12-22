//! Master stok dan ledger (Item, Warehouse, Price List, Batch, Serial, Stock Ledger Entry, Bin, valuasi).
//!
//! Lapisan dependensi: 4. Rencana kerja: `docs/rencana-kerja/M03-stock.md`.
//!
//! Struct 40 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs` (STK-01-001).

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub mod valuation;

pub use doctypes::*;

// Dipakai controller dan mesin stok yang menyusul.
extern crate erp_accounts_core as _;
extern crate erp_setup as _;
