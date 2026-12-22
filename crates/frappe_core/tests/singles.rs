//! Single DocType (FRM-03-004). Port dari `test_db.py` (`test_get_single_value`, `test_update_single_doctype_field`)
//! dan `test_document.py` (`test_load_single`, `test_first_save_of_a_single`, `test_conflict_validation_single`,
//! `test_permission_single`, `test_virtual_fields_of_single_are_not_stored`, `test_db_set_singles`). Ditambah nilai
//! yang ditulis Python di database bersama. Store memori atau PostgreSQL.

use std::cell::Cell;

use frappe_core::document::{self, Controller};
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde::{Deserialize, Serialize};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::meta::{ChildBase, DocBase, DocTypeInfo, value};
use frappe_core::{Ctx, Error, Registry, Result, Row, Store, single, test_store, users};

const SETTINGS: &str = r#"{"name": "Test Settings", "module": "Test", "issingle": 1,
  "fields": [
    {"fieldname": "note", "fieldtype": "Data"},
    {"fieldname": "enabled", "fieldtype": "Check", "default": "1"},
    {"fieldname": "deny_multiple_sessions", "fieldtype": "Check"},
    {"fieldname": "max_retries", "fieldtype": "Int"},
    {"fieldname": "rate", "fieldtype": "Float"},
    {"fieldname": "share", "fieldtype": "Percent"},
    {"fieldname": "fee", "fieldtype": "Currency"},
    {"fieldname": "start_date", "fieldtype": "Date"},
    {"fieldname": "last_run", "fieldtype": "Datetime"},
    {"fieldname": "at_time", "fieldtype": "Time"},
    {"fieldname": "loud_note", "fieldtype": "Data", "is_virtual": 1},
    {"fieldname": "items", "fieldtype": "Table", "options": "Test Settings Item"}],
  "permissions": [{"role": "System Manager", "read": 1, "write": 1, "create": 1}]}"#;
const ITEM: &str = r#"{"name": "Test Settings Item", "module": "Test", "istable": 1,
  "fields": [{"fieldname": "label", "fieldtype": "Data"}]}"#;
const DOCTYPE: &str = "Test Settings";

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct Settings {
    #[serde(flatten)]
    base: DocBase,
    #[serde(default, with = "value::opt_string")]
    note: Option<String>,
    #[serde(default, with = "value::bool_int")]
    enabled: bool,
    #[serde(default, with = "value::bool_int")]
    deny_multiple_sessions: bool,
    #[serde(default, with = "value::int")]
    max_retries: i64,
    #[serde(default, with = "value::decimal")]
    fee: Decimal,
    #[serde(default, with = "value::opt_string")]
    loud_note: Option<String>,
    #[serde(default)]
    items: Vec<SettingsItem>,
    /// Field lain (seperti struct hasil codegen), termasuk custom field.
    #[serde(flatten)]
    extra: Row,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct SettingsItem {
    #[serde(flatten)]
    base: DocBase,
    #[serde(flatten)]
    child: ChildBase,
    #[serde(default, with = "value::opt_string")]
    label: Option<String>,
}

impl DocTypeInfo for Settings {
    const DOCTYPE: &'static str = DOCTYPE;
    const MODULE: &'static str = "Test";
    const IS_CHILD: bool = false;
    const IS_SINGLE: bool = true;
    const IS_SUBMITTABLE: bool = false;
    const IS_TREE: bool = false;
    fn base(&self) -> &DocBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut DocBase {
        &mut self.base
    }
}

impl DocTypeInfo for SettingsItem {
    const DOCTYPE: &'static str = "Test Settings Item";
    const MODULE: &'static str = "Test";
    const IS_CHILD: bool = true;
    const IS_SINGLE: bool = false;
    const IS_SUBMITTABLE: bool = false;
    const IS_TREE: bool = false;
    fn base(&self) -> &DocBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut DocBase {
        &mut self.base
    }
}

impl Controller for Settings {}

thread_local! {
    static TICK: Cell<i64> = const { Cell::new(0) };
}

/// Jam tes yang maju satu detik setiap dibaca, agar setiap save punya `modified` yang berbeda.
fn ticking() -> NaiveDateTime {
    let n = TICK.with(|t| {
        let n = t.get();
        t.set(n + 1);
        n
    });
    let start = NaiveDate::from_ymd_opt(2026, 12, 22).and_then(|d| d.and_hms_opt(8, 0, 0));
    start.unwrap_or_default() + Duration::seconds(n)
}

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(frappe_core::CORE_DOCTYPE_JSON)?
        .load_json(&[SETTINGS, ITEM])?;
    Ok(reg)
}

fn setup(reg: &Registry) -> Result<Box<dyn Store>> {
    let mut store = test_store(reg)?;
    users::add_role(
        &mut Ctx::new(&mut *store, reg, "Administrator"),
        "System Manager",
        true,
    )?;
    Ok(store)
}

fn ctx<'a>(store: &'a mut dyn Store, reg: &'a Registry, user: &str) -> Ctx<'a> {
    let mut ctx = Ctx::new(store, reg, user);
    ctx.clock = ticking;
    ctx
}

fn obj(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn get(ctx: &mut Ctx<'_>, field: &str) -> Result<Value> {
    single::get_value(ctx, DOCTYPE, field)
}

#[test]
fn load_and_first_save_of_a_single() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut ctx = ctx(&mut *store, &reg, "Administrator");
    let mut s: Settings = single::get_doc(&mut ctx)?;
    assert_eq!(s.base.name, DOCTYPE);
    assert!(s.enabled, "belum pernah disimpan: default Check dipakai");
    assert!(!s.deny_multiple_sessions);

    s.note = Some("first save".into());
    s.items = vec![SettingsItem {
        label: Some("a".into()),
        ..SettingsItem::default()
    }];
    document::save(&mut ctx, &mut s)?;
    assert_eq!(get(&mut ctx, "note")?, json!("first save"));
    let again: Settings = single::get_doc(&mut ctx)?;
    assert_eq!(again.note.as_deref(), Some("first save"));
    assert_eq!(again.base.modified, s.base.modified);
    assert_eq!(again.items.len(), 1);
    let items = ctx
        .store
        .find("Test Settings Item", &[("parent", Value::from(DOCTYPE))])?;
    assert_eq!(
        items.len(),
        1,
        "baris anak di tabelnya sendiri, parent = nama DocType"
    );
    Ok(())
}

#[test]
fn conflict_validation_single() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut ctx = ctx(&mut *store, &reg, "Administrator");
    let mut d1: Settings = single::get_doc(&mut ctx)?;
    let mut d2: Settings = single::get_doc(&mut ctx)?;
    d1.note = Some("test-web-page-1".into());
    d2.note = Some("test-web-page-1".into());
    document::save(&mut ctx, &mut d1)?;
    assert!(matches!(
        document::save(&mut ctx, &mut d2),
        Err(Error::Conflict { .. })
    ));
    Ok(())
}

#[test]
fn permission_single() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut ctx = ctx(&mut *store, &reg, "Guest");
    let mut d: Settings = single::get_doc(&mut ctx)?;
    assert!(matches!(
        document::save(&mut ctx, &mut d),
        Err(Error::PermissionDenied(_))
    ));
    Ok(())
}

#[test]
fn virtual_fields_of_single_are_not_stored() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut ctx = ctx(&mut *store, &reg, "Administrator");
    let mut s: Settings = single::get_doc(&mut ctx)?;
    s.note = Some("title".into());
    s.loud_note = Some("TITLE".into());
    document::save(&mut ctx, &mut s)?;
    let stored = ctx.store.singles(DOCTYPE)?;
    assert_eq!(stored.get("note"), Some(&json!("title")));
    assert!(!stored.contains_key("loud_note"));
    assert!(!stored.contains_key("items"));
    Ok(())
}

#[test]
fn get_single_value_casts_by_fieldtype() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut ctx = ctx(&mut *store, &reg, "Administrator");
    assert_eq!(
        get(&mut ctx, "max_retries")?,
        json!(0),
        "belum disimpan: nilai terendah"
    );
    assert_eq!(get(&mut ctx, "note")?, json!(""));
    assert_eq!(get(&mut ctx, "rate")?, json!("0"));
    let missing = get(&mut ctx, "no_such_field")
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(missing.contains("does not exist on"), "{missing}");

    let values = [
        ("note", json!("Test"), json!("Test")),
        ("max_retries", json!(1), json!(1)),
        ("rate", json!(1.5), json!("1.5")),
        ("share", json!(55.5), json!("55.5")),
        ("fee", json!("12.5"), json!("12.5")),
        ("start_date", json!("2026-12-22"), json!("2026-12-22")),
        (
            "last_run",
            json!("2026-12-22 08:00:00.123456"),
            json!("2026-12-22 08:00:00.123456"),
        ),
        ("at_time", json!("09:45:10"), json!("09:45:10.000000")),
    ];
    for (field, input, expected) in values {
        single::set_value(&mut ctx, DOCTYPE, &[(field, input)])?;
        assert_eq!(get(&mut ctx, field)?, expected, "{field}");
    }
    assert_eq!(get(&mut ctx, "modified_by")?, json!("Administrator"));
    let d: Settings = single::get_doc(&mut ctx)?;
    assert_eq!(d.max_retries, 1);
    assert_eq!(d.fee, Decimal::new(125, 1));
    Ok(())
}

#[test]
fn update_single_doctype_field() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut ctx = ctx(&mut *store, &reg, "Administrator");
    let mut value = get(&mut ctx, "deny_multiple_sessions")?;
    for _ in 0..3 {
        let changed = value != json!(1);
        single::set_value(&mut ctx, DOCTYPE, &[("deny_multiple_sessions", json!(changed))])?;
        value = get(&mut ctx, "deny_multiple_sessions")?;
        assert_eq!(value, json!(i64::from(changed)));
    }
    Ok(())
}

#[test]
fn reads_values_written_by_python() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut ctx = ctx(&mut *store, &reg, "Administrator");
    let python = obj(
        json!({"name": DOCTYPE, "modified": "2026-12-22 07:00:00", "modified_by": "Administrator",
        "enabled": "false", "deny_multiple_sessions": "true", "max_retries": "3", "fee": "12.500000000",
        "docstatus": "0", "idx": "0", "custom_flag": "keep me"}),
    );
    ctx.store.set_singles(DOCTYPE, &python, true)?;

    let mut d: Settings = single::get_doc(&mut ctx)?;
    assert!(!d.enabled && d.deny_multiple_sessions);
    assert_eq!(d.max_retries, 3);
    assert_eq!(d.fee, Decimal::new(125, 1));
    assert_eq!(get(&mut ctx, "deny_multiple_sessions")?, json!(1));

    d.note = Some("saved by rust".into());
    document::save(&mut ctx, &mut d)?;
    let stored = ctx.store.singles(DOCTYPE)?;
    assert_eq!(
        stored.get("custom_flag"),
        Some(&json!("keep me")),
        "custom field tidak hilang"
    );
    assert_eq!(stored.get("enabled"), Some(&json!("0")));
    assert_eq!(stored.get("note"), Some(&json!("saved by rust")));
    Ok(())
}
