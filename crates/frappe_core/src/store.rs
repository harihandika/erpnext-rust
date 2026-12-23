//! Lapisan penyimpanan (ADR-001): satu-satunya jalan kode modul ke database.
//!
//! [`Store`] bekerja dengan baris generik ([`Row`]) per DocType. Implementasi SQL untuk database ERPNext
//! (FRM-03-001) memetakan DocType ke tabel `tab<DocType>`, dan Single DocType ke `tabSingles` lewat
//! [`Store::singles`]/[`Store::set_singles`] (FRM-03-004, dipakai [`crate::single`]). Kode modul tidak pernah menulis
//! SQL ke tabel itu secara langsung, sehingga skema bisa diganti nanti tanpa mengubah modul. Password terenkripsi
//! (`__Auth`) lewat [`Store::encrypted_password`]/[`Store::set_encrypted_password`], dipakai [`crate::auth`].
//! [`MemoryStore`] dipakai untuk tes.

use std::collections::BTreeMap;

use frappe_meta::serde_json::{Map, Value};

use crate::query::{self, StoreQuery};
use crate::{Error, Result};

/// Satu baris dokumen: nama kolom -> nilai dalam format API Frappe.
pub type Row = Map<String, Value>;

/// Satu baris `tabSessions`; `sid` sudah di-hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRow {
    /// SHA-256 heksadesimal dari `sid`.
    pub sid: String,
    /// Pengguna.
    pub user: String,
    /// `sessiondata` (JSON).
    pub data: String,
    /// `lastupdate`, `YYYY-MM-DD HH:MM:SS.ffffff`.
    pub lastupdate: String,
}

/// Filter kesamaan sederhana: semua pasangan `(kolom, nilai)` harus cocok.
pub type Filters<'a> = &'a [(&'a str, Value)];

/// Operasi database yang dipakai pipeline dokumen. Bersifat sinkron; lapisan HTTP memanggilnya lewat
/// `spawn_blocking` (lihat `docs/keputusan/ADR-002-pipeline-sinkron.md`), jadi store harus bisa dipindah antar thread.
pub trait Store: Send {
    /// Mulai transaksi.
    fn begin(&mut self) -> Result<()>;
    /// Simpan transaksi.
    fn commit(&mut self) -> Result<()>;
    /// Batalkan transaksi.
    fn rollback(&mut self) -> Result<()>;
    /// Baris yang cocok dengan semua filter, urut `idx` lalu `name`.
    fn find(&mut self, doctype: &str, filters: Filters<'_>) -> Result<Vec<Row>>;
    /// Seperti [`Store::find`] dan mengunci baris sampai transaksi selesai (`select ... for update`, FRM-03-006).
    /// Bawaan: tanpa kunci (store di memori hanya dipakai satu thread).
    fn find_for_update(&mut self, doctype: &str, filters: Filters<'_>) -> Result<Vec<Row>> {
        self.find(doctype, filters)
    }
    /// Baris yang memenuhi `query` (FRM-03-003): kondisi, urutan, `offset`/`limit`. Bawaan: semua baris dari
    /// [`Store::find`] lalu [`query::run_in_memory`]; store SQL menerjemahkannya ke `where`/`order by`/`limit`.
    fn query(&mut self, doctype: &str, query: &StoreQuery) -> Result<Vec<Row>> {
        Ok(query::run_in_memory(self.find(doctype, &[])?, query))
    }
    /// Ganti `name` satu baris (`update ... set name`). Bawaan: hapus lalu sisipkan.
    fn rename(&mut self, doctype: &str, old: &str, new: &str) -> Result<()> {
        let mut row = self
            .find(doctype, &[("name", Value::from(old))])?
            .into_iter()
            .next()
            .ok_or_else(|| Error::not_found(doctype, old))?;
        row.insert("name".into(), Value::from(new));
        self.insert(doctype, row)?;
        self.delete(doctype, &[("name", Value::from(old))])?;
        Ok(())
    }
    /// `frappe.db.updatedb`: samakan tabel dengan metadata DocType. Bawaan: tidak perlu (store tanpa skema).
    fn sync_doctype(&mut self, _dt: &frappe_meta::DocType) -> Result<()> {
        Ok(())
    }
    /// Sisipkan baris baru; [`Error::Duplicate`] bila `name` sudah ada.
    fn insert(&mut self, doctype: &str, row: Row) -> Result<()>;
    /// Ubah kolom yang ada di `row` berdasarkan `name` (kolom lain tetap); [`Error::NotFound`] bila tidak ada.
    fn update(&mut self, doctype: &str, row: Row) -> Result<()>;
    /// Hapus baris yang cocok; mengembalikan jumlah baris terhapus.
    fn delete(&mut self, doctype: &str, filters: Filters<'_>) -> Result<usize>;
    /// Nomor berikutnya untuk naming series `key` (`tabSeries`: insert 1 atau `current + 1`).
    fn next_series(&mut self, key: &str) -> Result<u64>;
    /// `nextval` sequence `autoname = autoincrement` milik `doctype` ([`sequence_name`]). Bawaan: penghitung series.
    fn next_sequence(&mut self, doctype: &str) -> Result<u64> {
        self.next_series(&sequence_name(doctype))
    }
    /// Isi `tabSingles` satu Single DocType: field -> nilai teks (atau null), tanpa konversi tipe.
    fn singles(&mut self, doctype: &str) -> Result<Row>;
    /// Tulis field Single DocType sebagai teks ([`single_text`]). Field di `values` diganti (`set_single_value`);
    /// dengan `replace`, semua field DocType itu dihapus dulu (`update_single`).
    fn set_singles(&mut self, doctype: &str, values: &Row, replace: bool) -> Result<()>;
    /// Hash password di `__Auth` (`encrypted` = 0).
    fn password_hash(&mut self, doctype: &str, name: &str, fieldname: &str) -> Result<Option<String>>;
    /// Simpan atau ganti hash password di `__Auth` dengan `encrypted` = 0.
    fn set_password_hash(&mut self, doctype: &str, name: &str, fieldname: &str, value: &str) -> Result<()>;
    /// Sisipkan sesi ke `tabSessions`.
    fn session_insert(&mut self, row: SessionRow) -> Result<()>;
    /// Sesi dengan `sid` (sudah di-hash).
    fn session_get(&mut self, sid: &str) -> Result<Option<SessionRow>>;
    /// Perbarui `sessiondata` dan `lastupdate`.
    fn session_update(&mut self, sid: &str, data: &str, lastupdate: &str) -> Result<()>;
    /// Hapus sesi.
    fn session_delete(&mut self, sid: &str) -> Result<()>;
    /// `(sid, lastupdate)` semua sesi pengguna.
    fn session_list(&mut self, user: &str) -> Result<Vec<(String, String)>>;
    /// Nilai terenkripsi di `__Auth` (`get_decrypted_password` sebelum dekripsi): baris dengan `encrypted` = 1.
    fn encrypted_password(&mut self, doctype: &str, name: &str, fieldname: &str) -> Result<Option<String>>;
    /// Simpan atau ganti nilai terenkripsi di `__Auth` dengan `encrypted` = 1 (`set_encrypted_password`).
    fn set_encrypted_password(
        &mut self,
        doctype: &str,
        name: &str,
        fieldname: &str,
        value: &str,
    ) -> Result<()>;
}

/// `Box<dyn Store>` (mis. hasil [`test_store`]) bisa dipakai langsung sebagai store.
impl<S: Store + ?Sized> Store for Box<S> {
    fn password_hash(&mut self, doctype: &str, name: &str, fieldname: &str) -> Result<Option<String>> {
        (**self).password_hash(doctype, name, fieldname)
    }
    fn set_password_hash(&mut self, doctype: &str, name: &str, fieldname: &str, value: &str) -> Result<()> {
        (**self).set_password_hash(doctype, name, fieldname, value)
    }
    fn session_insert(&mut self, row: SessionRow) -> Result<()> {
        (**self).session_insert(row)
    }
    fn session_get(&mut self, sid: &str) -> Result<Option<SessionRow>> {
        (**self).session_get(sid)
    }
    fn session_update(&mut self, sid: &str, data: &str, lastupdate: &str) -> Result<()> {
        (**self).session_update(sid, data, lastupdate)
    }
    fn session_delete(&mut self, sid: &str) -> Result<()> {
        (**self).session_delete(sid)
    }
    fn session_list(&mut self, user: &str) -> Result<Vec<(String, String)>> {
        (**self).session_list(user)
    }
    fn begin(&mut self) -> Result<()> {
        (**self).begin()
    }
    fn commit(&mut self) -> Result<()> {
        (**self).commit()
    }
    fn rollback(&mut self) -> Result<()> {
        (**self).rollback()
    }
    fn find(&mut self, doctype: &str, filters: Filters<'_>) -> Result<Vec<Row>> {
        (**self).find(doctype, filters)
    }
    fn query(&mut self, doctype: &str, query: &StoreQuery) -> Result<Vec<Row>> {
        (**self).query(doctype, query)
    }
    fn find_for_update(&mut self, doctype: &str, filters: Filters<'_>) -> Result<Vec<Row>> {
        (**self).find_for_update(doctype, filters)
    }
    fn insert(&mut self, doctype: &str, row: Row) -> Result<()> {
        (**self).insert(doctype, row)
    }
    fn sync_doctype(&mut self, dt: &frappe_meta::DocType) -> Result<()> {
        (**self).sync_doctype(dt)
    }
    fn rename(&mut self, doctype: &str, old: &str, new: &str) -> Result<()> {
        (**self).rename(doctype, old, new)
    }
    fn update(&mut self, doctype: &str, row: Row) -> Result<()> {
        (**self).update(doctype, row)
    }
    fn delete(&mut self, doctype: &str, filters: Filters<'_>) -> Result<usize> {
        (**self).delete(doctype, filters)
    }
    fn next_series(&mut self, key: &str) -> Result<u64> {
        (**self).next_series(key)
    }
    fn next_sequence(&mut self, doctype: &str) -> Result<u64> {
        (**self).next_sequence(doctype)
    }
    fn singles(&mut self, doctype: &str) -> Result<Row> {
        (**self).singles(doctype)
    }
    fn set_singles(&mut self, doctype: &str, values: &Row, replace: bool) -> Result<()> {
        (**self).set_singles(doctype, values, replace)
    }
    fn encrypted_password(&mut self, doctype: &str, name: &str, fieldname: &str) -> Result<Option<String>> {
        (**self).encrypted_password(doctype, name, fieldname)
    }
    fn set_encrypted_password(
        &mut self,
        doctype: &str,
        name: &str,
        fieldname: &str,
        value: &str,
    ) -> Result<()> {
        (**self).set_encrypted_password(doctype, name, fieldname, value)
    }
}

/// Nilai untuk kolom teks `tabSingles.value`: null tetap null, boolean menjadi `1`/`0`, angka dan JSON menjadi teks.
pub fn single_text(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(u8::from(*b).to_string()),
        other => Some(other.to_string()),
    }
}

/// `frappe.db.set_value(doctype, name, values, update_modified=False)`: ubah kolom tanpa controller.
pub fn set_value(store: &mut dyn Store, doctype: &str, name: &str, values: &[(&str, Value)]) -> Result<()> {
    let mut row = Row::new();
    row.insert("name".into(), Value::from(name));
    for (k, v) in values {
        row.insert((*k).to_string(), v.clone());
    }
    store.update(doctype, row)
}

/// Mengambil satu baris berdasarkan `name`.
pub fn get(store: &mut dyn Store, doctype: &str, name: &str) -> Result<Option<Row>> {
    Ok(store
        .find(doctype, &[("name", Value::from(name))])?
        .into_iter()
        .next())
}

/// Kunci baris `name` sampai transaksi selesai (`frappe.get_doc(..., for_update=True)`); `true` bila baris ada.
pub fn lock(store: &mut dyn Store, doctype: &str, name: &str) -> Result<bool> {
    Ok(!store
        .find_for_update(doctype, &[("name", Value::from(name))])?
        .is_empty())
}

/// Variabel lingkungan berisi URL PostgreSQL untuk tes, mis. `postgres://user:pass@localhost/erprust_test`.
pub const TEST_PG_URL: &str = "FRAPPE_TEST_PG_URL";

/// Store untuk tes. Bila [`TEST_PG_URL`] di-set, hasilnya PostgreSQL dengan skema sementara berisi tabel
/// semua DocType di `registry` (butuh fitur `postgres`). Bila tidak, [`MemoryStore`] kosong. Dengan begitu
/// tes yang sama bisa dijalankan di memori maupun di database sungguhan.
pub fn test_store(registry: &crate::Registry) -> Result<Box<dyn Store>> {
    match std::env::var(TEST_PG_URL) {
        Err(_) => Ok(Box::new(MemoryStore::default())),
        #[cfg(feature = "postgres")]
        Ok(url) => Ok(Box::new(crate::pg::PgStore::temp_schema(&url, registry)?)),
        #[cfg(not(feature = "postgres"))]
        Ok(_) => {
            let _ = registry;
            Err(Error::Database(format!(
                "{TEST_PG_URL} di-set, tetapi frappe-core dibangun tanpa fitur `postgres`"
            )))
        }
    }
}

/// DocType -> nama -> baris.
type Tables = BTreeMap<String, BTreeMap<String, Row>>;

/// Isi [`MemoryStore`]; disalin utuh saat transaksi dimulai.
#[derive(Debug, Default, Clone)]
struct Data {
    tables: Tables,
    series: BTreeMap<String, u64>,
    /// Single DocType -> field -> nilai teks (`tabSingles`).
    singles: BTreeMap<String, Row>,
    /// `(doctype, name, fieldname)` -> nilai terenkripsi (`__Auth`).
    auth: BTreeMap<(String, String, String), String>,
    /// `(doctype, name, fieldname)` -> hash password.
    hashes: BTreeMap<(String, String, String), String>,
    /// `tabSessions`, per `sid` ter-hash.
    sessions: BTreeMap<String, SessionRow>,
}

/// Penyimpanan di memori untuk tes. Transaksi disimulasikan dengan salinan data.
#[derive(Debug, Default, Clone)]
pub struct MemoryStore {
    data: Data,
    snapshot: Option<Box<Data>>,
}

impl MemoryStore {
    /// Jumlah baris satu DocType.
    pub fn count(&self, doctype: &str) -> usize {
        self.data.tables.get(doctype).map_or(0, BTreeMap::len)
    }
}

/// Nama sequence PostgreSQL sebuah DocType, sama dengan Frappe (`scrub(doctype + "_id_seq")`).
pub fn sequence_name(doctype: &str) -> String {
    format!("{doctype}_id_seq")
        .replace([' ', '-'], "_")
        .to_lowercase()
}

fn row_name(doctype: &str, row: &Row) -> Result<String> {
    match row.get("name") {
        Some(Value::String(s)) if !s.is_empty() => Ok(s.clone()),
        Some(Value::Number(n)) => Ok(n.to_string()), // `autoincrement`
        _ => Err(Error::validation(format!("{doctype}: row without name"))),
    }
}

fn matches(row: &Row, filters: Filters<'_>) -> bool {
    filters
        .iter()
        .all(|(k, v)| row.get(*k).unwrap_or(&Value::Null) == v)
}

impl Store for MemoryStore {
    fn password_hash(&mut self, doctype: &str, name: &str, fieldname: &str) -> Result<Option<String>> {
        let key = (doctype.into(), name.into(), fieldname.into());
        Ok(self.data.hashes.get(&key).cloned())
    }

    fn set_password_hash(&mut self, doctype: &str, name: &str, fieldname: &str, value: &str) -> Result<()> {
        let key = (doctype.into(), name.into(), fieldname.into());
        self.data.hashes.insert(key, value.to_string());
        Ok(())
    }

    fn session_insert(&mut self, row: SessionRow) -> Result<()> {
        self.data.sessions.insert(row.sid.clone(), row);
        Ok(())
    }

    fn session_get(&mut self, sid: &str) -> Result<Option<SessionRow>> {
        Ok(self.data.sessions.get(sid).cloned())
    }

    fn session_update(&mut self, sid: &str, data: &str, lastupdate: &str) -> Result<()> {
        if let Some(row) = self.data.sessions.get_mut(sid) {
            row.data = data.to_string();
            row.lastupdate = lastupdate.to_string();
        }
        Ok(())
    }

    fn session_delete(&mut self, sid: &str) -> Result<()> {
        self.data.sessions.remove(sid);
        Ok(())
    }

    fn session_list(&mut self, user: &str) -> Result<Vec<(String, String)>> {
        Ok(self
            .data
            .sessions
            .values()
            .filter(|s| s.user == user)
            .map(|s| (s.sid.clone(), s.lastupdate.clone()))
            .collect())
    }

    fn begin(&mut self) -> Result<()> {
        self.snapshot = Some(Box::new(self.data.clone()));
        Ok(())
    }

    fn commit(&mut self) -> Result<()> {
        self.snapshot = None;
        Ok(())
    }

    fn rollback(&mut self) -> Result<()> {
        if let Some(snap) = self.snapshot.take() {
            self.data = *snap;
        }
        Ok(())
    }

    fn find(&mut self, doctype: &str, filters: Filters<'_>) -> Result<Vec<Row>> {
        let mut rows: Vec<Row> = self
            .data
            .tables
            .get(doctype)
            .into_iter()
            .flat_map(BTreeMap::values)
            .filter(|r| matches(r, filters))
            .cloned()
            .collect();
        rows.sort_by_key(|r| r.get("idx").and_then(Value::as_i64).unwrap_or(0));
        Ok(rows)
    }

    fn insert(&mut self, doctype: &str, row: Row) -> Result<()> {
        let name = row_name(doctype, &row)?;
        let table = self.data.tables.entry(doctype.to_string()).or_default();
        if table.contains_key(&name) {
            return Err(Error::Duplicate {
                doctype: doctype.into(),
                name,
            });
        }
        table.insert(name, row);
        Ok(())
    }

    fn update(&mut self, doctype: &str, row: Row) -> Result<()> {
        let name = row_name(doctype, &row)?;
        match self.data.tables.get_mut(doctype).and_then(|t| t.get_mut(&name)) {
            Some(slot) => {
                slot.extend(row);
                Ok(())
            }
            None => Err(Error::not_found(doctype, name)),
        }
    }

    fn delete(&mut self, doctype: &str, filters: Filters<'_>) -> Result<usize> {
        let Some(table) = self.data.tables.get_mut(doctype) else {
            return Ok(0);
        };
        let before = table.len();
        table.retain(|_, r| !matches(r, filters));
        Ok(before - table.len())
    }

    fn next_series(&mut self, key: &str) -> Result<u64> {
        let n = self.data.series.entry(key.to_string()).or_insert(0);
        *n += 1;
        Ok(*n)
    }

    fn singles(&mut self, doctype: &str) -> Result<Row> {
        Ok(self.data.singles.get(doctype).cloned().unwrap_or_default())
    }

    fn set_singles(&mut self, doctype: &str, values: &Row, replace: bool) -> Result<()> {
        let fields = self.data.singles.entry(doctype.to_string()).or_default();
        if replace {
            fields.clear();
        }
        for (field, v) in values {
            fields.insert(field.clone(), single_text(v).map_or(Value::Null, Value::String));
        }
        Ok(())
    }

    fn encrypted_password(&mut self, doctype: &str, name: &str, fieldname: &str) -> Result<Option<String>> {
        let key = (doctype.to_string(), name.to_string(), fieldname.to_string());
        Ok(self.data.auth.get(&key).cloned())
    }

    fn set_encrypted_password(
        &mut self,
        doctype: &str,
        name: &str,
        fieldname: &str,
        value: &str,
    ) -> Result<()> {
        let key = (doctype.to_string(), name.to_string(), fieldname.to_string());
        self.data.auth.insert(key, value.to_string());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use frappe_meta::serde_json::json;

    use super::*;

    fn row(v: Value) -> Row {
        v.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn crud_series_and_rollback() -> Result<()> {
        let mut s = MemoryStore::default();
        s.insert("Item", row(json!({"name": "A", "idx": 2})))?;
        s.insert("Item", row(json!({"name": "B", "idx": 1, "group": "X"})))?;
        assert!(matches!(
            s.insert("Item", row(json!({"name": "A"}))),
            Err(Error::Duplicate { .. })
        ));
        let names: Vec<_> = s.find("Item", &[])?.iter().map(|r| r["name"].clone()).collect();
        assert_eq!(names, [json!("B"), json!("A")], "urut idx");
        assert_eq!(s.find("Item", &[("group", json!("X"))])?.len(), 1);

        s.begin()?;
        assert_eq!(s.next_series("QG-")?, 1);
        s.delete("Item", &[("name", json!("A"))])?;
        s.set_singles(
            "Settings",
            &row(json!({"on": true, "rate": 1.5, "note": null})),
            false,
        )?;
        assert_eq!(
            s.singles("Settings")?,
            row(json!({"on": "1", "rate": "1.5", "note": null})),
            "disimpan sebagai teks"
        );
        s.rollback()?;
        assert_eq!(s.count("Item"), 2);
        assert_eq!(s.next_series("QG-")?, 1, "series ikut di-rollback");
        assert!(s.singles("Settings")?.is_empty(), "singles ikut di-rollback");
        s.set_singles("Settings", &row(json!({"a": 1, "b": 2})), false)?;
        s.set_singles("Settings", &row(json!({"b": 3})), false)?;
        assert_eq!(s.singles("Settings")?, row(json!({"a": "1", "b": "3"})));
        s.set_singles("Settings", &row(json!({"c": "x"})), true)?;
        assert_eq!(
            s.singles("Settings")?,
            row(json!({"c": "x"})),
            "replace menghapus field lain"
        );
        assert!(matches!(
            s.update("Item", row(json!({"name": "Z"}))),
            Err(Error::NotFound { .. })
        ));
        Ok(())
    }
}
