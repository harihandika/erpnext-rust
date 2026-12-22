//! Permission (FRM-05): role dan `if_owner`, User Permission (dokumen, Link, baris anak, mode strict), share,
//! `permlevel`, dan cek di pipeline dokumen. Nilai yang diharapkan mengikuti `frappe/permissions.py`.

use frappe_core::document::{self, Controller};
use frappe_core::meta::serde::{Deserialize, Serialize};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::meta::{ChildBase, DocBase, DocTypeInfo, value};
use frappe_core::permissions::{self, get_list, has_permission};
use frappe_core::{Ctx, Error, Perm, Registry, Result, Row, Store, test_store, users};

const NOTE: &str = r#"{"name": "Test Note", "module": "Test", "autoname": "field:title",
  "fields": [
    {"fieldname": "title", "fieldtype": "Data", "reqd": 1},
    {"fieldname": "company", "fieldtype": "Link", "options": "Company"},
    {"fieldname": "secret", "fieldtype": "Data", "permlevel": 1},
    {"fieldname": "items", "fieldtype": "Table", "options": "Test Note Item"}],
  "permissions": [
    {"role": "Writer", "read": 1, "write": 1, "create": 1, "delete": 1},
    {"role": "Writer", "permlevel": 1, "read": 1},
    {"role": "Auditor", "permlevel": 1, "read": 1, "write": 1},
    {"role": "Own Notes", "read": 1, "write": 1, "create": 1, "if_owner": 1},
    {"role": "System Manager", "read": 1, "write": 1, "create": 1, "share": 1}]}"#;
const ITEM: &str = r#"{"name": "Test Note Item", "module": "Test", "istable": 1,
  "fields": [{"fieldname": "company", "fieldtype": "Link", "options": "Company"}]}"#;
const COMPANY: &str = r#"{"name": "Company", "module": "Setup"}"#;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct Note {
    #[serde(flatten)]
    base: DocBase,
    #[serde(default, with = "value::opt_string")]
    title: Option<String>,
    #[serde(default, with = "value::opt_string")]
    company: Option<String>,
    #[serde(default, with = "value::opt_string")]
    secret: Option<String>,
    #[serde(default)]
    items: Vec<NoteItem>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
struct NoteItem {
    #[serde(flatten)]
    base: DocBase,
    #[serde(flatten)]
    child: ChildBase,
    #[serde(default, with = "value::opt_string")]
    company: Option<String>,
}

macro_rules! info {
    ($t:ty, $doctype:literal, $child:literal) => {
        impl DocTypeInfo for $t {
            const DOCTYPE: &'static str = $doctype;
            const MODULE: &'static str = "Test";
            const IS_CHILD: bool = $child;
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
    };
}
info!(Note, "Test Note", false);
info!(NoteItem, "Test Note Item", true);
impl Controller for Note {}

const WRITER: &str = "writer@example.com";
const OWNER: &str = "own@example.com";
const WEB: &str = "web@example.com";

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(frappe_core::CORE_DOCTYPE_JSON)?
        .load_json(&[NOTE, ITEM, COMPANY])?;
    Ok(reg)
}

/// Store berisi Company `C1`/`C2` dan pengguna: penulis, pembuat-saja (`if_owner`), dan pengguna website.
fn setup(reg: &Registry) -> Result<Box<dyn Store>> {
    let mut store = test_store(reg)?;
    {
        let mut ctx = Ctx::new(&mut *store, reg, "Administrator");
        for role in ["Writer", "Auditor", "Own Notes", "System Manager"] {
            users::add_role(&mut ctx, role, true)?;
        }
        users::add_user(&mut ctx, WRITER, "writer", &["Writer"])?;
        users::add_user(&mut ctx, OWNER, "own", &["Own Notes"])?;
        users::add_user(&mut ctx, WEB, "web", &[])?;
    }
    for company in ["C1", "C2"] {
        store.insert("Company", obj(json!({"name": company})))?;
    }
    Ok(store)
}

fn obj(v: Value) -> Row {
    v.as_object().cloned().unwrap_or_default()
}

fn note(ctx: &mut Ctx<'_>, v: Value) -> Result<Note> {
    let mut d: Note = serde_json::from_value(v)?;
    document::insert(ctx, &mut d)?;
    Ok(d)
}

fn names(rows: Vec<Row>) -> Vec<String> {
    rows.iter()
        .filter_map(|r| r.get("name").and_then(Value::as_str).map(String::from))
        .collect()
}

fn denied<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(Error::PermissionDenied(msg)) => msg,
        other => format!("bukan PermissionDenied: {other:?}"),
    }
}

fn row(ctx: &mut Ctx<'_>, name: &str) -> Result<Row> {
    let meta = ctx.doctype("Test Note")?;
    Ok(document::load(ctx, meta, name)?.unwrap_or_default())
}

#[test]
fn roles_and_if_owner_rules() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, WRITER);
    let roles = permissions::roles(&mut ctx, WRITER)?;
    assert_eq!(roles, ["Writer", "All", "Guest", "Desk User"]);
    assert_eq!(
        permissions::roles(&mut ctx, WEB)?,
        ["All", "Guest"],
        "tanpa desk access: Website User"
    );

    note(&mut ctx, json!({"title": "A"}))?;
    ctx.user = OWNER.into();
    note(&mut ctx, json!({"title": "B"}))?;
    let (a, b) = (row(&mut ctx, "A")?, row(&mut ctx, "B")?);
    assert!(
        !has_permission(&mut ctx, "Test Note", Perm::Read, Some(&a))?,
        "if_owner: bukan pembuatnya"
    );
    assert!(has_permission(&mut ctx, "Test Note", Perm::Write, Some(&b))?);
    assert!(
        has_permission(&mut ctx, "Test Note", Perm::Read, None)?,
        "boleh membuka list"
    );
    assert!(!has_permission(&mut ctx, "Test Note", Perm::Write, None)?);
    assert_eq!(names(get_list(&mut ctx, "Test Note", &[])?), ["B"]);

    let mut other: Note = document::get(&mut ctx, "A")?;
    other.secret = Some("x".into());
    assert_eq!(
        denied(document::save(&mut ctx, &mut other)),
        "No permission for Test Note",
        "write hanya lewat if_owner, jadi di level DocType pun ditolak"
    );
    assert_eq!(
        denied(document::delete::<Note>(&mut ctx, "B")),
        "No permission for Test Note",
        "tanpa aturan delete sama sekali"
    );

    ctx.user = WRITER.into();
    assert_eq!(names(get_list(&mut ctx, "Test Note", &[])?), ["A", "B"]);
    document::delete::<Note>(&mut ctx, "B")?;

    ctx.user = WEB.into();
    assert_eq!(
        denied(note(&mut ctx, json!({"title": "C"}))),
        "No permission for Test Note"
    );
    assert_eq!(
        denied(get_list(&mut ctx, "Test Note", &[])),
        "Insufficient Permission for <strong>Test Note</strong>"
    );
    Ok(())
}

#[test]
fn user_permissions_restrict_documents_links_and_lists() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    users::add_user_permission(&mut ctx, "Company", "C1", WRITER, None, false)?;
    users::add_user_permission(&mut ctx, "Company", "C1", WRITER, None, false)?; // tidak dobel
    assert!(matches!(
        users::add_user_permission(&mut ctx, "Company", "C9", WRITER, None, false),
        Err(Error::NotFound { .. })
    ));
    note(&mut ctx, json!({"title": "X", "company": "C1"}))?;
    note(&mut ctx, json!({"title": "Y", "company": "C2"}))?;
    note(&mut ctx, json!({"title": "Z"}))?;
    note(
        &mut ctx,
        json!({"title": "W", "company": "C1", "items": [{"company": "C2"}]}),
    )?;

    ctx.user = WRITER.into();
    assert_eq!(permissions::user_permissions(&mut ctx)?["Company"].len(), 1);
    let y = row(&mut ctx, "Y")?;
    assert!(!has_permission(&mut ctx, "Test Note", Perm::Read, Some(&y))?);
    let w = row(&mut ctx, "W")?;
    assert!(
        !has_permission(&mut ctx, "Test Note", Perm::Read, Some(&w))?,
        "Link di baris anak ikut dicek"
    );
    assert_eq!(
        names(get_list(&mut ctx, "Test Note", &[])?),
        ["W", "X", "Z"],
        "list: hanya Link induk"
    );

    assert_eq!(
        denied(note(&mut ctx, json!({"title": "V", "company": "C2"}))),
        "You need the 'create' permission on <strong>Test Note</strong>  to perform this action."
    );
    note(&mut ctx, json!({"title": "V", "company": "C1"}))?;

    ctx.permission.strict_user_permissions = true;
    assert_eq!(
        names(get_list(&mut ctx, "Test Note", &[])?),
        ["V", "W", "X"],
        "strict: Link kosong ditolak"
    );
    let z = row(&mut ctx, "Z")?;
    assert!(!has_permission(&mut ctx, "Test Note", Perm::Read, Some(&z))?);
    Ok(())
}

#[test]
fn shared_documents_are_readable() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, WRITER);
    note(&mut ctx, json!({"title": "S"}))?;
    note(&mut ctx, json!({"title": "T"}))?;
    assert_eq!(
        denied(users::add_share(
            &mut ctx,
            "Test Note",
            "S",
            Some(WEB),
            &[],
            false
        )),
        "No permission to share Test Note S",
        "Writer tidak punya hak share"
    );

    ctx.user = "Administrator".into();
    users::add_share(&mut ctx, "Test Note", "S", Some(WEB), &[], false)?;
    ctx.user = WEB.into();
    let (s, t) = (row(&mut ctx, "S")?, row(&mut ctx, "T")?);
    assert!(has_permission(&mut ctx, "Test Note", Perm::Read, Some(&s))?);
    assert!(
        has_permission(&mut ctx, "Test Note", Perm::Print, Some(&s))?,
        "print/email ikut hak read"
    );
    assert!(!has_permission(&mut ctx, "Test Note", Perm::Write, Some(&s))?);
    assert!(!has_permission(&mut ctx, "Test Note", Perm::Read, Some(&t))?);
    assert_eq!(
        names(get_list(&mut ctx, "Test Note", &[])?),
        ["S"],
        "tanpa role: hanya yang di-share"
    );

    ctx.user = "Administrator".into();
    users::add_share(&mut ctx, "Test Note", "S", Some(WEB), &[Perm::Write], false)?; // perbarui, bukan baris baru
    ctx.user = WEB.into();
    assert!(has_permission(&mut ctx, "Test Note", Perm::Write, Some(&s))?);
    ctx.permission.disable_document_sharing = true;
    assert!(!has_permission(&mut ctx, "Test Note", Perm::Share, Some(&s))?);
    Ok(())
}

#[test]
fn higher_permlevel_fields_are_reset() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    users::add_user(&mut ctx, "auditor@example.com", "auditor", &["Writer", "Auditor"])?;

    ctx.user = WRITER.into();
    let mut d = note(
        &mut ctx,
        json!({"title": "P", "secret": "typed", "items": [{"company": "C1"}]}),
    )?;
    assert_eq!(d.secret, None, "dokumen baru: kembali ke default");

    ctx.user = "auditor@example.com".into();
    d.secret = Some("approved".into());
    document::save(&mut ctx, &mut d)?;
    assert_eq!(d.secret.as_deref(), Some("approved"));

    ctx.user = WRITER.into();
    d.secret = Some("changed".into());
    d.title = Some("P".into());
    document::save(&mut ctx, &mut d)?;
    assert_eq!(d.secret.as_deref(), Some("approved"), "kembali ke nilai database");
    let meta = reg.get("Test Note")?;
    assert_eq!(permissions::permlevel_access(&mut ctx, meta, Perm::Write)?, [0]);
    Ok(())
}

#[test]
fn child_rows_follow_parent_permission() -> Result<()> {
    let reg = registry()?;
    let mut store = setup(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, WRITER);
    let d = note(&mut ctx, json!({"title": "Q", "items": [{"company": "C1"}]}))?;
    let item = ctx
        .store
        .find("Test Note Item", &[("parent", Value::from("Q"))])?
        .remove(0);
    assert!(has_permission(
        &mut ctx,
        "Test Note Item",
        Perm::Read,
        Some(&item)
    )?);
    assert!(
        !has_permission(&mut ctx, "Test Note Item", Perm::Read, None)?,
        "tanpa induk tidak bisa dicek"
    );
    ctx.user = WEB.into();
    assert!(!has_permission(
        &mut ctx,
        "Test Note Item",
        Perm::Read,
        Some(&item)
    )?);
    ctx.user = WRITER.into();
    permissions::check_doc(&mut ctx, &d, Perm::Write)?;
    ctx.user = WEB.into();
    assert_eq!(
        denied(ctx.with_flags(
            |f| f.ignore_permissions = false,
            |ctx| permissions::check_doc(ctx, &d, Perm::Read)
        )),
        "No permission for Test Note"
    );
    ctx.with_flags(
        |f| f.ignore_permissions = true,
        |ctx| permissions::check_doc(ctx, &d, Perm::Read),
    )
}
