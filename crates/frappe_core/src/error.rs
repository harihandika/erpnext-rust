//! Konvensi error untuk semua crate.
//!
//! Varian mengikuti exception yang dipakai ERPNext di Frappe, supaya port kode Python bisa memetakan
//! `frappe.throw(...)` dan `raise frappe.XError` ke varian yang sama:
//!
//! | Python | Rust |
//! |---|---|
//! | `frappe.ValidationError` / `frappe.throw` | [`Error::Validation`] |
//! | `frappe.MandatoryError` | [`Error::Mandatory`] |
//! | `frappe.DoesNotExistError` | [`Error::NotFound`] |
//! | `frappe.DuplicateEntryError` | [`Error::Duplicate`] |
//! | `frappe.PermissionError` | [`Error::PermissionDenied`] |
//! | `frappe.AuthenticationError` | [`Error::Authentication`] |
//! | `frappe.TimestampMismatchError` | [`Error::Conflict`] |
//! | `frappe.QueryDeadlockError` | [`Error::Deadlock`] |
//! | `frappe.QueryTimeoutError` | [`Error::LockTimeout`] |
//!
//! Error khusus modul (mis. `StockOverReturnError`) memakai [`Error::Validation`] dengan `kind`.

use std::borrow::Cow;

/// Hasil operasi `frappe_core`.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Error umum. Pesan ditulis dalam bahasa Inggris seperti di Frappe, lalu diterjemahkan di lapisan UI.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Aturan bisnis dilanggar.
    #[error("{message}")]
    Validation {
        /// Nama jenis error untuk kode pemanggil, mis. `StockOverReturnError`.
        kind: Cow<'static, str>,
        /// Pesan untuk pengguna.
        message: String,
    },
    /// Field wajib kosong.
    #[error("{doctype}: mandatory fields required: {}", fields.join(", "))]
    Mandatory {
        /// DocType dokumen.
        doctype: String,
        /// Nama field yang kosong.
        fields: Vec<String>,
    },
    /// Dokumen tidak ditemukan.
    #[error("{doctype} {name} not found")]
    NotFound {
        /// DocType yang dicari.
        doctype: String,
        /// Nama dokumen yang dicari.
        name: String,
    },
    /// Nama atau nilai unik sudah dipakai.
    #[error("{doctype} {name} already exists")]
    Duplicate {
        /// DocType dokumen.
        doctype: String,
        /// Nama atau nilai yang bentrok.
        name: String,
    },
    /// Pengguna tidak punya izin.
    #[error("not permitted: {0}")]
    PermissionDenied(String),
    /// Login atau token API ditolak (HTTP 401).
    #[error("{0}")]
    Authentication(String),
    /// Dokumen diubah orang lain sejak dibaca.
    #[error("{doctype} {name} has been modified after you opened it")]
    Conflict {
        /// DocType dokumen.
        doctype: String,
        /// Nama dokumen.
        name: String,
    },
    /// Transaksi dibatalkan database karena deadlock atau konflik tulis serentak (PostgreSQL `40P01`/`40001`);
    /// aman diulang ([`Error::is_retryable`]).
    #[error("query deadlocked: {0}")]
    Deadlock(String),
    /// Menunggu lock terlalu lama atau query dibatalkan (PostgreSQL `55P03`/`57014`); aman diulang.
    #[error("query timed out: {0}")]
    LockTimeout(String),
    /// Kesalahan database (koneksi, SQL, tabel tidak ada).
    #[error("database error: {0}")]
    Database(String),
    /// Kesalahan metadata DocType.
    #[error(transparent)]
    Meta(#[from] frappe_meta::MetaError),
    /// Kesalahan JSON.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl Error {
    /// Setara `frappe.throw(message)`.
    pub fn validation(message: impl Into<String>) -> Error {
        Error::Validation {
            kind: Cow::Borrowed("ValidationError"),
            message: message.into(),
        }
    }

    /// Validasi dengan jenis error khusus, mis. `Error::validation_kind("StockOverReturnError", "...")`.
    pub fn validation_kind(kind: &'static str, message: impl Into<String>) -> Error {
        Error::Validation {
            kind: Cow::Borrowed(kind),
            message: message.into(),
        }
    }

    /// Setara `frappe.DoesNotExistError`.
    pub fn not_found(doctype: impl Into<String>, name: impl Into<String>) -> Error {
        Error::NotFound {
            doctype: doctype.into(),
            name: name.into(),
        }
    }

    /// `frappe.db.is_deadlocked(e) or frappe.db.is_timedout(e)`: transaksi boleh diulang dari awal.
    pub fn is_retryable(&self) -> bool {
        matches!(self, Error::Deadlock(_) | Error::LockTimeout(_))
    }

    /// Kode HTTP yang dipakai Frappe untuk error ini (`http_status_code` di `frappe/exceptions.py`).
    pub fn http_status(&self) -> u16 {
        match self {
            // `CSRFTokenError` dan turunannya (`InvalidAuthorizationToken`).
            Error::Validation { kind, .. }
                if matches!(&**kind, "CSRFTokenError" | "InvalidAuthorizationToken") =>
            {
                400
            }
            Error::Validation { .. } | Error::Mandatory { .. } | Error::Conflict { .. } => 417,
            Error::NotFound { .. } => 404,
            Error::Duplicate { .. } => 409,
            Error::PermissionDenied(_) => 403,
            Error::Authentication(_) => 401,
            Error::Deadlock(_)
            | Error::LockTimeout(_)
            | Error::Database(_)
            | Error::Meta(_)
            | Error::Json(_) => 500,
        }
    }

    /// Nama jenis error seperti nama exception di Frappe.
    pub fn kind(&self) -> &str {
        match self {
            Error::Validation { kind, .. } => kind,
            Error::Mandatory { .. } => "MandatoryError",
            Error::NotFound { .. } => "DoesNotExistError",
            Error::Duplicate { .. } => "DuplicateEntryError",
            Error::PermissionDenied(_) => "PermissionError",
            Error::Authentication(_) => "AuthenticationError",
            Error::Conflict { .. } => "TimestampMismatchError",
            Error::Deadlock(_) => "QueryDeadlockError",
            Error::LockTimeout(_) => "QueryTimeoutError",
            Error::Database(_) => "DatabaseError",
            Error::Meta(_) => "MetaError",
            Error::Json(_) => "JSONError",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_to_frappe_kinds_and_status() {
        let e = Error::validation_kind("StockOverReturnError", "Cannot return more than 5");
        assert_eq!(e.kind(), "StockOverReturnError");
        assert_eq!(e.http_status(), 417);
        assert_eq!(e.to_string(), "Cannot return more than 5");

        let e = Error::Mandatory {
            doctype: "Quality Goal".into(),
            fields: vec!["goal".into(), "frequency".into()],
        };
        assert_eq!(
            e.to_string(),
            "Quality Goal: mandatory fields required: goal, frequency"
        );

        assert_eq!(Error::not_found("Item", "X").http_status(), 404);
    }
}
