//! Master stok dan ledger (Item, Warehouse, Price List, Batch, Serial, Stock Ledger Entry, Bin, valuasi).
//!
//! Lapisan dependensi: 4. Rencana kerja: `docs/rencana-kerja/M03-stock.md`.
//!
//! Struct 40 DocType dibangkitkan dari JSON ERPNext di `doctypes/` oleh `build.rs` (STK-01-001).

/// Struct DocType hasil codegen.
pub mod doctypes {
    include!(concat!(env!("OUT_DIR"), "/doctypes.rs"));
}

pub mod balance;
pub mod controllers;
pub mod ledger;
pub mod masters;
pub mod settings;
pub mod valuation;

mod plain;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType stok inti dan controllernya. DocType Setup dan akuntansi didaftarkan terpisah.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<StockClosingBalance>()
        .controller::<Bin>()
        .controller::<CustomsTariffNumber>()
        .controller::<ItemAlternative>()
        .controller::<ItemAttribute>()
        .controller::<ItemLeadTime>()
        .controller::<ItemManufacturer>()
        .controller::<ItemPrice>()
        .controller::<Manufacturer>()
        .controller::<PriceList>()
        .controller::<QualityInspectionParameter>()
        .controller::<QualityInspectionParameterGroup>()
        .controller::<QualityInspectionTemplate>()
        .controller::<ShipmentParcelTemplate>()
        .controller::<StockEntryType>()
        .controller::<StockLedgerEntry>()
        .controller::<StockSettings>()
        .controller::<UomCategory>()
        .controller::<Warehouse>()
        .controller::<WarehouseType>();
    Ok(reg)
}
