//! Mesin transaksi bersama (port `erpnext/controllers`): pajak dan total, pricing rule, retur, status updater,
//! pemetaan dokumen.
//!
//! Lapisan dependensi: 6. Sudah diport: [`taxes_and_totals`] (TRX-04-007).

pub mod apply;
pub mod order_links;
pub mod status_updater;
pub mod taxes_and_totals;
pub mod uom;

// Dependensi yang direncanakan (lihat Cargo.toml); dihapus setelah crate ini memakai kodenya.
extern crate erp_accounts_core as _;
extern crate erp_party as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
