//! Master pihak: Customer dan Supplier, plus default pihak (port accounts/party.py). Dipakai Selling, Buying, Accounts, dan Stock.
//!
//! Lapisan dependensi: 5.
//!
//! _Scaffold dibangkitkan `tools/gen_docs.py`; hapus baris ini untuk mengedit manual._
//!
//! DocType yang direncanakan di crate ini:
//! - Customer
//! - Supplier

// Dependensi yang direncanakan (lihat Cargo.toml); dihapus setelah crate ini memakai kodenya.
extern crate erp_accounts_core as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
extern crate frappe_core as _;
