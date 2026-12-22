//! Modul Support. Layanan pelanggan: Issue, Service Level Agreement, Warranty Claim, Issue Priority/Type.
//!
//! Lapisan dependensi: 3.
//!
//! Struct 11 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

mod plain;

mod settings;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType modul ini dan controller yang sudah ada.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<SupportSettings>()
        .controller::<IssuePriority>()
        .controller::<IssueType>();
    Ok(reg)
}

// Dipakai controller yang menyusul.
extern crate erp_setup as _;
