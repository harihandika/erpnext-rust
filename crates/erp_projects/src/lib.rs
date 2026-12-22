//! Modul Projects. Proyek: Project, Task (pohon), Timesheet, Activity Type/Cost, Project Template, Project Update.
//!
//! Lapisan dependensi: 6.
//!
//! Struct 15 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

mod plain;

mod masters;

mod settings;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType modul ini dan controller yang sudah ada.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<ProjectsSettings>()
        .controller::<ProjectType>()
        .controller::<ActivityCost>()
        .controller::<ProjectTemplate>()
        .controller::<ActivityType>()
        .controller::<TaskType>();
    Ok(reg)
}

// Dipakai controller yang menyusul.
extern crate erp_accounts_core as _;
extern crate erp_party as _;
extern crate erp_setup as _;
