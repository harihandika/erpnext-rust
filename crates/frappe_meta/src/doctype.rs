//! Model JSON DocType Frappe (FRM-02-001).
//!
//! Struct di sini membaca file `<modul>/doctype/<nama>/<nama>.json`. Kunci yang belum dimodelkan
//! disimpan di `extra`, sehingga tidak ada informasi yang hilang saat dibaca lalu ditulis ulang.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::MetaError;
use crate::fieldtype::FieldType;
use crate::value::{bool_int, int, opt_string};

/// Definisi satu DocType.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocType {
    /// Nama DocType, mis. `Sales Invoice`.
    pub name: String,
    /// Modul pemilik, mis. `Accounts`.
    #[serde(default)]
    pub module: String,
    /// Child table (baris di dalam dokumen lain).
    #[serde(default, with = "bool_int")]
    pub istable: bool,
    /// Single DocType (settings), hanya satu record.
    #[serde(default, with = "bool_int")]
    pub issingle: bool,
    /// DocType pohon (nested set `lft`/`rgt`).
    #[serde(default, with = "bool_int")]
    pub is_tree: bool,
    /// Bisa di-submit (Draft -> Submitted -> Cancelled).
    #[serde(default, with = "bool_int")]
    pub is_submittable: bool,
    /// Virtual DocType, tanpa tabel database.
    #[serde(default, with = "bool_int")]
    pub is_virtual: bool,
    /// Riwayat perubahan dicatat (Version).
    #[serde(default, with = "bool_int")]
    pub track_changes: bool,
    /// Aturan penamaan, mis. `naming_series:`, `field:item_code`, `hash`, `Prompt`, atau format.
    #[serde(default, with = "opt_string")]
    pub autoname: Option<String>,
    /// Label aturan penamaan di UI, mis. `By "Naming Series" field`.
    #[serde(default, with = "opt_string")]
    pub naming_rule: Option<String>,
    /// Field yang dipakai sebagai judul dokumen.
    #[serde(default, with = "opt_string")]
    pub title_field: Option<String>,
    /// Field tambahan untuk pencarian Link, dipisah koma.
    #[serde(default, with = "opt_string")]
    pub search_fields: Option<String>,
    /// Field urutan default list view.
    #[serde(default, with = "opt_string")]
    pub sort_field: Option<String>,
    /// `ASC` atau `DESC`.
    #[serde(default, with = "opt_string")]
    pub sort_order: Option<String>,
    /// Field induk untuk DocType pohon.
    #[serde(default, with = "opt_string")]
    pub nsm_parent_field: Option<String>,
    /// Semua field, termasuk field tata letak.
    #[serde(default)]
    pub fields: Vec<DocField>,
    /// Permission per role.
    #[serde(default)]
    pub permissions: Vec<DocPerm>,
    /// Kunci JSON lain yang belum dimodelkan.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Satu field DocType.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocField {
    /// Nama kolom, mis. `customer`.
    #[serde(default)]
    pub fieldname: String,
    /// Tipe field.
    pub fieldtype: FieldType,
    /// Label di form.
    #[serde(default, with = "opt_string")]
    pub label: Option<String>,
    /// Arti tergantung tipe: DocType tujuan (Link/Table), pilihan per baris (Select), field mata uang (Currency).
    #[serde(default, with = "opt_string")]
    pub options: Option<String>,
    /// Wajib diisi.
    #[serde(default, with = "bool_int")]
    pub reqd: bool,
    /// Nilai harus unik.
    #[serde(default, with = "bool_int")]
    pub unique: bool,
    /// Hanya baca.
    #[serde(default, with = "bool_int")]
    pub read_only: bool,
    /// Disembunyikan di form.
    #[serde(default, with = "bool_int")]
    pub hidden: bool,
    /// Boleh diubah setelah submit.
    #[serde(default, with = "bool_int")]
    pub allow_on_submit: bool,
    /// Tidak disalin saat dokumen diduplikasi atau di-amend.
    #[serde(default, with = "bool_int")]
    pub no_copy: bool,
    /// Tidak boleh diubah setelah dokumen dibuat.
    #[serde(default, with = "bool_int")]
    pub set_only_once: bool,
    /// Tidak boleh negatif.
    #[serde(default, with = "bool_int")]
    pub non_negative: bool,
    /// Tampil di list view.
    #[serde(default, with = "bool_int")]
    pub in_list_view: bool,
    /// Filter standar di list view.
    #[serde(default, with = "bool_int")]
    pub in_standard_filter: bool,
    /// Kolom diberi index database.
    #[serde(default, with = "bool_int")]
    pub search_index: bool,
    /// Abaikan User Permission saat memvalidasi Link.
    #[serde(default, with = "bool_int")]
    pub ignore_user_permissions: bool,
    /// Tidak dicetak.
    #[serde(default, with = "bool_int")]
    pub print_hide: bool,
    /// Level permission field (0 = standar).
    #[serde(default, with = "int")]
    pub permlevel: i64,
    /// Panjang kolom varchar (0 = default).
    #[serde(default, with = "int")]
    pub length: i64,
    /// Presisi desimal; kosong berarti presisi sistem.
    #[serde(default, with = "opt_string")]
    pub precision: Option<String>,
    /// Nilai default (bisa ekspresi seperti `Today`).
    #[serde(default, with = "opt_string")]
    pub default: Option<String>,
    /// Ambil nilai dari dokumen Link, mis. `customer.customer_name`.
    #[serde(default, with = "opt_string")]
    pub fetch_from: Option<String>,
    /// Hanya ambil `fetch_from` bila field masih kosong.
    #[serde(default, with = "bool_int")]
    pub fetch_if_empty: bool,
    /// Ekspresi kapan field tampil.
    #[serde(default, with = "opt_string")]
    pub depends_on: Option<String>,
    /// Ekspresi kapan field wajib.
    #[serde(default, with = "opt_string")]
    pub mandatory_depends_on: Option<String>,
    /// Ekspresi kapan field hanya baca.
    #[serde(default, with = "opt_string")]
    pub read_only_depends_on: Option<String>,
    /// Deskripsi bantuan di bawah field.
    #[serde(default, with = "opt_string")]
    pub description: Option<String>,
    /// Kunci JSON lain yang belum dimodelkan.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Permission satu role pada satu level.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocPerm {
    /// Nama role.
    #[serde(default)]
    pub role: String,
    /// Level permission.
    #[serde(default, with = "int")]
    pub permlevel: i64,
    /// Hanya untuk dokumen milik pengguna sendiri.
    #[serde(default, with = "bool_int")]
    pub if_owner: bool,
    #[allow(missing_docs)]
    #[serde(default, with = "bool_int")]
    pub select: bool,
    #[allow(missing_docs)]
    #[serde(default, with = "bool_int")]
    pub read: bool,
    #[allow(missing_docs)]
    #[serde(default, with = "bool_int")]
    pub write: bool,
    #[allow(missing_docs)]
    #[serde(default, with = "bool_int")]
    pub create: bool,
    #[allow(missing_docs)]
    #[serde(default, with = "bool_int")]
    pub delete: bool,
    #[allow(missing_docs)]
    #[serde(default, with = "bool_int")]
    pub submit: bool,
    #[allow(missing_docs)]
    #[serde(default, with = "bool_int")]
    pub cancel: bool,
    #[allow(missing_docs)]
    #[serde(default, with = "bool_int")]
    pub amend: bool,
    #[allow(missing_docs)]
    #[serde(default, with = "bool_int")]
    pub report: bool,
    #[allow(missing_docs)]
    #[serde(default, with = "bool_int")]
    pub export: bool,
    #[allow(missing_docs)]
    #[serde(default, with = "bool_int")]
    pub import: bool,
    #[allow(missing_docs)]
    #[serde(default, with = "bool_int")]
    pub print: bool,
    #[allow(missing_docs)]
    #[serde(default, with = "bool_int")]
    pub email: bool,
    #[allow(missing_docs)]
    #[serde(default, with = "bool_int")]
    pub share: bool,
    /// Kunci JSON lain yang belum dimodelkan.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl DocField {
    /// Field virtual (`is_virtual`): nilainya dihitung, tidak punya kolom database.
    pub fn is_virtual(&self) -> bool {
        self.extra
            .get("is_virtual")
            .is_some_and(|v| v.as_i64() == Some(1) || v.as_bool() == Some(true) || v.as_str() == Some("1"))
    }

    /// Label untuk pesan error; nama field bila label kosong.
    pub fn title(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.fieldname)
    }
}

impl DocType {
    /// Membaca DocType dari teks JSON.
    pub fn from_json(text: &str) -> Result<DocType, MetaError> {
        let dt: DocType = serde_json::from_str(text)?;
        if dt.name.trim().is_empty() {
            return Err(MetaError::Invalid("DocType tanpa nama".into()));
        }
        Ok(dt)
    }

    /// Membaca DocType dari file JSON.
    pub fn from_path(path: &Path) -> Result<DocType, MetaError> {
        let text = std::fs::read_to_string(path).map_err(|e| MetaError::Io(path.display().to_string(), e))?;
        DocType::from_json(&text).map_err(|e| MetaError::InFile(path.display().to_string(), Box::new(e)))
    }

    /// Field yang menyimpan nilai di kolom tabel ini (tanpa tata letak dan tanpa child table).
    pub fn value_fields(&self) -> impl Iterator<Item = &DocField> {
        self.fields.iter().filter(|f| f.fieldtype.stores_value())
    }

    /// Field `Table`/`Table MultiSelect` beserta nama DocType anaknya.
    pub fn table_fields(&self) -> impl Iterator<Item = (&DocField, &str)> {
        self.fields
            .iter()
            .filter(|f| f.fieldtype.is_table())
            .filter_map(|f| f.options.as_deref().map(|o| (f, o)))
    }

    /// Field `Link` beserta DocType tujuannya.
    pub fn link_fields(&self) -> impl Iterator<Item = (&DocField, &str)> {
        self.fields
            .iter()
            .filter(|f| f.fieldtype == FieldType::Link)
            .filter_map(|f| f.options.as_deref().map(|o| (f, o)))
    }

    /// Mencari field berdasarkan nama.
    pub fn field(&self, fieldname: &str) -> Option<&DocField> {
        self.fields.iter().find(|f| f.fieldname == fieldname)
    }
}

/// Membaca semua DocType JSON di bawah sebuah folder (rekursif).
///
/// Hanya file `<folder>/<folder>.json` yang berisi `"doctype": "DocType"` yang dibaca, sama seperti
/// cara Frappe menemukan DocType di sebuah app. Hasil diurutkan berdasarkan nama.
pub fn load_dir(root: &Path) -> Result<Vec<DocType>, MetaError> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|e| MetaError::Io(dir.display().to_string(), e))?;
        for entry in entries {
            let entry = entry.map_err(|e| MetaError::Io(dir.display().to_string(), e))?;
            let path = entry.path();
            if path.is_dir() {
                let skip = path
                    .file_name()
                    .is_some_and(|n| n == "node_modules" || n == "__pycache__");
                if !skip {
                    stack.push(path);
                }
                continue;
            }
            let is_own_json = path.extension().is_some_and(|e| e == "json")
                && path.file_stem() == dir.file_name()
                && dir
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|p| p == "doctype");
            if !is_own_json {
                continue;
            }
            let text =
                std::fs::read_to_string(&path).map_err(|e| MetaError::Io(path.display().to_string(), e))?;
            let head: Value = serde_json::from_str(&text)
                .map_err(|e| MetaError::InFile(path.display().to_string(), Box::new(e.into())))?;
            if head.get("doctype").and_then(Value::as_str) != Some("DocType") {
                continue;
            }
            out.push(
                DocType::from_json(&text)
                    .map_err(|e| MetaError::InFile(path.display().to_string(), Box::new(e)))?,
            );
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "doctype": "DocType", "name": "Quality Goal", "module": "Quality Management",
        "autoname": "field:goal", "is_tree": 0, "istable": "0", "track_changes": 1,
        "fields": [
            {"fieldname": "goal", "fieldtype": "Data", "label": "Goal", "reqd": 1, "unique": 1},
            {"fieldname": "section", "fieldtype": "Section Break"},
            {"fieldname": "frequency", "fieldtype": "Select", "options": "None\nDaily\nWeekly", "default": "None"},
            {"fieldname": "objectives", "fieldtype": "Table", "options": "Quality Goal Objective"},
            {"fieldname": "weight", "fieldtype": "Float", "precision": "2", "permlevel": "1", "custom_key": true}
        ],
        "permissions": [{"role": "Quality Manager", "read": 1, "write": 1, "create": 1}],
        "engine": "InnoDB"
    }"#;

    #[test]
    fn parses_doctype_and_keeps_unknown_keys() {
        let dt = DocType::from_json(SAMPLE).expect("sample parses");
        assert_eq!(dt.name, "Quality Goal");
        assert!(dt.track_changes && !dt.istable);
        assert_eq!(dt.autoname.as_deref(), Some("field:goal"));
        assert_eq!(dt.extra.get("engine").and_then(Value::as_str), Some("InnoDB"));
        assert_eq!(dt.value_fields().count(), 3);
        assert_eq!(
            dt.table_fields().map(|(_, c)| c).collect::<Vec<_>>(),
            ["Quality Goal Objective"]
        );
        let weight = dt.field("weight").expect("weight field");
        assert_eq!(weight.permlevel, 1);
        assert_eq!(weight.precision.as_deref(), Some("2"));
        assert!(weight.extra.contains_key("custom_key"));
        assert!(dt.permissions[0].read && dt.permissions[0].create && !dt.permissions[0].delete);
    }

    #[test]
    fn rejects_doctype_without_name() {
        assert!(DocType::from_json(r#"{"doctype": "DocType", "name": " "}"#).is_err());
    }
}
