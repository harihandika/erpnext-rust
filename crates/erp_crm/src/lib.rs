//! Modul CRM. Manajemen pelanggan prospek: Lead, Opportunity, Prospect, Campaign, Email Campaign, Contract, Appointment, Competitor.
//!
//! Lapisan dependensi: 3.
//!
//! Struct 28 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.
//!
//! - [`lead`]: Lead, status Lead, Lead -> Opportunity.
//! - [`opportunity`]: Opportunity, kalah/status massal, job `auto_close_opportunity`.
//! - [`prospect`]: Prospect, Prospect -> Opportunity, hapus kontak/alamat milik dokumen.
//! - [`contract`]: Contract, Contract Template, job status kontrak.
//! - [`campaign`]: Campaign dan CRM Settings.
//! - [`frappe_crm`]: sinkronisasi Prospect dan Customer dari Frappe CRM.
//! - [`jobs`]: job Event hari ini.
//! - [`reports`]: Script Report CRM.
//! - [`util`]: kunci nomor telepon dan fungsi bantu.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

mod plain;

pub mod api;
pub mod appointment;
mod booking;

pub mod campaign;
pub mod contract;
pub mod email_campaign;
pub mod events;
pub mod frappe_crm;
pub mod jobs;
pub mod lead;
pub mod mapper;
pub mod opportunity;
pub mod prospect;
pub mod reports;
pub mod util;

pub use doctypes::*;

use frappe_core::document::DocEvent;
use frappe_core::meta::DocTypeInfo;
use frappe_core::scheduler::Frequency;
use frappe_core::{Registry, Result};

/// Mendaftarkan DocType modul ini, controller, dan job terjadwal (`scheduler_events` di `hooks.py`).
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<Appointment>()
        .controller::<AppointmentBookingSettings>()
        .controller::<Campaign>()
        .controller::<Competitor>()
        .controller::<Contract>()
        .controller::<ContractTemplate>()
        .controller::<CrmSettings>()
        .controller::<EmailCampaign>()
        .controller::<Lead>()
        .controller::<MarketSegment>()
        .controller::<Opportunity>()
        .controller::<OpportunityLostReason>()
        .controller::<OpportunityType>()
        .controller::<Prospect>()
        .controller::<SalesStage>();
    // Tabel anak `autoincrement` (CRM Note, Prospect Opportunity): inti memberi baris anak nama hash, sedangkan
    // skema PostgreSQL membuat kolom `name` bigint. Sampai inti mendukung autoincrement, pakai nama hash.
    for doctype in [CrmNote::DOCTYPE, ProspectOpportunity::DOCTYPE] {
        let mut meta = reg.get(doctype)?.clone();
        meta.autoname = None;
        reg.add(meta);
    }
    api::register(reg);
    frappe_crm::register(reg);
    Ok(reports::register(reg)
        .doc_event("Event", DocEvent::AfterInsert, events::link_events_with_prospect)
        .doc_event("Contact", DocEvent::Validate, events::update_lead_phone_numbers)
        .doc_event(
            "Communication",
            DocEvent::AfterInsert,
            events::link_communications_with_prospect,
        )
        .doc_event(
            "Communication",
            DocEvent::AfterInsert,
            events::update_modified_timestamp,
        )
        .doc_event(
            "Contact Us Settings",
            DocEvent::OnUpdate,
            events::disable_opportunity_creation,
        )
        .doc_event(
            "Email Unsubscribe",
            DocEvent::AfterInsert,
            events::unsubscribe_recipient,
        )
        .scheduler_event(
            Frequency::DailyMaintenance,
            email_campaign::STATUS_JOB,
            email_campaign::set_email_campaign_status,
        )
        .scheduler_event(
            Frequency::HourlyMaintenance,
            appointment::EXPIRE_JOB,
            appointment::handle_expired_unverified_appointments,
        )
        .scheduler_event(
            Frequency::DailyMaintenance,
            opportunity::AUTO_CLOSE_JOB,
            opportunity::auto_close_opportunity,
        )
        .scheduler_event(
            Frequency::DailyMaintenance,
            contract::CONTRACT_STATUS_JOB,
            contract::update_status_for_contracts,
        )
        .scheduler_event(
            Frequency::DailyMaintenance,
            jobs::OPEN_BY_EVENT_JOB,
            jobs::open_leads_opportunities_based_on_todays_event,
        ))
}

// Dipakai controller yang menyusul.
extern crate erp_setup as _;
