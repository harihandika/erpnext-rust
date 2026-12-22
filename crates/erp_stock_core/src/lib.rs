//! Master stok dan ledger (Item, Warehouse, Price List, Batch, Serial, Stock Ledger Entry, Bin, valuasi).
//!
//! Lapisan dependensi: 4.
//!
//! _Scaffold dibangkitkan `tools/gen_docs.py`; hapus baris ini untuk mengedit manual._
//!
//! DocType yang direncanakan di crate ini:
//! - Batch
//! - Bin
//! - Customs Tariff Number
//! - Inventory Dimension
//! - Item
//! - Item Alternative
//! - Item Attribute
//! - Item Lead Time
//! - Item Manufacturer
//! - Item Price
//! - Manufacturer
//! - Price List
//! - Putaway Rule
//! - Quality Inspection Parameter
//! - Quality Inspection Parameter Group
//! - Quality Inspection Template
//! - Repost Item Valuation
//! - Serial No
//! - Serial and Batch Bundle
//! - Shipment Parcel Template
//! - Stock Closing Balance
//! - Stock Closing Entry
//! - Stock Entry Type
//! - Stock Ledger Entry
//! - Stock Settings
//! - UOM Category
//! - Warehouse
//! - Warehouse Type

// Dependensi yang direncanakan (lihat Cargo.toml); dihapus setelah crate ini memakai kodenya.
extern crate erp_accounts_core as _;
extern crate erp_setup as _;
extern crate frappe_core as _;
