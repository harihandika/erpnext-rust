//! Master akuntansi dan ledger (Account, Cost Center, Fiscal Year, GL Entry, Payment Ledger Entry, template pajak).
//!
//! Lapisan dependensi: 3. Rencana kerja: `docs/rencana-kerja/M02-accounts.md`.
//!
//! Struct 98 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs` (ACC-01-001).

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub mod chart;
mod chart_api;
pub mod controllers;
pub mod general_ledger;
pub mod masters;
mod selling_masters;
pub mod settings;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Child table baris pajak (modul transaksi belum diport) yang dipakai template pajak.
pub const CHILD_DOCTYPE_JSON: &[&str] = &[
    include_str!("../child_doctypes/sales_taxes_and_charges.json"),
    include_str!("../child_doctypes/purchase_taxes_and_charges.json"),
];

/// Mendaftarkan DocType akuntansi inti dan controllernya. DocType Setup (Company, ...) didaftarkan terpisah
/// (`erp_setup::register`).
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(CHILD_DOCTYPE_JSON)?
        .load_json(DOCTYPE_JSON)?
        .controller::<Account>()
        .controller::<AccountClosingBalance>()
        .controller::<AccountsSettings>()
        .controller::<AccountCategory>()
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
        .controller::<PosProfile>()
        .controller::<PricingRule>()
        .controller::<ShareType>()
        .controller::<TaxCategory>()
        .controller::<BankAccount>()
        .controller::<BankAccountBalance>()
        .controller::<CouponCode>()
        .controller::<DunningType>()
        .controller::<ItemTaxTemplate>()
        .controller::<JournalEntryTemplate>()
        .controller::<PurchaseTaxesAndChargesTemplate>()
        .controller::<SalesTaxesAndChargesTemplate>()
        .controller::<Shareholder>()
        .controller::<ShippingRule>()
        .controller::<SubscriptionPlan>()
        .controller::<TaxRule>()
        .controller::<AccountingDimensionFilter>()
        .controller::<Bank>()
        .controller::<BankTransactionRule>()
        .controller::<BisectNodes>()
        .controller::<LedgerHealth>()
        .controller::<LoyaltyPointEntry>()
        .controller::<LoyaltyProgram>()
        .controller::<ProcessPaymentReconciliationLog>()
        .controller::<TaxWithholdingCategory>()
        .controller::<TaxWithholdingGroup>();
    controllers::register_methods(reg);
    chart_api::register(reg);
    Ok(reg)
}

// Dependensi yang direncanakan (lihat Cargo.toml).
extern crate erp_setup as _;
