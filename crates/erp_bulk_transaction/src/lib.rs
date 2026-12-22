//! Modul Bulk Transaction. Membuat dokumen secara massal dari list view (mis. banyak Sales Order -> Sales Invoice) dan mencatat hasilnya di log.
//!
//! Lapisan dependensi: 2.
//!
//! Struct 2 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

mod plain;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType modul ini dan controller yang sudah ada.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<BulkTransactionLogDetail>();
    Ok(reg)
}

// Dipakai controller yang menyusul.
