//! Modul Support. Layanan pelanggan: Issue, Service Level Agreement, Warranty Claim, Issue Priority/Type.
//!
//! Lapisan dependensi: 3.
//!
//! Struct 11 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub mod issue;

mod plain;

pub mod api;
pub mod customer;

pub mod reports;

mod settings;

pub mod sla;

mod util;

mod warranty;

pub use doctypes::*;

use frappe_core::document::DocEvent;
use frappe_core::scheduler::Frequency;
use frappe_core::{Registry, Result};

/// Mendaftarkan DocType modul ini dan controller yang sudah ada.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<SupportSettings>()
        .controller::<IssuePriority>()
        .controller::<IssueType>()
        .controller::<Issue>()
        .controller::<ServiceLevelAgreement>()
        .controller::<WarrantyClaim>()
        .doc_event("Contact", DocEvent::OnTrash, issue::update_issue)
        .doc_event(
            "Communication",
            DocEvent::OnUpdate,
            issue::set_first_response_time,
        )
        .scheduler_event(
            Frequency::Hourly,
            sla::FAIL_OVERDUE_JOB,
            sla::fail_overdue_agreements,
        )
        .scheduler_event(
            Frequency::DailyMaintenance,
            sla::CHECK_STATUS_JOB,
            sla::check_agreement_status,
        )
        .scheduler_event(
            Frequency::DailyMaintenance,
            issue::AUTO_CLOSE_JOB,
            issue::auto_close_tickets,
        );
    api::register(reg);
    Ok(reports::register(reg))
}

// Dipakai controller yang menyusul.
extern crate erp_setup as _;
