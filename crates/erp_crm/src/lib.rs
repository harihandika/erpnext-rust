//! Modul CRM. Manajemen pelanggan prospek: Lead, Opportunity, Prospect, Campaign, Email Campaign, Contract, Appointment, Competitor.
//!
//! Lapisan dependensi: 3.
//!
//! Struct 28 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

mod plain;

mod booking;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType modul ini dan controller yang sudah ada.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<AppointmentBookingSettings>()
        .controller::<Competitor>()
        .controller::<MarketSegment>()
        .controller::<OpportunityLostReason>()
        .controller::<OpportunityType>()
        .controller::<SalesStage>();
    Ok(reg)
}

// Dipakai controller yang menyusul.
extern crate erp_setup as _;
