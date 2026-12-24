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

pub mod api;
pub mod costing;
pub mod overview;
pub mod project;
pub mod reports;

pub mod task;

pub mod timesheet;

mod util;

mod masters;

mod settings;

pub use doctypes::*;

use frappe_core::scheduler::Frequency;
use frappe_core::{Registry, Result};

/// Mendaftarkan DocType modul ini dan controller yang sudah ada.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<ProjectsSettings>()
        .controller::<ProjectType>()
        .controller::<ActivityCost>()
        .controller::<ProjectTemplate>()
        .controller::<ActivityType>()
        .controller::<TaskType>()
        .controller::<Project>()
        .controller::<ProjectUpdate>()
        .controller::<Task>()
        .controller::<Timesheet>()
        .scheduler_event(
            Frequency::DailyMaintenance,
            task::OVERDUE_JOB,
            task::set_tasks_as_overdue,
        )
        .scheduler_event(
            Frequency::DailyMaintenance,
            project::SALES_BILLING_JOB,
            project::update_project_sales_billing,
        );
    api::register(reg);
    Ok(reports::register(reg))
}

// Dipakai controller yang menyusul.
extern crate erp_accounts_core as _;
extern crate erp_party as _;
