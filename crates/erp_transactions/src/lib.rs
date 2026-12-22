//! Mesin transaksi bersama (port erpnext/controllers): pajak dan total, pricing rule, retur, status updater, pemetaan dokumen.
//!
//! Lapisan dependensi: 6.
//!
//! _Scaffold dibangkitkan `tools/gen_docs.py`; hapus baris ini untuk mengedit manual._

// Dependensi yang direncanakan (lihat Cargo.toml); dihapus setelah crate ini memakai kodenya.
extern crate erp_accounts_core as _;
extern crate erp_party as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
extern crate frappe_core as _;
