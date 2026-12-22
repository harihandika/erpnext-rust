//! Modul Communication. Communication Medium: pengaturan kanal komunikasi dan jadwal slot penanganan.
//!
//! Lapisan dependensi: 3.
//!
//! Struct 2 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

mod masters;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType modul ini dan controller yang sudah ada.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?.controller::<CommunicationMedium>();
    Ok(reg)
}

// Dipakai controller yang menyusul.
extern crate erp_setup as _;
