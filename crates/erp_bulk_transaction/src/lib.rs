//! Modul Bulk Transaction. Membuat dokumen secara massal dari list view (mis. banyak Sales Order -> Sales Invoice) dan mencatat hasilnya di log.
//!
//! Lapisan dependensi: 2.
//!
//! _Scaffold dibangkitkan `tools/gen_docs.py`; hapus baris ini untuk mengedit manual._
//!
//! DocType yang direncanakan di crate ini:
//! - Bulk Transaction Log
//! - Bulk Transaction Log Detail

// Dependensi yang direncanakan (lihat Cargo.toml); dihapus setelah crate ini memakai kodenya.
extern crate frappe_core as _;
