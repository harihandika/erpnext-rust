//! Modul Regional. Aturan khusus negara: UAE VAT, South Africa VAT, impor faktur supplier (Italia), Lower Deduction Certificate (India), dan regional_overrides.
//!
//! Lapisan dependensi: 8.
//!
//! _Scaffold dibangkitkan `tools/gen_docs.py`; hapus baris ini untuk mengedit manual._
//!
//! DocType yang direncanakan di crate ini:
//! - Import Supplier Invoice
//! - Lower Deduction Certificate
//! - South Africa VAT Settings
//! - UAE VAT Settings

// Dependensi yang direncanakan (lihat Cargo.toml); dihapus setelah crate ini memakai kodenya.
extern crate erp_accounts as _;
extern crate erp_accounts_core as _;
extern crate erp_transactions as _;
extern crate frappe_core as _;
