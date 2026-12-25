//! Cache baris `PgStore::find` per transaksi: dipakai hanya di dalam transaksi, dibuang saat DocType itu ditulis
//! dan saat transaksi berakhir. Butuh fitur `postgres` dan `FRAPPE_TEST_PG_URL`; tanpa itu dilewati.
#![cfg(feature = "postgres")]

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::store::TEST_PG_URL;
use frappe_core::{PgStore, Registry, Result, Row, Store};

const ROLE: &str = "Role";

fn role(name: &str, text: &str) -> Row {
    let row = json!({"name": name, "role_name": text, "creation": "2026-12-22 08:00:00",
        "modified": "2026-12-22 08:00:00", "owner": "Administrator", "modified_by": "Administrator",
        "docstatus": 0, "idx": 0});
    row.as_object().cloned().unwrap_or_default()
}

fn text(store: &mut PgStore, name: &str) -> Result<Option<String>> {
    let rows = store.find(ROLE, &[("name", Value::from(name))])?;
    Ok(rows
        .first()
        .and_then(|r| r.get("role_name"))
        .and_then(Value::as_str)
        .map(str::to_string))
}

#[test]
fn rows_are_cached_only_inside_a_transaction_and_invalidated_by_writes() -> Result<()> {
    let Ok(url) = std::env::var(TEST_PG_URL) else {
        return Ok(());
    };
    let mut reg = Registry::default();
    reg.load_json(frappe_core::CORE_DOCTYPE_JSON)?;
    let mut a = PgStore::temp_schema(&url, &reg)?;
    a.insert(ROLE, role("r1", "satu"))?;
    a.insert(ROLE, role("r2", "dua"))?;
    let schema = a.schema().unwrap_or_default().replace('"', "\"\"");
    let mut b = PgStore::connect(&url)?;
    b.execute(&format!("set search_path to \"{schema}\""))?;

    // Di luar transaksi tidak ada cache: tulisan koneksi lain langsung terlihat.
    assert_eq!(text(&mut a, "r2")?.as_deref(), Some("dua"));
    b.update(ROLE, role("r2", "dua-b"))?;
    assert_eq!(text(&mut a, "r2")?.as_deref(), Some("dua-b"));

    // Di dalam transaksi: tulisan sendiri, penghapusan, dan penggantian nama membuang cache.
    a.begin()?;
    assert_eq!(text(&mut a, "r1")?.as_deref(), Some("satu"));
    a.update(ROLE, role("r1", "satu-baru"))?;
    assert_eq!(text(&mut a, "r1")?.as_deref(), Some("satu-baru"));
    a.rename(ROLE, "r1", "r3")?;
    assert_eq!(text(&mut a, "r1")?, None);
    assert_eq!(text(&mut a, "r3")?.as_deref(), Some("satu-baru"));
    a.delete(ROLE, &[("name", Value::from("r3"))])?;
    assert_eq!(text(&mut a, "r3")?, None);
    a.insert(ROLE, role("r3", "tiga"))?;
    assert_eq!(text(&mut a, "r3")?.as_deref(), Some("tiga"));

    // Rollback membuang cache dan tulisannya.
    assert_eq!(text(&mut a, "r2")?.as_deref(), Some("dua-b"));
    a.rollback()?;
    assert_eq!(text(&mut a, "r1")?.as_deref(), Some("satu"));
    assert_eq!(text(&mut a, "r3")?, None);

    // Commit membuang cache; transaksi berikutnya membaca ulang.
    a.begin()?;
    assert_eq!(text(&mut a, "r2")?.as_deref(), Some("dua-b"));
    a.update(ROLE, role("r2", "dua-c"))?;
    a.commit()?;
    b.update(ROLE, role("r2", "dua-d"))?;
    a.begin()?;
    assert_eq!(text(&mut a, "r2")?.as_deref(), Some("dua-d"));
    a.rollback()?;
    Ok(())
}
