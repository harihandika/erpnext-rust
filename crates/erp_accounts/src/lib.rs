//! Dokumen akuntansi: Sales/Purchase Invoice, Payment Entry, Journal Entry, POS, bank, langganan, budget.
//!
//! Lapisan dependensi: 7.
//!
//! _Scaffold dibangkitkan `tools/gen_docs.py`; hapus baris ini untuk mengedit manual._
//!
//! DocType yang direncanakan di crate ini:
//! - Bank Clearance
//! - Bank Guarantee
//! - Bank Reconciliation Tool
//! - Bank Transaction
//! - Bisect Accounting Statements
//! - Budget
//! - Cashier Closing
//! - Chart of Accounts Importer
//! - Cost Center Allocation
//! - Currency Exchange Settings
//! - Dunning
//! - Exchange Rate Revaluation
//! - Invoice Discounting
//! - Journal Entry
//! - Ledger Health Monitor
//! - Opening Invoice Creation Tool
//! - POS Closing Entry
//! - POS Invoice
//! - POS Invoice Merge Log
//! - POS Opening Entry
//! - POS Settings
//! - Payment Entry
//! - Payment Order
//! - Payment Reconciliation
//! - Payment Request
//! - Pegged Currencies
//! - Period Closing Voucher
//! - Process Deferred Accounting
//! - Process Payment Reconciliation
//! - Process Period Closing Voucher
//! - Process Subscription
//! - Purchase Invoice
//! - Repost Accounting Ledger
//! - Repost Payment Ledger
//! - Sales Invoice
//! - Share Transfer
//! - Subscription Settings
//! - Unreconcile Payment

// Dependensi yang direncanakan (lihat Cargo.toml); dihapus setelah crate ini memakai kodenya.
extern crate erp_accounts_core as _;
extern crate erp_party as _;
extern crate erp_setup as _;
extern crate erp_stock_core as _;
extern crate erp_transactions as _;
extern crate frappe_core as _;
