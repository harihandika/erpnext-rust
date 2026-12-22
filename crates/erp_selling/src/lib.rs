//! Modul Selling. Penjualan: Customer, Quotation, Sales Order, Product Bundle, Proforma Invoice, Installation Note, Selling Settings, dan laporan penjualan.
//!
//! Lapisan dependensi: 7.
//!
//! _Scaffold dibangkitkan `tools/gen_docs.py`; hapus baris ini untuk mengedit manual._
//!
//! DocType yang direncanakan di crate ini:
//! - Delivery Schedule Item
//! - Industry Type
//! - Installation Note
//! - Party Specific Item
//! - Product Bundle
//! - Proforma Invoice
//! - Quotation
//! - SMS Center
//! - Sales Order
//! - Sales Partner Type
//! - Selling Settings

// Dependensi yang direncanakan (lihat Cargo.toml); dihapus setelah crate ini memakai kodenya.
extern crate erp_accounts_core as _;
extern crate erp_crm as _;
extern crate erp_party as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
extern crate erp_transactions as _;
extern crate frappe_core as _;
