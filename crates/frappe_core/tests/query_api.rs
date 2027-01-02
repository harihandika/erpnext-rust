//! `frappe.get_all`/`get_list`/`db.get_value` (FRM-03-003). Tes yang sama berjalan di `MemoryStore` dan, bila
//! `FRAPPE_TEST_PG_URL` di-set, di PostgreSQL, sehingga terjemahan SQL dan evaluasi di memori harus sama.
//! Hasil yang diharapkan mengikuti `frappe/database/query.py` dengan `db_query_compat` (aturan `IFNULL`).

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::{Ctx, Registry, Result, Row, Store, num, test_store};

const PROBE: &str = r#"{"name": "Query Probe", "module": "Test",
  "fields": [
    {"fieldname": "title", "fieldtype": "Data"},
    {"fieldname": "status", "fieldtype": "Select", "options": "Open\nClosed"},
    {"fieldname": "qty", "fieldtype": "Int"},
    {"fieldname": "rate", "fieldtype": "Float"},
    {"fieldname": "due", "fieldtype": "Date"}]}"#;
const DOCTYPE: &str = "Query Probe";

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(frappe_core::CORE_DOCTYPE_JSON)?;
    reg.load_json(&[PROBE])?;
    Ok(reg)
}

fn hide_alpha(_: &mut Ctx<'_>, row: &Row) -> Result<bool> {
    Ok(row.get("name").and_then(Value::as_str) != Some("a"))
}

fn setup(reg: &Registry) -> Result<Box<dyn Store>> {
    let mut store = test_store(reg)?;
    let rows = [
        json!({"name": "a", "title": "Alpha", "status": "Open", "qty": 5, "rate": 2.5, "due": "2026-02-01",
               "creation": "2026-01-01 10:00:00"}),
        json!({"name": "b", "title": null, "status": "Closed", "qty": 0, "rate": 0, "due": null,
               "creation": "2026-01-02 10:00:00"}),
        json!({"name": "c", "title": "", "status": "Open", "qty": 10, "rate": 1.25, "due": "2026-01-01",
               "creation": "2026-01-03 10:00:00"}),
        json!({"name": "d", "title": "beta", "status": "Closed", "qty": 7, "rate": 0.5, "due": null,
               "creation": "2026-01-04 10:00:00"}),
    ];
    for row in rows {
        let Value::Object(mut row) = row else { continue };
        let creation = row.get("creation").cloned().unwrap_or(Value::Null);
        row.insert("modified".into(), creation);
        for (key, value) in [
            ("owner", json!("Administrator")),
            ("modified_by", json!("Administrator")),
            ("docstatus", json!(0)),
            ("idx", json!(0)),
        ] {
            row.insert(key.into(), value);
        }
        store.insert(DOCTYPE, row)?;
    }
    Ok(store)
}

fn names(rows: &[Row]) -> Vec<&str> {
    rows.iter()
        .filter_map(|r| r.get("name").and_then(Value::as_str))
        .collect()
}

#[test]
fn filters_like_frappe_query() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let mut by_name = |filters: Vec<Filter>| -> Result<Vec<String>> {
        let rows = query::get_all(&mut ctx, DOCTYPE, &ListQuery::filtered(filters).order_by("name"))?;
        Ok(names(&rows).into_iter().map(str::to_string).collect())
    };
    let cases: Vec<(Filter, &[&str])> = vec![
        (Filter::new("title", "!=", "Alpha"), &["b", "c", "d"]),
        (Filter::eq("title", ""), &["b", "c"]),
        (Filter::new("title", "like", "%LPH%"), &["a"]),
        (Filter::new("title", "not like", "%eta"), &["a", "b", "c"]),
        (Filter::new("title", "not like", "%ETA"), &["a", "b", "c", "d"]),
        (Filter::new("title", "is", "set"), &["a", "d"]),
        (Filter::new("title", "is", "not set"), &["b", "c"]),
        (Filter::new("due", "is", "not set"), &["b", "d"]),
        (Filter::new("qty", ">=", 5), &["a", "c", "d"]),
        (Filter::new("qty", "=", "7"), &["d"]),
        (Filter::new("qty", "!=", 0), &["a", "c", "d"]),
        (Filter::new("rate", ">", 2), &["a"]),
        (Filter::new("due", "<", "2026-01-15"), &["b", "c", "d"]),
        (Filter::new("due", ">", "2026-01-15"), &["a"]),
        (
            Filter::new("due", "between", json!(["2026-01-01", "2026-01-31"])),
            &["c"],
        ),
        (
            Filter::new("creation", "between", json!(["2026-01-02", "2026-01-03"])),
            &["b", "c"],
        ),
        (Filter::new("status", "in", json!(["Open"])), &["a", "c"]),
        (Filter::new("status", "in", "Closed, Open"), &["a", "b", "c", "d"]),
        (Filter::new("status", "not in", json!(["Open"])), &["b", "d"]),
        (Filter::new("status", "in", json!([])), &[]),
        (Filter::new("status", "not in", json!([])), &["a", "b", "c", "d"]),
        (Filter::new("title", "in", json!(["Alpha", ""])), &["a", "b", "c"]),
        (Filter::eq("title", Value::Null), &["b"]),
        (Filter::new("`tabQuery Probe`.`name`", "=", "c"), &["c"]),
    ];
    for (filter, expected) in cases {
        assert_eq!(by_name(vec![filter.clone()])?, expected, "{filter:?}");
    }
    Ok(())
}

#[test]
fn large_text_filter_keeps_special_values_and_explicit_order() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let title = "Seri, \"A\" \\ B\n日本";
    let mut row = Row::new();
    // Disisipkan terakhir tetapi pertama menurut nama, supaya query tanpa `order by` ketahuan.
    row.insert("name".into(), json!("aa"));
    row.insert("title".into(), json!(title));
    store.insert(DOCTYPE, row)?;

    // Di atas batas parameter PostgreSQL, satu nama tetap satu nilai, termasuk bila berisi koma.
    let mut values: Vec<Value> = (0..65_535).map(|i| Value::from(format!("X{i}"))).collect();
    values.extend([json!(""), json!(title), json!(title)]);
    let list =
        ListQuery::filtered(vec![Filter::new("title", "in", Value::Array(values))]).order_by("name desc");
    let mut query = query::store_query(reg.get(DOCTYPE)?, &list)?;
    query.find_order = true;
    assert_eq!(names(&store.query(DOCTYPE, &query)?), ["c", "b", "aa"]);
    query.order.clear();
    assert_eq!(names(&store.query(DOCTYPE, &query)?), ["aa", "b", "c"]);
    Ok(())
}

#[test]
fn first_row_of_each_group_with_selected_columns() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let list = ListQuery::default().order_by("qty desc");
    let mut query = query::store_query(reg.get(DOCTYPE)?, &list)?;
    query.columns = vec!["qty".into()];
    query.distinct_on = vec!["status".into()];
    let mut rows = store.query(DOCTYPE, &query)?;
    rows.sort_by_key(|r| r["name"].to_string());
    // Terbesar di antara Open (a 5, c 10) dan Closed (b 0, d 7). `status` dipakai tanpa ikut dibaca.
    let expected = [json!({"name": "c", "qty": 10}), json!({"name": "d", "qty": 7})];
    assert_eq!(rows.into_iter().map(Value::from).collect::<Vec<_>>(), expected);

    query.distinct_on.clear();
    query.order.clear();
    query.find_order = true;
    let rows = store.query(DOCTYPE, &query)?;
    assert_eq!(names(&rows), ["a", "b", "c", "d"]);
    assert!(rows.iter().all(|r| !r.contains_key("status")));
    Ok(())
}

#[test]
fn order_paging_fields_and_values() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let all = query::get_all(&mut ctx, DOCTYPE, &ListQuery::default())?;
    assert_eq!(names(&all), ["d", "c", "b", "a"], "bawaan: creation menurun");

    let page = ListQuery {
        order_by: Some("qty asc".into()),
        limit_start: 1,
        limit: Some(2),
        ..ListQuery::default()
    };
    assert_eq!(names(&query::get_all(&mut ctx, DOCTYPE, &page)?), ["a", "d"]);

    let due = query::get_all(
        &mut ctx,
        DOCTYPE,
        &ListQuery::default().order_by("due asc, name desc"),
    )?;
    assert_eq!(names(&due), ["c", "a", "d", "b"], "NULL di akhir saat menaik");

    let either = ListQuery {
        or_filters: vec![Filter::eq("name", "a"), Filter::new("qty", ">", 7)],
        ..ListQuery::default().order_by("name")
    };
    assert_eq!(names(&query::get_all(&mut ctx, DOCTYPE, &either)?), ["a", "c"]);

    let aliased =
        ListQuery::filtered(vec![Filter::eq("name", "a")]).fields(&["name", "title as judul", "rate"]);
    let rows = query::get_all(&mut ctx, DOCTYPE, &aliased)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get("judul"), Some(&json!("Alpha")));
    assert_eq!(
        num::flt(rows[0].get("rate").unwrap_or(&Value::Null)),
        num::flt(&json!(2.5))
    );

    assert_eq!(
        query::get_value(&mut ctx, DOCTYPE, &[Filter::eq("qty", 7)], "title")?,
        Some(json!("beta"))
    );
    assert_eq!(
        query::get_value(&mut ctx, DOCTYPE, &[Filter::eq("qty", 99)], "title")?,
        None
    );
    assert_eq!(
        query::exists(&mut ctx, DOCTYPE, &[Filter::eq("name", "a")])?,
        Some("a".into())
    );
    assert_eq!(
        query::count(&mut ctx, DOCTYPE, &[Filter::eq("status", "Open")])?,
        2
    );
    assert!(query::get_all(&mut ctx, DOCTYPE, &ListQuery::default().fields(&["nope"])).is_err());
    Ok(())
}

/// Baris disaring permission sebelum dipotong, jadi halaman tetap penuh (`limit` tidak termakan baris tersembunyi).
#[test]
fn get_list_pages_after_permission_filter() -> Result<()> {
    let mut reg = registry()?;
    reg.permission_query_hook(DOCTYPE, hide_alpha);
    let mut store = setup(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let first = ListQuery::default().order_by("name").limit(2);
    assert_eq!(names(&query::get_list(&mut ctx, DOCTYPE, &first)?), ["b", "c"]);
    assert_eq!(
        names(&query::get_all(&mut ctx, DOCTYPE, &first)?),
        ["a", "b"],
        "get_all tanpa permission"
    );
    Ok(())
}
