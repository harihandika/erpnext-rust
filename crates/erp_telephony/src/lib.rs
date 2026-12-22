//! Modul Telephony. Telepon: Call Log, Incoming Call Settings, Voice Call Settings, Telephony Call Type.
//!
//! Lapisan dependensi: 4.
//!
//! Struct 5 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

// Dipakai controller yang menyusul.
extern crate erp_crm as _;
extern crate frappe_core as _;
