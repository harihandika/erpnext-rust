//! Modul Manufacturing. Produksi: BOM, Work Order, Job Card, Production Plan, Routing, Operation, Workstation, BOM Creator, Blanket Order, Master Production Schedule, Sales Forecast, Plant Floor, Downtime Entry.
//!
//! Lapisan dependensi: 8.
//!
//! _Scaffold dibangkitkan `tools/gen_docs.py`; hapus baris ini untuk mengedit manual._
//!
//! DocType yang direncanakan di crate ini:
//! - BOM
//! - BOM Creator
//! - BOM Update Log
//! - BOM Update Tool
//! - Blanket Order
//! - Downtime Entry
//! - Job Card
//! - Manufacturing Settings
//! - Master Production Schedule
//! - Operation
//! - Plant Floor
//! - Production Plan
//! - Production Plan Schedule
//! - Routing
//! - Sales Forecast
//! - Work Order
//! - Workstation
//! - Workstation Operating Component
//! - Workstation Type

// Dependensi yang direncanakan (lihat Cargo.toml); dihapus setelah crate ini memakai kodenya.
extern crate erp_accounts_core as _;
extern crate erp_setup as _;
extern crate erp_stock as _;
extern crate erp_stock_core as _;
extern crate erp_transactions as _;
extern crate frappe_core as _;
