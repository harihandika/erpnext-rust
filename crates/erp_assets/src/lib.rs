//! Modul Assets. Aset tetap: Asset, Asset Category, jadwal penyusutan, perpindahan, perbaikan, kapitalisasi, penyesuaian nilai, pemeliharaan aset, Location (pohon).
//!
//! Lapisan dependensi: 7.
//!
//! _Scaffold dibangkitkan `tools/gen_docs.py`; hapus baris ini untuk mengedit manual._
//!
//! DocType yang direncanakan di crate ini:
//! - Asset
//! - Asset Activity
//! - Asset Capitalization
//! - Asset Category
//! - Asset Depreciation Schedule
//! - Asset Maintenance
//! - Asset Maintenance Log
//! - Asset Maintenance Team
//! - Asset Movement
//! - Asset Repair
//! - Asset Shift Allocation
//! - Asset Shift Factor
//! - Asset Value Adjustment
//! - Location

// Dependensi yang direncanakan (lihat Cargo.toml); dihapus setelah crate ini memakai kodenya.
extern crate erp_accounts_core as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
extern crate erp_transactions as _;
extern crate frappe_core as _;
