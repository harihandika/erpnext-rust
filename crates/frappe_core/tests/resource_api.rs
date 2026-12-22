//! CRUD generik `/api/resource` (FRM-06-001) tanpa HTTP. Port dari `TestResourceAPI` dan
//! `TestWriteResponsesFieldLevelRead` di `frappe/tests/test_api.py`.

use std::cell::Cell;

use frappe_core::document::Controller;
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::serde::{Deserialize, Serialize};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::meta::{ChildBase, DocBase, DocTypeInfo, value};
use frappe_core::resource::{self, ListArgs};
use frappe_core::{Ctx, Error, Registry, Result, Row, Store, test_store, users};

const NOTE: &str = r#"{"name": "Test Note", "module": "Test", "autoname": "field:title",
  "fields": [
    {"fieldname": "title", "fieldtype": "Data", "reqd": 1},
    {"fieldname": "status", "fieldtype": "Select", "options": "Open\nClosed", "default": "Open"},
    {"fieldname": "priority", "fieldtype": "Int"},
    {"fieldname": "secret", "fieldtype": "Data", "permlevel": 1},
    {"fieldname": "lines", "fieldtype": "Table", "options": "Test Note Line"}],
  "permissions": [
    {"role": "Note User", "read": 1, "write": 1, "create": 1, "delete": 1},
    {"role": "Note Auditor", "permlevel": 1, "read": 1}]}"#;
const LINE: &str = r#"{"name": "Test Note Line", "module": "Test", "istable": 1,
  "fields": [
    {"fieldname": "label", "fieldtype": "Data"},
    {"fieldname": "cost", "fieldtype": "Data", "permlevel": 1}]}"#;
const DOCTYPE: &str = "Test Note";
const WRITER: &str = "writer@example.com";
const AUDITOR: &str = "auditor@example.com";

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct Note {
    #[serde(flatten)]
    base: DocBase,
    #[serde(default, with = "value::opt_string")]
    title: Option<String>,
    #[serde(default, with = "value::opt_string")]
    status: Option<String>,
    #[serde(default, with = "value::int")]
    priority: i64,
    #[serde(default, with = "value::opt_string")]
    secret: Option<String>,
    #[serde(default)]
    lines: Vec<NoteLine>,
    #[serde(flatten)]
    extra: Row,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct NoteLine {
    #[serde(flatten)]
    base: DocBase,
    #[serde(flatten)]
    child: ChildBase,
    #[serde(default, with = "value::opt_string")]
    label: Option<String>,
    #[serde(default, with = "value::opt_string")]
    cost: Option<String>,
}

impl DocTypeInfo for Note {
    const DOCTYPE: &'static str = DOCTYPE;
    const MODULE: &'static str = "Test";
    const IS_CHILD: bool = false;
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

impl DocTypeInfo for NoteLine {
    const DOCTYPE: &'static str = "Test Note Line";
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

impl Controller for Note {}

thread_local! {
    static TICK: Cell<i64> = const { Cell::new(0) };
}

/// Jam tes yang maju satu detik setiap dibaca, agar `creation` setiap dokumen berbeda.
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
        .load_json(&[NOTE, LINE])?
        .controller::<Note>();
    Ok(reg)
}

fn ctx<'a>(store: &'a mut dyn Store, reg: &'a Registry, user: &str) -> Ctx<'a> {
    let mut ctx = Ctx::new(store, reg, user);
    ctx.clock = ticking;
    ctx
}

fn obj(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn setup(reg: &Registry) -> Result<Box<dyn Store>> {
    let mut store = test_store(reg)?;
    let mut admin = ctx(&mut *store, reg, "Administrator");
    for role in ["Note User", "Note Auditor"] {
        users::add_role(&mut admin, role, true)?;
    }
    users::add_user(&mut admin, WRITER, "Writer", &["Note User"])?;
    users::add_user(&mut admin, AUDITOR, "Auditor", &["Note User", "Note Auditor"])?;
    Ok(store)
}

fn note(title: &str, status: &str, priority: i64) -> Row {
    obj(
        json!({"doctype": DOCTYPE, "title": title, "status": status, "priority": priority,
        "secret": format!("rahasia {title}"), "lines": [{"label": "baris", "cost": "5"}]}),
    )
}

#[test]
fn create_read_update_delete() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let created = resource::create_doc(
        &mut ctx(&mut *store, &reg, "Administrator"),
        DOCTYPE,
        note("N1", "Open", 2),
    )?;
    assert_eq!(created["name"], json!("N1"));
    assert_eq!(created["doctype"], json!(DOCTYPE));
    assert_eq!(
        created["secret"],
        json!("rahasia N1"),
        "Administrator membaca semua level"
    );
    assert_eq!(created["lines"][0]["doctype"], json!("Test Note Line"));

    let mut writer = ctx(&mut *store, &reg, WRITER);
    let doc = resource::read_doc(&mut writer, DOCTYPE, "N1")?;
    assert_eq!(doc["priority"], json!(2));
    assert!(!doc.contains_key("secret"), "permlevel 1 disembunyikan");
    assert_eq!(doc["lines"][0]["label"], json!("baris"));
    assert!(doc["lines"][0].get("cost").is_none(), "juga di baris anak");

    let updated = resource::update_doc(
        &mut writer,
        DOCTYPE,
        "N1",
        obj(json!({"priority": 5, "flags": {"ignore_permissions": 1}})),
    )?;
    assert_eq!(updated["priority"], json!(5));
    assert!(!updated.contains_key("secret"));
    assert_ne!(updated["modified"], doc["modified"]);

    let mut auditor = ctx(&mut *store, &reg, AUDITOR);
    let doc = resource::read_doc(&mut auditor, DOCTYPE, "N1")?;
    assert_eq!(doc["priority"], json!(5));
    assert_eq!(
        doc["secret"],
        json!("rahasia N1"),
        "secret tidak hilang saat writer menyimpan"
    );
    assert_eq!(doc["lines"][0]["cost"], json!("5"));

    let mut writer = ctx(&mut *store, &reg, WRITER);
    resource::delete_doc(&mut writer, DOCTYPE, "N1")?;
    assert!(matches!(
        resource::read_doc(&mut writer, DOCTYPE, "N1"),
        Err(Error::NotFound { .. })
    ));
    let missing = resource::read_doc(&mut writer, "User", WRITER)
        .err()
        .map(|e| e.to_string());
    assert_eq!(
        missing.as_deref(),
        Some("DocType User not found"),
        "DocType tanpa controller Rust"
    );
    Ok(())
}

#[test]
fn guest_cannot_read_or_create() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    resource::create_doc(
        &mut ctx(&mut *store, &reg, "Administrator"),
        DOCTYPE,
        note("N1", "Open", 1),
    )?;
    let mut guest = ctx(&mut *store, &reg, "Guest");
    assert!(matches!(
        resource::read_doc(&mut guest, DOCTYPE, "N1"),
        Err(Error::PermissionDenied(_))
    ));
    assert!(matches!(
        resource::create_doc(&mut guest, DOCTYPE, note("N2", "Open", 1)),
        Err(Error::PermissionDenied(_))
    ));
    assert!(matches!(
        resource::list_docs(&mut guest, DOCTYPE, &ListArgs::default()),
        Err(Error::PermissionDenied(_))
    ));
    Ok(())
}

fn form(pairs: &[(&str, &str)]) -> Row {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), Value::from(*v)))
        .collect()
}

fn list(ctx: &mut Ctx<'_>, pairs: &[(&str, &str)]) -> Result<Vec<Value>> {
    let args = ListArgs::from_form(DOCTYPE, &form(pairs))?;
    resource::list_docs(ctx, DOCTYPE, &args)
}

#[test]
fn list_like_get_list() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut admin = ctx(&mut *store, &reg, "Administrator");
    for (title, status, priority) in [("A", "Open", 3), ("B", "Closed", 1), ("C", "Open", 2)] {
        resource::create_doc(&mut admin, DOCTYPE, note(title, status, priority))?;
    }

    let mut writer = ctx(&mut *store, &reg, WRITER);
    assert_eq!(
        list(&mut writer, &[("sid", "abc")])?,
        [json!({"name": "C"}), json!({"name": "B"}), json!({"name": "A"})],
        "bawaan: hanya name, creation menurun"
    );
    assert_eq!(
        list(
            &mut writer,
            &[
                ("fields", r#"["name", "priority"]"#),
                ("order_by", "priority asc")
            ]
        )?,
        [
            json!({"name": "B", "priority": 1}),
            json!({"name": "C", "priority": 2}),
            json!({"name": "A", "priority": 3})
        ]
    );
    assert_eq!(
        list(&mut writer, &[("filters", r#"{"status": "Closed"}"#)])?,
        [json!({"name": "B"})]
    );
    assert_eq!(
        list(
            &mut writer,
            &[("filters", r#"[["Test Note", "priority", "=", "2"]]"#)]
        )?,
        [json!({"name": "C"})],
        "nilai teks untuk field Int"
    );
    assert_eq!(
        list(&mut writer, &[("limit", "2"), ("limit_start", "1")])?,
        [json!({"name": "B"}), json!({"name": "A"})]
    );
    assert_eq!(
        list(
            &mut writer,
            &[
                ("fields", r#"["name", "status"]"#),
                ("as_dict", "false"),
                ("limit", "1")
            ]
        )?,
        [json!(["C", "Open"])]
    );
    assert_eq!(
        list(
            &mut writer,
            &[
                ("fields", r#"["`tabTest Note`.`name`", "secret"]"#),
                ("limit", "1")
            ]
        )?,
        [json!({"name": "C"})],
        "field permlevel 1 dibuang"
    );
    let mut auditor = ctx(&mut *store, &reg, AUDITOR);
    assert_eq!(
        list(
            &mut auditor,
            &[("fields", r#"["name", "secret"]"#), ("limit", "1")]
        )?,
        [json!({"name": "C", "secret": "rahasia C"})]
    );

    let error = |r: Result<Vec<Value>>| r.err().map(|e| e.to_string()).unwrap_or_default();
    assert_eq!(
        error(list(&mut auditor, &[("fields", r#"["nope"]"#)])),
        "Field not permitted in query: nope"
    );
    assert_eq!(
        list(&mut auditor, &[("filters", r#"[["title", "like", "%a%"]]"#)])?,
        [json!({"name": "A"})],
        "like tidak peka huruf besar-kecil"
    );
    assert!(
        error(list(
            &mut auditor,
            &[("filters", r#"[["title", "descendants of", "A"]]"#)]
        ))
        .contains("descendants of")
    );
    Ok(())
}
