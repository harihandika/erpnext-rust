//! Modul Buying. Pembelian: Supplier, Request for Quotation, Supplier Quotation, Purchase Order, Supplier Scorecard, Buying Settings.
//!
//! Lapisan dependensi: 7.
//!
//! _Scaffold dibangkitkan `tools/gen_docs.py`; hapus baris ini untuk mengedit manual._
//!
//! DocType yang direncanakan di crate ini:
//! - Buying Settings
//! - Purchase Order
//! - Request for Quotation
//! - Supplier Quotation
//! - Supplier Scorecard
//! - Supplier Scorecard Criteria
//! - Supplier Scorecard Period
//! - Supplier Scorecard Standing
//! - Supplier Scorecard Variable

// Dependensi yang direncanakan (lihat Cargo.toml); dihapus setelah crate ini memakai kodenya.
extern crate erp_accounts_core as _;
extern crate erp_party as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
extern crate erp_transactions as _;
extern crate frappe_core as _;
