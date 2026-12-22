//! Metadata DocType Frappe untuk rewrite ERPNext.
//!
//! - [`doctype`]: membaca JSON DocType (FRM-02-001).
//! - [`fieldtype`]: tipe field dan klasifikasinya (FRM-02-003).
//! - [`value`]: serde helper untuk nilai gaya Frappe (0/1, tanggal `YYYY-MM-DD HH:MM:SS`, desimal tanpa `f64`).
//! - [`doc`]: kolom standar dokumen, `docstatus`, dan trait [`DocTypeInfo`].
//! - [`codegen`]: membangkitkan struct Rust dari DocType (FRM-02-002).
//!
//! Crate ini sengaja ringan supaya bisa dipakai sebagai build-dependency.

pub mod codegen;
pub mod doc;
pub mod doctype;
pub mod fieldtype;
pub mod value;

pub use doc::{ChildBase, DocBase, DocStatus, DocTypeInfo};
pub use doctype::{DocField, DocPerm, DocType, load_dir};
pub use fieldtype::FieldType;

// Dipakai oleh kode hasil codegen, sehingga crate ERP cukup bergantung pada `frappe_meta`.
pub use chrono;
pub use rust_decimal;
pub use serde;
pub use serde_json;

/// Kesalahan saat membaca metadata.
#[derive(Debug, thiserror::Error)]
pub enum MetaError {
    /// File atau folder tidak bisa dibaca.
    #[error("tidak bisa membaca {0}: {1}")]
    Io(String, #[source] std::io::Error),
    /// JSON tidak valid atau tidak cocok dengan model.
    #[error("JSON DocType tidak valid: {0}")]
    Json(#[from] serde_json::Error),
    /// Isi DocType tidak memenuhi aturan dasar.
    #[error("DocType tidak valid: {0}")]
    Invalid(String),
    /// Kesalahan di file tertentu.
    #[error("{0}: {1}")]
    InFile(String, #[source] Box<MetaError>),
}
