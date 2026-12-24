//! Dokumen: trait [`Controller`] (FRM-04-001) dan pipeline insert/save/submit/cancel/delete/amend dalam satu
//! transaksi (FRM-04-002). Port dari `frappe/model/document.py`.
//!
//! Pipeline bekerja generik untuk semua DocType: struct hasil codegen diubah ke [`Row`], langkah standar
//! (default, timestamp, naming, validasi, tulis) dijalankan berdasarkan metadata, dan hook controller dipanggil
//! pada struct bertipe. Modul cukup menulis `impl Controller for X {}` lalu meng-override hook yang perlu.
//!
//! Permission (FRM-05) dicek di titik yang sama dengan Python: `create` saat insert, `write` saat save,
//! `submit`/`cancel` saat transisi docstatus (atas dokumen baru dan versi database), `delete` saat hapus, serta reset
//! field `permlevel` > 0 yang tidak boleh ditulis. Semua dilewati bila `ctx.flags.ignore_permissions`.
//!
//! Single DocType dibaca dan ditulis lewat [`crate::single`] (`tabSingles`), dengan alur hook yang sama.
//!
//! Setelah cancel dan sebelum hapus, back-link dicek ([`crate::links`]); perubahan dicatat di Version bila DocType
//! `track_changes` ([`crate::version`]).
//!
//! Belum: delete Single DocType, mengembalikan nomor series terakhir saat hapus (`revert_series_if_last`).

use frappe_meta::serde::Serialize;
use frappe_meta::serde::de::DeserializeOwned;
use frappe_meta::serde_json::{self, Value};
use frappe_meta::{DocStatus, DocType, DocTypeInfo, FieldType};

use crate::context::Ctx;
use crate::links::{self, LinkCheck};
use crate::permissions::{self, Perm};
use crate::store::{self, Row};
use crate::validate::{self, is_blank};
use crate::{Error, Result, files, naming, single, version};

macro_rules! hooks {
    ($($(#[$doc:meta])* $name:ident => $event:ident),* $(,)?) => {
        /// Nama event dokumen, sama dengan kunci `doc_events` di `hooks.py` ([`crate::Registry::doc_event`]).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[allow(missing_docs)]
        pub enum DocEvent {
            $($event),*
        }

        /// Hook dokumen, sama dengan method controller Python. Semua default kosong.
        pub trait Controller: DocTypeInfo + Serialize + DeserializeOwned {
            /// `doc.ignore_linked_doctypes`: DocType yang rujukannya diabaikan saat cek back-link pada cancel.
            fn ignore_linked_doctypes(&self) -> &[&str] {
                &[]
            }

            /// Sebelum Link dicek (pengganti override `_validate_links`), pada insert dan save.
            fn before_link_validation(&mut self) {}

            /// Sebelum rename ([`crate::rename`]); `Some(nama)` mengganti nama baru.
            fn before_rename(
                &mut self,
                _ctx: &mut Ctx<'_>,
                _old: &str,
                _new: &str,
                _merge: bool,
            ) -> Result<Option<String>> {
                Ok(None)
            }

            /// Setelah semua rujukan dipindah ke nama baru.
            fn after_rename(&mut self, _ctx: &mut Ctx<'_>, _old: &str, _new: &str, _merge: bool) -> Result<()> {
                Ok(())
            }

        $(
            $(#[$doc])*
            fn $name(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
                let _ = ctx;
                Ok(())
            }
        )*
        }

        fn method_for<T: Controller>(event: DocEvent) -> fn(&mut T, &mut Ctx<'_>) -> Result<()> {
            match event {
                $(DocEvent::$event => T::$name),*
            }
        }
    };
}

/// Handler `doc_events` lintas modul: menerima DocType dan dokumen sebagai [`Row`]; perubahan pada baris
/// diterapkan ke dokumen.
pub type DocEventHandler = fn(&mut Ctx<'_>, &str, &mut Row) -> Result<()>;

/// `run_method`: method controller, lalu handler `doc_events`.
fn run<T: Controller>(ctx: &mut Ctx<'_>, doc: &mut T, event: DocEvent) -> Result<()> {
    method_for::<T>(event)(doc, ctx)?;
    let handlers = ctx.registry.doc_events_for(T::DOCTYPE, event);
    if !handlers.is_empty() {
        let mut row = to_row(doc)?;
        for handler in handlers {
            handler(ctx, T::DOCTYPE, &mut row)?;
        }
        *doc = from_row(row)?;
    }
    Ok(())
}

hooks! {
        /// Dokumen baru, sebelum dinamai.
        before_insert => BeforeInsert,
        /// Sebelum aturan penamaan dijalankan.
        before_naming => BeforeNaming,
        /// Penamaan khusus: isi `self.base_mut().name`; bila tetap kosong, aturan `autoname` DocType dipakai.
        autoname => Autoname,
        /// Sebelum `validate` (save dan submit), juga saat `ignore_validate`.
        before_validate => BeforeValidate,
        /// Validasi bisnis (save dan submit).
        validate => Validate,
        /// Setelah `validate` saat save.
        before_save => BeforeSave,
        /// Setelah `validate` saat submit.
        before_submit => BeforeSubmit,
        /// Sebelum cancel.
        before_cancel => BeforeCancel,
        /// Sebelum menyimpan perubahan field `allow_on_submit`.
        before_update_after_submit => BeforeUpdateAfterSubmit,
        /// Setelah baris baru ditulis.
        after_insert => AfterInsert,
        /// Setelah save (juga dijalankan sebelum `on_submit`).
        on_update => OnUpdate,
        /// Setelah submit: posting GL/stok dilakukan di sini.
        on_submit => OnSubmit,
        /// Setelah cancel: posting dibalik di sini.
        on_cancel => OnCancel,
        /// Setelah update setelah submit.
        on_update_after_submit => OnUpdateAfterSubmit,
        /// Setelah setiap perubahan.
        on_change => OnChange,
        /// Sebelum dokumen dihapus.
        on_trash => OnTrash,
        /// Setelah dokumen dihapus.
        after_delete => AfterDelete,
}

/// Jenis penyimpanan (`doc._action`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Draft disimpan.
    Save,
    /// Draft di-submit.
    Submit,
    /// Dokumen submit dibatalkan.
    Cancel,
    /// Field `allow_on_submit` diubah.
    UpdateAfterSubmit,
}

/// Struct dokumen ke baris (dipakai crate modul untuk dokumen berbentuk JSON).
pub fn to_row<T: Serialize>(doc: &T) -> Result<Row> {
    match serde_json::to_value(doc)? {
        Value::Object(row) => Ok(row),
        _ => Err(Error::validation("document must serialize to an object")),
    }
}

/// Baris ke struct. Nilai NULL dibuang (juga di baris anak): bagi dokumen Frappe, field NULL sama dengan field
/// yang tidak ada. Dengan begitu kolom kosong dari database, mis. `_user_tags`, tidak muncul di `extra`, dan
/// dokumen sama persis di semua `Store`.
pub fn from_row<T: DeserializeOwned>(mut row: Row) -> Result<T> {
    row.retain(|_, v| !v.is_null());
    for v in row.values_mut() {
        if let Value::Array(children) = v {
            for child in children.iter_mut().filter_map(Value::as_object_mut) {
                child.retain(|_, v| !v.is_null());
            }
        }
    }
    Ok(serde_json::from_value(Value::Object(row))?)
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn docstatus(row: &Row) -> DocStatus {
    DocStatus::from_i64(row.get("docstatus").and_then(Value::as_i64).unwrap_or(0)).unwrap_or_default()
}

/// Transisi docstatus yang sah (`check_docstatus_transition`).
fn transition(meta: &DocType, from: Option<DocStatus>, to: DocStatus) -> Result<Action> {
    use DocStatus::{Cancelled, Draft, Submitted};
    if to != Draft && !meta.is_submittable {
        return Err(Error::validation(format!("{} is not submittable", meta.name)));
    }
    let from = from.unwrap_or(Draft);
    match (from, to) {
        (Draft, Draft) => Ok(Action::Save),
        (Draft, Submitted) => Ok(Action::Submit),
        (Submitted, Submitted) => Ok(Action::UpdateAfterSubmit),
        (Submitted, Cancelled) => Ok(Action::Cancel),
        (Cancelled, _) => Err(Error::validation("Cannot edit cancelled document")),
        (f, t) => Err(Error::validation_kind(
            "DocstatusTransitionError",
            format!("Cannot change docstatus from {} to {}", f.as_i64(), t.as_i64()),
        )),
    }
}

/// Nilai default satu field (`get_static_default_value` + default dinamis `Today`/`Now`/`__user`).
fn default_value(ctx: &Ctx<'_>, f: &frappe_meta::DocField) -> Option<Value> {
    let d = f.default.as_deref().unwrap_or("");
    let ft = &f.fieldtype;
    Some(match d {
        "" if *ft == FieldType::Select => {
            let opts = f
                .options
                .as_deref()
                .filter(|o| !matches!(*o, "" | "[Select]" | "[Select Doctype]"))?;
            Value::String(opts.split('\n').next().unwrap_or("").to_string())
        }
        "" => return None,
        "__user" | "_Login" => Value::String(ctx.user.clone()),
        "Today" | "__today" => Value::String(ctx.now().format("%Y-%m-%d").to_string()),
        "Now" | "now" if *ft == FieldType::Time => {
            Value::String(ctx.now().format("%H:%M:%S%.6f").to_string())
        }
        "Now" | "now" => Value::String(ctx.now().format("%Y-%m-%d %H:%M:%S%.6f").to_string()),
        _ if d.starts_with(':') || crate::schema::is_dynamic_default(d) => return None,
        _ if matches!(ft, FieldType::Check | FieldType::Int) => {
            Value::from(crate::num::cint(&Value::from(d), 0))
        }
        _ => Value::String(d.to_string()),
    })
}

/// Mengisi default untuk field yang masih null (`_set_defaults` / `update_if_missing`), termasuk baris anak.
pub(crate) fn apply_defaults(ctx: &Ctx<'_>, meta: &DocType, row: &mut Row) -> Result<()> {
    for f in meta.value_fields() {
        if !row.get(&f.fieldname).is_none_or(Value::is_null) {
            continue;
        }
        if let Some(v) = default_value(ctx, f) {
            row.insert(f.fieldname.clone(), v);
        }
    }
    for (field, child) in meta.table_fields() {
        let child_meta = ctx.doctype(child)?;
        if let Some(Value::Array(items)) = row.get_mut(&field.fieldname) {
            for item in items.iter_mut().filter_map(Value::as_object_mut) {
                apply_defaults(ctx, child_meta, item)?;
            }
        }
    }
    Ok(())
}

/// `set_user_and_timestamp` + `set_docstatus` + `set_parent_in_children` + nama dan `idx` baris anak.
fn stamp(ctx: &mut Ctx<'_>, meta: &DocType, row: &mut Row, is_new: bool) -> Result<()> {
    let now = Value::String(ctx.now().format("%Y-%m-%d %H:%M:%S%.6f").to_string());
    let user = Value::String(ctx.user.clone());
    row.insert("modified".into(), now.clone());
    row.insert("modified_by".into(), user.clone());
    if is_new {
        row.insert("creation".into(), now.clone());
        row.insert("owner".into(), user.clone());
    }
    let parent: Vec<(String, Value)> = ["name", "owner", "creation", "docstatus"]
        .iter()
        .map(|k| ((*k).to_string(), row.get(*k).cloned().unwrap_or(Value::Null)))
        .collect();
    for (field, child) in meta.table_fields() {
        let numbered = ctx.registry.get(child).is_ok_and(|c| {
            c.autoname
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case("autoincrement"))
        });
        let Some(Value::Array(items)) = row.get_mut(&field.fieldname) else {
            continue;
        };
        for (i, item) in items.iter_mut().filter_map(Value::as_object_mut).enumerate() {
            for (k, v) in &parent {
                match k.as_str() {
                    "name" => item.insert("parent".into(), v.clone()),
                    "docstatus" => item.insert(k.clone(), v.clone()),
                    _ if is_blank(item.get(k)) => item.insert(k.clone(), v.clone()),
                    _ => None,
                };
            }
            item.insert("modified".into(), now.clone());
            item.insert("modified_by".into(), user.clone());
            item.insert("parenttype".into(), Value::String(meta.name.clone()));
            item.insert("parentfield".into(), Value::String(field.fieldname.clone()));
            item.insert("idx".into(), Value::from(i + 1));
            // Nama bigint yang dikirim sebagai angka tetap dikenali sebagai baris yang sama.
            if let Some(Value::Number(n)) = item.get("name") {
                let text = n.to_string();
                item.insert("name".into(), Value::String(text));
            }
            if is_blank(item.get("name")) {
                let name = if numbered {
                    ctx.store.next_sequence(child)?.to_string()
                } else {
                    naming::hash_name(ctx.now())
                };
                item.insert("name".into(), Value::String(name));
            }
        }
    }
    Ok(())
}

/// Membaca dokumen beserta baris anaknya sebagai [`Row`]. Single DocType selalu ada (nama = DocType).
pub fn load(ctx: &mut Ctx<'_>, meta: &DocType, name: &str) -> Result<Option<Row>> {
    let row = if meta.issingle {
        Some(single::load_row(ctx, meta)?)
    } else {
        store::get(ctx.store, &meta.name, name)?
    };
    let Some(mut row) = row else {
        return Ok(None);
    };
    let name = text(&row, "name").to_string();
    for (field, child) in meta.table_fields() {
        let filters = [
            ("parent", Value::from(name.as_str())),
            ("parenttype", Value::from(meta.name.as_str())),
            ("parentfield", Value::from(field.fieldname.as_str())),
        ];
        let items = ctx.store.find(child, &filters)?;
        row.insert(
            field.fieldname.clone(),
            Value::Array(items.into_iter().map(Value::Object).collect()),
        );
    }
    Ok(Some(row))
}

/// Menulis induk dan menyinkronkan baris anak (update yang ada, insert yang baru, hapus yang hilang).
fn write(ctx: &mut Ctx<'_>, meta: &DocType, row: &Row, is_new: bool) -> Result<()> {
    let name = text(row, "name").to_string();
    let mut parent = row.clone();
    for (field, child) in meta.table_fields() {
        let items = parent.remove(&field.fieldname);
        let filters = [
            ("parent", Value::from(name.as_str())),
            ("parenttype", Value::from(meta.name.as_str())),
            ("parentfield", Value::from(field.fieldname.as_str())),
        ];
        let existing: Vec<String> = if is_new {
            Vec::new()
        } else {
            ctx.store
                .find(child, &filters)?
                .iter()
                .map(|r| text(r, "name").to_string())
                .collect()
        };
        let mut kept = Vec::new();
        for item in items.into_iter().flat_map(|v| match v {
            Value::Array(a) => a,
            _ => Vec::new(),
        }) {
            let Value::Object(item) = item else { continue };
            let child_name = text(&item, "name").to_string();
            if existing.contains(&child_name) {
                ctx.store.update(child, item)?;
            } else {
                ctx.store.insert(child, item)?;
            }
            kept.push(child_name);
        }
        for gone in existing.iter().filter(|n| !kept.contains(n)) {
            ctx.store.delete(child, &[("name", Value::from(gone.as_str()))])?;
        }
    }
    if meta.issingle {
        single::write_row(ctx.store, meta, &parent)
    } else if is_new {
        ctx.store.insert(&meta.name, parent)
    } else {
        ctx.store.update(&meta.name, parent)
    }
}

fn run_before<T: Controller>(ctx: &mut Ctx<'_>, doc: &mut T, action: Action) -> Result<()> {
    if matches!(action, Action::Save | Action::Submit) {
        run(ctx, doc, DocEvent::BeforeValidate)?;
    }
    if ctx.flags.ignore_validate {
        return Ok(());
    }
    match action {
        Action::Save => {
            run(ctx, doc, DocEvent::Validate)?;
            run(ctx, doc, DocEvent::BeforeSave)
        }
        Action::Submit => {
            run(ctx, doc, DocEvent::Validate)?;
            run(ctx, doc, DocEvent::BeforeSubmit)
        }
        Action::Cancel => run(ctx, doc, DocEvent::BeforeCancel),
        Action::UpdateAfterSubmit => run(ctx, doc, DocEvent::BeforeUpdateAfterSubmit),
    }
}

/// `run_post_save_methods`. `old` = versi sebelum disimpan (untuk amend: dokumen yang di-amend).
fn run_after<T: Controller>(
    ctx: &mut Ctx<'_>,
    meta: &DocType,
    doc: &mut T,
    action: Action,
    old: Option<Row>,
) -> Result<()> {
    match action {
        Action::Save => run(ctx, doc, DocEvent::OnUpdate)?,
        Action::Submit => {
            run(ctx, doc, DocEvent::OnUpdate)?;
            run(ctx, doc, DocEvent::OnSubmit)?;
        }
        Action::Cancel => {
            run(ctx, doc, DocEvent::OnCancel)?;
            // `check_no_back_links_exist`
            if !ctx.flags.ignore_links {
                let ignored: Vec<String> = doc
                    .ignore_linked_doctypes()
                    .iter()
                    .map(|s| (*s).to_string())
                    .collect();
                let ignored: Vec<&str> = ignored.iter().map(String::as_str).collect();
                links::check(ctx, meta, &doc.base().name, LinkCheck::Cancel, &ignored)?;
            }
        }
        Action::UpdateAfterSubmit => run(ctx, doc, DocEvent::OnUpdateAfterSubmit)?,
    }
    if let Some(old) = old {
        let row = to_row(doc)?;
        version::save(ctx, meta, &old, &row)?;
    }
    run(ctx, doc, DocEvent::OnChange)
}

/// `validate_higher_perm_levels`: field `permlevel` > 0 yang tidak boleh ditulis pengguna dikembalikan ke nilai
/// database (dokumen baru: ke default). Baris anak hanya dicek saat save.
fn reset_high_permlevel(ctx: &mut Ctx<'_>, meta: &DocType, row: &mut Row, prev: Option<&Row>) -> Result<()> {
    if ctx.flags.ignore_permissions || ctx.user == permissions::ADMINISTRATOR {
        return Ok(());
    }
    let access = permissions::permlevel_access(ctx, meta, Perm::Write)?;
    let locked = |m: &DocType| -> Vec<String> {
        m.value_fields()
            .filter(|f| f.permlevel > 0 && !access.contains(&f.permlevel))
            .map(|f| f.fieldname.clone())
            .collect()
    };
    let restore = |row: &mut Row, from: &Row, fields: &[String]| {
        for f in fields {
            match from.get(f) {
                Some(v) => row.insert(f.clone(), v.clone()),
                None => row.remove(f),
            };
        }
    };
    let fields = locked(meta);
    if !fields.is_empty() {
        let mut defaults = Row::new();
        if prev.is_none() {
            apply_defaults(ctx, meta, &mut defaults)?;
        }
        restore(row, prev.unwrap_or(&defaults), &fields);
    }
    let Some(prev) = prev else { return Ok(()) };
    for (field, child) in meta.table_fields() {
        let fields = locked(ctx.doctype(child)?);
        let old = prev.get(&field.fieldname).and_then(Value::as_array);
        let (Some(old), Some(Value::Array(items))) = (old, row.get_mut(&field.fieldname)) else {
            continue;
        };
        for item in items.iter_mut().filter_map(Value::as_object_mut) {
            let same = old
                .iter()
                .filter_map(Value::as_object)
                .find(|o| o.get("name") == item.get("name"));
            if let Some(o) = same.filter(|_| !fields.is_empty()) {
                restore(item, o, &fields);
            }
        }
    }
    Ok(())
}

fn check(ctx: &Ctx<'_>, meta: &DocType, row: &Row) -> Result<()> {
    if !ctx.flags.ignore_mandatory {
        validate::mandatory(ctx.registry, meta, row)?;
    }
    validate::values(ctx.registry, meta, row)
}

/// Dokumen baru dengan nilai default dari metadata (`frappe.new_doc`).
pub fn new_doc<T: Controller>(ctx: &Ctx<'_>) -> Result<T> {
    let mut row = Row::new();
    apply_defaults(ctx, ctx.doctype(T::DOCTYPE)?, &mut row)?;
    from_row(row)
}

/// Membaca dokumen (`frappe.get_doc`); [`Error::NotFound`] bila tidak ada.
pub fn get<T: Controller>(ctx: &mut Ctx<'_>, name: &str) -> Result<T> {
    let meta = ctx.doctype(T::DOCTYPE)?;
    load(ctx, meta, name)?
        .ok_or_else(|| Error::not_found(T::DOCTYPE, name))
        .and_then(from_row)
}

/// Menyisipkan dokumen baru (`doc.insert()`). `docstatus` 1 berarti langsung submit.
pub fn insert<T: Controller>(ctx: &mut Ctx<'_>, doc: &mut T) -> Result<()> {
    ctx.transaction(|ctx| insert_inner(ctx, doc))
}

fn insert_inner<T: Controller>(ctx: &mut Ctx<'_>, doc: &mut T) -> Result<()> {
    let meta = ctx.doctype(T::DOCTYPE)?;
    let mut row = to_row(doc)?;
    apply_defaults(ctx, meta, &mut row)?;
    stamp(ctx, meta, &mut row, true)?;
    permissions::check_row(ctx, meta, &row, Perm::Create)?;
    let action = transition(meta, None, docstatus(&row))?;
    if action == Action::Submit {
        permissions::check_row(ctx, meta, &row, Perm::Submit)?;
    }
    let mut prepared: T = from_row(row)?;
    prepared.before_link_validation();
    let mut row = to_row(&prepared)?;
    if !ctx.flags.ignore_links {
        validate::links(ctx, meta, &mut row, true)?;
    }
    *doc = from_row(row)?;
    run(ctx, doc, DocEvent::BeforeInsert)?;
    run(ctx, doc, DocEvent::BeforeNaming)?;
    let mut row = to_row(doc)?;
    if !naming::prepare(ctx, meta, &mut row)? {
        *doc = from_row(row)?;
        run(ctx, doc, DocEvent::Autoname)?;
        row = to_row(doc)?;
    }
    naming::finish(ctx, meta, &mut row)?;
    stamp(ctx, meta, &mut row, true)?;
    reset_high_permlevel(ctx, meta, &mut row, None)?;
    *doc = from_row(row)?;
    run_before(ctx, doc, action)?;
    let mut row = to_row(doc)?;
    stamp(ctx, meta, &mut row, true)?; // baris anak yang ditambahkan hook (setara `doc.append`)
    check(ctx, meta, &row)?;
    let amended_from = text(&row, "amended_from").to_string();
    if !amended_from.is_empty() {
        let prev = store::get(ctx.store, &meta.name, &amended_from)?;
        if prev.as_ref().map(docstatus) != Some(DocStatus::Cancelled) {
            return Err(Error::validation(format!(
                "{amended_from} cannot be amended because it is not cancelled. Please cancel the document before creating an amendment."
            )));
        }
    }
    validate::unique(ctx, meta, &row)?;
    write(ctx, meta, &row, true)?;
    *doc = from_row(row)?;
    run(ctx, doc, DocEvent::AfterInsert)?;
    let old = if amended_from.is_empty() || !meta.track_changes {
        None
    } else {
        load(ctx, meta, &amended_from)?
    };
    run_after(ctx, meta, doc, action, old)
}

/// Menyimpan dokumen (`doc.save()`): insert bila belum bernama, selain itu update dengan cek konflik
/// `modified` dan transisi docstatus.
pub fn save<T: Controller>(ctx: &mut Ctx<'_>, doc: &mut T) -> Result<()> {
    if doc.base().name.is_empty() {
        return insert(ctx, doc);
    }
    ctx.transaction(|ctx| {
        let key = (T::DOCTYPE.to_string(), doc.base().name.clone());
        // Hook bisa menyimpan dokumen yang sama secara bersarang; versi milik save luar dipulihkan sesudahnya.
        let outer = ctx.before_save.get(&key).cloned();
        let out = save_inner(ctx, doc, &key);
        match outer {
            Some(prev) => ctx.before_save.insert(key, prev),
            None => ctx.before_save.remove(&key),
        };
        out
    })
}

/// Versi database dokumen yang sedang disimpan (`doc.get_doc_before_save()`); `None` untuk dokumen baru.
/// Tersedia di semua hook selama `save`/`submit`/`cancel`.
pub fn previous<T: Controller>(ctx: &Ctx<'_>, doc: &T) -> Result<Option<T>> {
    let key = (T::DOCTYPE.to_string(), doc.base().name.clone());
    ctx.before_save.get(&key).cloned().map(from_row).transpose()
}

pub(crate) fn previous_row<T: Controller>(ctx: &Ctx<'_>, doc: &T) -> Option<Row> {
    ctx.before_save
        .get(&(T::DOCTYPE.to_string(), doc.base().name.clone()))
        .cloned()
}

/// Nilai field berubah dibanding versi database (`doc.has_value_changed`); selalu `true` untuk dokumen baru.
pub fn has_value_changed<T: Controller>(ctx: &Ctx<'_>, doc: &T, fieldname: &str) -> Result<bool> {
    let key = (T::DOCTYPE.to_string(), doc.base().name.clone());
    let Some(prev) = ctx.before_save.get(&key) else {
        return Ok(true);
    };
    Ok(prev.get(fieldname) != to_row(doc)?.get(fieldname))
}

fn save_inner<T: Controller>(ctx: &mut Ctx<'_>, doc: &mut T, key: &(String, String)) -> Result<()> {
    let meta = ctx.doctype(T::DOCTYPE)?;
    let mut row = to_row(doc)?;
    let name = text(&row, "name").to_string();
    apply_defaults(ctx, meta, &mut row)?;
    permissions::check_row(ctx, meta, &row, Perm::Write)?;
    // `load_doc_before_save`: `get_doc(..., for_update=True)` mengunci baris induk sampai commit, sehingga dua
    // penyimpanan serentak antre dan yang kedua kena `check_if_latest`.
    if !meta.issingle {
        store::lock(ctx.store, &meta.name, &name)?;
    }
    let prev = load(ctx, meta, &name)?.ok_or_else(|| Error::not_found(&meta.name, &name))?;
    // `check_if_latest`: kolom yang tidak ada sama dengan null (Single yang belum pernah disimpan).
    let modified = |r: &Row| r.get("modified").cloned().unwrap_or(Value::Null);
    if modified(&prev) != modified(&row) {
        return Err(Error::Conflict {
            doctype: meta.name.clone(),
            name,
        });
    }
    ctx.before_save.insert(key.clone(), prev.clone());
    let action = transition(meta, Some(docstatus(&prev)), docstatus(&row))?;
    let ptype = match action {
        Action::Submit | Action::UpdateAfterSubmit => Some(Perm::Submit),
        Action::Cancel => Some(Perm::Cancel),
        Action::Save => None,
    };
    if let Some(ptype) = ptype.filter(|_| !ctx.flags.ignore_permissions) {
        // `_check_transition_permission`: atas dokumen ini dan versi databasenya.
        permissions::check_row(ctx, meta, &row, ptype)?;
        permissions::check(ctx, &meta.name, ptype, Some(&prev))?;
    }
    stamp(ctx, meta, &mut row, false)?;
    reset_high_permlevel(ctx, meta, &mut row, Some(&prev))?;
    let mut prepared: T = from_row(row)?;
    prepared.before_link_validation();
    let mut row = to_row(&prepared)?;
    if action != Action::Cancel && !ctx.flags.ignore_links {
        validate::links(ctx, meta, &mut row, false)?;
    }
    *doc = from_row(row)?;
    run_before(ctx, doc, action)?;
    let mut row = to_row(doc)?;
    stamp(ctx, meta, &mut row, false)?;
    if action != Action::Cancel {
        check(ctx, meta, &row)?;
    }
    if action == Action::UpdateAfterSubmit {
        validate::update_after_submit(ctx.registry, meta, &prev, &row)?;
    }
    if action != Action::Cancel {
        validate::set_only_once(ctx.registry, meta, &prev, &row)?;
        validate::unique(ctx, meta, &row)?;
    }
    write(ctx, meta, &row, false)?;
    *doc = from_row(row)?;
    run_after(ctx, meta, doc, action, Some(prev))
}

/// Submit dokumen (`doc.submit()`).
pub fn submit<T: Controller>(ctx: &mut Ctx<'_>, doc: &mut T) -> Result<()> {
    doc.base_mut().docstatus = DocStatus::Submitted;
    save(ctx, doc)
}

/// Membatalkan dokumen (`doc.cancel()`).
pub fn cancel<T: Controller>(ctx: &mut Ctx<'_>, doc: &mut T) -> Result<()> {
    doc.base_mut().docstatus = DocStatus::Cancelled;
    save(ctx, doc)
}

/// Menghapus dokumen (`frappe.delete_doc`). Dokumen submit harus dibatalkan dulu.
pub fn delete<T: Controller>(ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
    delete_with::<T>(ctx, name, false)
}

/// `delete_doc(..., force=True)`: seperti [`delete`] tanpa cek back-link.
pub fn force_delete<T: Controller>(ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
    delete_with::<T>(ctx, name, true)
}

fn delete_with<T: Controller>(ctx: &mut Ctx<'_>, name: &str, force: bool) -> Result<()> {
    ctx.transaction(|ctx| {
        let meta = ctx.doctype(T::DOCTYPE)?;
        // `delete_doc`: `get_doc(doctype, name, for_update=True)`.
        if !meta.issingle {
            store::lock(ctx.store, &meta.name, name)?;
        }
        let mut doc: T = get(ctx, name)?;
        permissions::check_row(ctx, meta, &to_row(&doc)?, Perm::Delete)?;
        if doc.base().docstatus == DocStatus::Submitted {
            return Err(Error::validation(format!(
                "{} {name}: Submitted Record cannot be deleted. You must Cancel it first.",
                meta.name
            )));
        }
        run(ctx, &mut doc, DocEvent::OnTrash)?;
        run(ctx, &mut doc, DocEvent::OnChange)?;
        let linked = if force {
            Ok(())
        } else {
            links::check(ctx, meta, name, LinkCheck::Delete, &[])
        };
        if let Err(e) = linked {
            let can_disable = meta
                .fields
                .iter()
                .any(|f| f.fieldname == "enabled" || f.fieldname == "disabled");
            return Err(match e {
                Error::Validation { kind, .. } if can_disable && kind == "LinkExistsError" => {
                    Error::validation_kind(
                        "LinkExistsError",
                        format!("You can disable this {} instead of deleting it.", meta.name),
                    )
                }
                other => other,
            });
        }
        for (_, child) in meta.table_fields() {
            let filters = [
                ("parent", Value::from(name)),
                ("parenttype", Value::from(meta.name.as_str())),
            ];
            ctx.store.delete(child, &filters)?;
        }
        ctx.store.delete(&meta.name, &[("name", Value::from(name))])?;
        files::remove_all(ctx, &meta.name, name)?;
        // `delete_dynamic_links`: share dan riwayat dokumen ikut dihapus.
        for (table, type_field, name_field) in [
            ("DocShare", "share_doctype", "share_name"),
            ("Version", "ref_doctype", "docname"),
        ] {
            if ctx.registry.has(table) {
                let filters = [
                    (type_field, Value::from(meta.name.as_str())),
                    (name_field, Value::from(name)),
                ];
                ctx.store.delete(table, &filters)?;
            }
        }
        run(ctx, &mut doc, DocEvent::AfterDelete)
    })
}

/// Salinan untuk amend (`frappe.model.copy_doc(doc, from_amend=true)`): semua field disalin kecuali nama dan
/// field amend; kolom standar baru; `amended_from` diisi nama lama. Simpan hasilnya dengan [`insert`].
pub fn amend<T: Controller>(ctx: &Ctx<'_>, doc: &T) -> Result<T> {
    const NO_COPY: &[&str] = &["name", "amended_from", "amendment_date", "cancel_reason"];
    fn copy(ctx: &Ctx<'_>, meta: &DocType, src: &Row) -> Result<Row> {
        let mut out = Row::new();
        for f in meta
            .fields
            .iter()
            .filter(|f| !NO_COPY.contains(&f.fieldname.as_str()))
        {
            let Some(v) = src.get(&f.fieldname) else { continue };
            let v = match (f.fieldtype.is_table(), f.options.as_deref(), v) {
                (true, Some(child), Value::Array(items)) => {
                    let child_meta = ctx.doctype(child)?;
                    let rows: Result<Vec<Value>> = items
                        .iter()
                        .filter_map(Value::as_object)
                        .map(|r| copy(ctx, child_meta, r).map(Value::Object))
                        .collect();
                    Value::Array(rows?)
                }
                (false, ..) if f.fieldtype.stores_value() => v.clone(),
                _ => continue,
            };
            out.insert(f.fieldname.clone(), v);
        }
        Ok(out)
    }
    let mut row = copy(ctx, ctx.doctype(T::DOCTYPE)?, &to_row(doc)?)?;
    row.insert("amended_from".into(), Value::String(doc.base().name.clone()));
    from_row(row)
}
