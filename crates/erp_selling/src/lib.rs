//! Modul Selling. Penjualan: Customer, Quotation, Sales Order, Product Bundle, Proforma Invoice, Installation Note, Selling Settings, dan laporan penjualan.
//!
//! Lapisan dependensi: 7.
//!
//! Struct 17 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs`.

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub mod mappers;

pub mod sales_order;

mod plain;

mod settings;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType modul ini dan controllernya. DocType Setup, akuntansi, dan stok didaftarkan terpisah.
/// Mapper Sales Order hanya didaftarkan bila Delivery Note / Sales Invoice sudah didaftarkan lebih dulu.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<PartySpecificItem>()
        .controller::<SellingSettings>()
        .controller::<DeliveryScheduleItem>()
        .controller::<IndustryType>()
        .controller::<SalesPartnerType>()
        .controller::<SalesOrder>();
    mappers::register(reg);
    Ok(reg)
}

// Dipakai controller yang menyusul.
extern crate erp_accounts_core as _;
extern crate erp_crm as _;
extern crate erp_party as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
