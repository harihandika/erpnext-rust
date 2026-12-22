//! Modul Utilities. Utilitas umum: Video, Rename Tool, Portal User, serta fungsi pembantu yang dipakai modul lain.
//!
//! Lapisan dependensi: 2.
//!
//! Struct 3 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

// Dipakai controller yang menyusul.
extern crate frappe_core as _;
