//! Modul Setup. Fondasi semua modul: perusahaan (Company), karyawan dasar, struktur organisasi, dan master pengelompokan (Customer Group, Supplier Group, Item Group, Territory, Sales Person) yang berbentuk pohon. Juga UOM, Brand, Holiday List, kurs mata uang, aturan otorisasi, Email Digest, dan setup wizard.
//!
//! Lapisan dependensi: 2.
//!
//! _Scaffold dibangkitkan `tools/gen_docs.py`; hapus baris ini untuk mengedit manual._
//!
//! DocType yang direncanakan di crate ini:
//! - Authorization Control
//! - Authorization Rule
//! - Branch
//! - Brand
//! - Company
//! - Currency Exchange
//! - Customer Group
//! - Department
//! - Designation
//! - Driver
//! - Email Digest
//! - Employee
//! - Employee Group
//! - Global Defaults
//! - Holiday List
//! - Incoterm
//! - Item Group
//! - Party Type
//! - Quotation Lost Reason
//! - Sales Partner
//! - Sales Person
//! - Supplier Group
//! - Terms and Conditions
//! - Territory
//! - Transaction Deletion Record
//! - UOM
//! - UOM Conversion Factor
//! - Vehicle

// Dependensi yang direncanakan (lihat Cargo.toml); dihapus setelah crate ini memakai kodenya.
extern crate frappe_core as _;
