//! Master akuntansi dan ledger (Account, Cost Center, Fiscal Year, GL Entry, Payment Ledger Entry, template pajak).
//!
//! Lapisan dependensi: 3. Rencana kerja: `docs/rencana-kerja/M02-accounts.md`.
//!
//! Struct 98 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs` (ACC-01-001).

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

// Dependensi yang direncanakan (lihat Cargo.toml).
extern crate erp_setup as _;
