//! Modul EDI. Daftar kode standar (Code List, Common Code), mis. kode UN/ECE untuk pertukaran data elektronik.
//!
//! Lapisan dependensi: 2.
//!
//! Struct 2 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

mod common_code;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType modul ini dan controllernya.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?.controller::<CommonCode>();
    Ok(reg)
}

// Dipakai controller yang menyusul.
