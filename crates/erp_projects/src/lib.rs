//! Modul Projects. Proyek: Project, Task (pohon), Timesheet, Activity Type/Cost, Project Template, Project Update.
//!
//! Lapisan dependensi: 6.
//!
//! Struct 15 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

// Dipakai controller yang menyusul.
extern crate erp_accounts_core as _;
extern crate erp_party as _;
extern crate erp_setup as _;
extern crate frappe_core as _;
