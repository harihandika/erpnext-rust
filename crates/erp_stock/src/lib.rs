//! Dokumen stok: Material Request, Purchase Receipt, Delivery Note, Stock Entry, Stock Reconciliation, Pick List.
//!
//! Lapisan dependensi: 7.
//!
//! _Scaffold dibangkitkan `tools/gen_docs.py`; hapus baris ini untuk mengedit manual._
//!
//! DocType yang direncanakan di crate ini:
//! - Delivery Note
//! - Delivery Settings
//! - Delivery Trip
//! - Item Standard Cost
//! - Item Variant Settings
//! - Landed Cost Voucher
//! - Material Request
//! - Packing Slip
//! - Pick List
//! - Purchase Receipt
//! - Quality Inspection
//! - Quick Stock Balance
//! - Shipment
//! - Stock Entry
//! - Stock Reconciliation
//! - Stock Reposting Settings
//! - Stock Reservation Entry

// Dependensi yang direncanakan (lihat Cargo.toml); dihapus setelah crate ini memakai kodenya.
extern crate erp_accounts_core as _;
extern crate erp_party as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
extern crate erp_transactions as _;
extern crate frappe_core as _;
