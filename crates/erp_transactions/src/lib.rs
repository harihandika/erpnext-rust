//! Mesin transaksi bersama (port `erpnext/controllers`): pajak dan total, jadwal pembayaran, kurs, validasi
//! pihak, status updater, dan pemetaan dokumen.
//!
//! Lapisan dependensi: 6. Sudah diport: [`taxes_and_totals`] (TRX-04-007), [`status_updater`] (TRX-04-010),
//! bagian dasar [`accounts_controller`] (TRX-04-001) dengan [`payment_schedule`], [`exchange`], dan [`party`],
//! [`pricing_rule`] (TRX-04-023), GL persediaan [`stock_gl`], dan `set_missing_values` ([`set_missing`]).
//!
//! Controller bersama bekerja atas dokumen JSON ([`value`]) karena struct DocType transaksi ada di crate modul.

pub mod accounts_controller;
pub mod accounts_endpoints;
pub mod advances;
pub mod api;
pub mod apply;
pub mod budget_controller;
pub mod buying_controller;
pub mod exchange;
pub mod get_item_details;
pub mod item_close;
pub mod item_variant;
pub mod ledger_preview;
pub mod linked_company_permission;
pub mod mapper;
pub mod order_links;
pub mod party;
pub mod payment_schedule;
pub mod pricing_rule;
pub mod pricing_transaction;
pub mod print_settings;
pub mod promotional_scheme;
pub mod queries;
pub mod returns;
pub mod selling_controller;
pub mod set_missing;
pub mod status_updater;
pub mod stock_controller;
pub mod stock_gl;
pub mod subcontracting_controller;
pub mod subcontracting_inward_controller;
pub mod taxes_and_totals;
pub mod transaction_base;
pub mod trends;
pub mod uom;
pub mod value;
pub mod website_list_for_contact;

pub use accounts_controller::register;

// Dependensi yang direncanakan (lihat Cargo.toml); dihapus setelah crate ini memakai kodenya.
extern crate erp_party as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
