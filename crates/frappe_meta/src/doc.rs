//! Bagian standar setiap dokumen dan informasi DocType untuk struct hasil codegen.

use chrono::NaiveDateTime;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::value::{int, opt_datetime, opt_string};

/// Status dokumen (`docstatus`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum DocStatus {
    /// 0: masih bisa diubah.
    #[default]
    Draft,
    /// 1: sudah di-submit, hanya field `allow_on_submit` yang boleh diubah.
    Submitted,
    /// 2: dibatalkan.
    Cancelled,
}

impl DocStatus {
    /// Nilai angka di database.
    pub fn as_i64(self) -> i64 {
        match self {
            DocStatus::Draft => 0,
            DocStatus::Submitted => 1,
            DocStatus::Cancelled => 2,
        }
    }

    /// Dari nilai angka di database.
    pub fn from_i64(n: i64) -> Option<DocStatus> {
        match n {
            0 => Some(DocStatus::Draft),
            1 => Some(DocStatus::Submitted),
            2 => Some(DocStatus::Cancelled),
            _ => None,
        }
    }
}

impl Serialize for DocStatus {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for DocStatus {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let n = int::deserialize(d)?;
        DocStatus::from_i64(n).ok_or_else(|| serde::de::Error::custom(format!("docstatus tidak valid: {n}")))
    }
}

/// Kolom standar setiap DocType (`default_fields` di Frappe).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DocBase {
    /// Primary key dokumen.
    #[serde(default)]
    pub name: String,
    /// Pengguna pembuat.
    #[serde(default, with = "opt_string")]
    pub owner: Option<String>,
    /// Waktu dibuat.
    #[serde(default, with = "opt_datetime")]
    pub creation: Option<NaiveDateTime>,
    /// Waktu terakhir diubah.
    #[serde(default, with = "opt_datetime")]
    pub modified: Option<NaiveDateTime>,
    /// Pengguna yang terakhir mengubah.
    #[serde(default, with = "opt_string")]
    pub modified_by: Option<String>,
    /// Status dokumen.
    #[serde(default)]
    pub docstatus: DocStatus,
    /// Urutan baris (dipakai child table).
    #[serde(default, with = "int")]
    pub idx: i64,
}

/// Kolom tambahan child table (`child_table_fields` di Frappe).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChildBase {
    /// Nama dokumen induk.
    #[serde(default, with = "opt_string")]
    pub parent: Option<String>,
    /// Nama field Table di induk.
    #[serde(default, with = "opt_string")]
    pub parentfield: Option<String>,
    /// DocType induk.
    #[serde(default, with = "opt_string")]
    pub parenttype: Option<String>,
}

/// Informasi statis DocType yang diimplementasikan oleh setiap struct hasil codegen.
pub trait DocTypeInfo {
    /// Nama DocType, mis. `Quality Goal`.
    const DOCTYPE: &'static str;
    /// Modul pemilik.
    const MODULE: &'static str;
    /// Child table.
    const IS_CHILD: bool;
    /// Single DocType.
    const IS_SINGLE: bool;
    /// Bisa di-submit.
    const IS_SUBMITTABLE: bool;
    /// DocType pohon.
    const IS_TREE: bool;
    /// Nama tabel database (`tab<DocType>`).
    fn table_name() -> String {
        format!("tab{}", Self::DOCTYPE)
    }
    /// Kolom standar dokumen.
    fn base(&self) -> &DocBase;
    /// Kolom standar dokumen, bisa diubah.
    fn base_mut(&mut self) -> &mut DocBase;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docstatus_round_trips_as_number() {
        let base: DocBase =
            serde_json::from_str(r#"{"name": "QG-1", "docstatus": "1", "idx": 2}"#).expect("parse");
        assert_eq!(base.docstatus, DocStatus::Submitted);
        assert_eq!(serde_json::to_value(base.docstatus).expect("ser"), 1);
        assert!(serde_json::from_str::<DocBase>(r#"{"docstatus": 5}"#).is_err());
    }
}
