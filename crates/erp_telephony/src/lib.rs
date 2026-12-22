//! Modul Telephony. Telepon: Call Log, Incoming Call Settings, Voice Call Settings, Telephony Call Type.
//!
//! Lapisan dependensi: 4.
//!
//! Struct 5 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

mod masters;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType modul ini dan controller yang sudah ada.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?.controller::<IncomingCallSettings>();
    Ok(reg)
}

// Dipakai controller yang menyusul.
extern crate erp_crm as _;
