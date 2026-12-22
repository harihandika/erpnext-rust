//! Master akuntansi dan ledger (Account, Cost Center, Fiscal Year, GL Entry, Payment Ledger Entry, template pajak).
//!
//! Lapisan dependensi: 3. Rencana kerja: `docs/rencana-kerja/M02-accounts.md`.
//!
//! Struct 98 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs` (ACC-01-001).

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub mod controllers;
pub mod general_ledger;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType akuntansi inti dan controllernya. DocType Setup (Company, ...) didaftarkan terpisah
/// (`erp_setup::register`).
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<Account>()
        .controller::<AccountingPeriod>()
        .controller::<BankAccountSubtype>()
        .controller::<BankAccountType>()
        .controller::<CostCenter>()
        .controller::<FinanceBook>()
        .controller::<FiscalYear>()
        .controller::<ModeOfPayment>()
        .controller::<MonthlyDistribution>()
        .controller::<PartyLink>()
        .controller::<PaymentTerm>()
        .controller::<PaymentTermsTemplate>()
        .controller::<ShareType>()
        .controller::<TaxCategory>();
    Ok(reg)
}

// Dependensi yang direncanakan (lihat Cargo.toml).
extern crate erp_setup as _;
