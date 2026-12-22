//! Modul Setup (port `erpnext/setup`): perusahaan, karyawan, struktur organisasi, dan master pengelompokan
//! berbentuk pohon; juga UOM, Brand, Holiday List, kurs, aturan otorisasi, dan setup wizard.
//!
//! Lapisan dependensi: 2. Rencana kerja: `docs/rencana-kerja/M01-setup.md`.
//!
//! - Struct DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs` (SET-01-001).

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;
