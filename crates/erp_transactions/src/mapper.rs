//! Bantuan pemetaan dokumen bersama (`erpnext/controllers/mapper.py`).

use std::collections::BTreeMap;

use frappe_core::meta::serde_json::{self, Value};

use crate::value::{float, rows, set};

/// `get_qty_already_mapped`: qty per baris sumber yang sudah ada di dokumen tujuan yang belum disimpan
/// ("Get Items From"). `target_doc` boleh objek atau teks JSON; baris tanpa qty tetap masuk peta.
pub fn get_qty_already_mapped(target_doc: &Value, ref_field: &str, qty_field: &str) -> BTreeMap<String, f64> {
    let parsed = match target_doc {
        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
        other => other.clone(),
    };
    let mut out = BTreeMap::new();
    for row in rows(&parsed, "items") {
        if let Some(source) = set(row, ref_field) {
            *out.entry(source.to_string()).or_insert(0.0) += float(row, qty_field);
        }
    }
    out
}
