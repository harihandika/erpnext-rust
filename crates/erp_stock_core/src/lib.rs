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
pub mod batch;
pub mod bundle;
pub mod closing;
pub mod controllers;
pub mod item;
pub mod item_series;
pub mod ledger;
pub mod masters;
pub mod putaway;
pub mod reposting;
pub mod settings;
pub mod utils;
pub mod valuation;

mod plain;

pub use doctypes::*;

use frappe_core::{Registry, Result};

/// Mendaftarkan DocType stok inti dan controllernya. DocType Setup dan akuntansi didaftarkan terpisah.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    reg.load_json(DOCTYPE_JSON)?
        .controller::<StockClosingBalance>()
        .controller::<StockClosingEntry>()
        .controller::<Batch>()
        .controller::<Bin>()
        .controller::<CustomsTariffNumber>()
        .controller::<Item>()
        .controller::<ItemAlternative>()
        .controller::<ItemAttribute>()
        .controller::<ItemLeadTime>()
        .controller::<ItemManufacturer>()
        .controller::<ItemPrice>()
        .controller::<Manufacturer>()
        .controller::<PriceList>()
        .controller::<PutawayRule>()
        .controller::<RepostItemValuation>()
        .controller::<QualityInspectionParameter>()
        .controller::<QualityInspectionParameterGroup>()
        .controller::<QualityInspectionTemplate>()
        .controller::<SerialAndBatchBundle>()
        .controller::<SerialNo>()
        .controller::<ShipmentParcelTemplate>()
        .controller::<StockEntryType>()
        .controller::<StockLedgerEntry>()
        .controller::<StockSettings>()
        .controller::<UomCategory>()
        .controller::<Warehouse>()
        .controller::<WarehouseType>();
    batch::register_jobs(reg);
    Ok(reg)
}
