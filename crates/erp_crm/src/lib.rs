//! Modul CRM. Manajemen pelanggan prospek: Lead, Opportunity, Prospect, Campaign, Email Campaign, Contract, Appointment, Competitor.
//!
//! Lapisan dependensi: 3.
//!
//! Struct 28 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

// Dipakai controller yang menyusul.
extern crate erp_setup as _;
extern crate frappe_core as _;
