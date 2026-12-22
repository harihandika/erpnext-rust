//! Modul Setup (port `erpnext/setup`): perusahaan, karyawan, struktur organisasi, dan master pengelompokan
//! berbentuk pohon; juga UOM, Brand, Holiday List, kurs, aturan otorisasi, dan setup wizard.
//!
//! Lapisan dependensi: 2. Rencana kerja: `docs/rencana-kerja/M01-setup.md`.
//!
//! - Struct DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs` (SET-01-001).

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub use doctypes::*;

pub mod controllers;

/// Child table milik modul lain yang dipakai master Setup (modulnya belum diport).
pub const CHILD_DOCTYPE_JSON: &[&str] = &[
    include_str!("../child_doctypes/item_default.json"),
    include_str!("../child_doctypes/item_tax.json"),
    include_str!("../child_doctypes/party_account.json"),
    include_str!("../child_doctypes/customer_credit_limit.json"),
];

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType Setup dan controller master data (SET-02). Company, Employee, Email Digest, Global
/// Defaults, Authorization Control, dan Transaction Deletion Record belum punya controller.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(CHILD_DOCTYPE_JSON)?
        .load_json(DOCTYPE_JSON)?
        .controller::<AuthorizationRule>()
        .controller::<Branch>()
        .controller::<Brand>()
        .controller::<CurrencyExchange>()
        .controller::<CustomerGroup>()
        .controller::<Department>()
        .controller::<Designation>()
        .controller::<Driver>()
        .controller::<EmployeeGroup>()
        .controller::<HolidayList>()
        .controller::<Incoterm>()
        .controller::<ItemGroup>()
        .controller::<PartyType>()
        .controller::<QuotationLostReason>()
        .controller::<SalesPartner>()
        .controller::<SalesPerson>()
        .controller::<SupplierGroup>()
        .controller::<TermsAndConditions>()
        .controller::<Territory>()
        .controller::<Uom>()
        .controller::<UomConversionFactor>()
        .controller::<Vehicle>();
    Ok(reg)
}
