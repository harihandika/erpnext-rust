//! Master akuntansi dan ledger (Account, Cost Center, Fiscal Year, GL Entry, Payment Ledger Entry, template pajak).
//!
//! Lapisan dependensi: 3.
//!
//! _Scaffold dibangkitkan `tools/gen_docs.py`; hapus baris ini untuk mengedit manual._
//!
//! DocType yang direncanakan di crate ini:
//! - Account
//! - Account Category
//! - Account Closing Balance
//! - Accounting Dimension
//! - Accounting Dimension Filter
//! - Accounting Period
//! - Accounts Settings
//! - Advance Payment Ledger Entry
//! - Bank
//! - Bank Account
//! - Bank Account Balance
//! - Bank Account Subtype
//! - Bank Account Type
//! - Bank Statement Import
//! - Bank Statement Import Log
//! - Bank Transaction Rule
//! - Bisect Nodes
//! - Cheque Print Template
//! - Cost Center
//! - Coupon Code
//! - Dunning Type
//! - Finance Book
//! - Financial Report Template
//! - Fiscal Year
//! - GL Entry
//! - Item Tax Template
//! - Journal Entry Template
//! - Ledger Health
//! - Ledger Merge
//! - Loyalty Point Entry
//! - Loyalty Program
//! - Mode of Payment
//! - Monthly Distribution
//! - POS Profile
//! - Party Link
//! - Payment Ledger Entry
//! - Payment Term
//! - Payment Terms Template
//! - Pricing Rule
//! - Process Payment Reconciliation Log
//! - Process Statement Of Accounts
//! - Promotional Scheme
//! - Purchase Taxes and Charges Template
//! - Sales Taxes and Charges Template
//! - Share Type
//! - Shareholder
//! - Shipping Rule
//! - Subscription
//! - Subscription Plan
//! - Tax Category
//! - Tax Rule
//! - Tax Withholding Category
//! - Tax Withholding Group

// Dependensi yang direncanakan (lihat Cargo.toml); dihapus setelah crate ini memakai kodenya.
extern crate erp_setup as _;
extern crate frappe_core as _;
