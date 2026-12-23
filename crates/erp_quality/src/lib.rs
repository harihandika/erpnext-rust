//! Modul Quality Management (pilot fase 0).
//!
//! Manajemen mutu: Quality Goal, Quality Procedure (pohon), Quality Review, Quality Action, Quality Feedback,
//! Quality Meeting, Non Conformance. Rencana kerja: `docs/rencana-kerja/M13-quality-management.md`.
//!
//! - Struct untuk 16 DocType dibangkitkan dari JSON DocType ERPNext di `doctypes/` oleh `build.rs`.
//! - [`controllers`]: logika `validate` per DocType (port `quality_management/doctype/*/*.py`).
//! - [`jobs`]: job `review` (`daily_maintenance`), didaftarkan ke scheduler oleh [`register`].
//! - [`api`]: fungsi whitelist `/api/method` (`get_children`, `add_node`).
//! - Quality Procedure memakai `frappe_core::nestedset` (pohon `lft`/`rgt`).

/// Struct DocType hasil codegen. Lihat [`doctypes::DOCTYPES`] untuk daftarnya.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub mod api;
pub mod controllers;
pub mod jobs;
pub mod reports;

pub use doctypes::*;

use frappe_core::scheduler::Frequency;
use frappe_core::{Registry, Result};

/// Method Python yang digantikan [`jobs::review`] (kunci baris `Scheduled Job Type`).
pub const REVIEW_JOB: &str = "erpnext.quality_management.doctype.quality_review.quality_review.review";

/// Mendaftarkan modul ke registri: DocType, controller untuk `/api/resource`, fungsi whitelist ([`api`]), dan job
/// terjadwal (`scheduler_events` di `hooks.py`).
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<NonConformance>()
        .controller::<QualityAction>()
        .controller::<QualityFeedback>()
        .controller::<QualityFeedbackTemplate>()
        .controller::<QualityGoal>()
        .controller::<QualityMeeting>()
        .controller::<QualityProcedure>()
        .controller::<QualityReview>();
    api::register(reg);
    reports::register(reg);
    Ok(reg.scheduler_event(Frequency::DailyMaintenance, REVIEW_JOB, jobs::review))
}
