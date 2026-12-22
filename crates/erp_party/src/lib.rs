//! Master pihak: Customer dan Supplier, plus default pihak (port accounts/party.py). Dipakai Selling, Buying, Accounts, dan Stock.
//!
//! Lapisan dependensi: 5.
//!
//! Struct 10 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

mod party;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType pihak dan controller Customer/Supplier.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<Customer>()
        .controller::<Supplier>();
    Ok(reg)
}

// Dipakai controller yang menyusul.
extern crate erp_accounts_core as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
