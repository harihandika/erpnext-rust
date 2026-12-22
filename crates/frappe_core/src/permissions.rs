//! Permission (FRM-05). Port dari `frappe/permissions.py`, `frappe/share.py`, `get_user_permissions`
//! (`user_permission.py`), dan syarat permission `frappe.get_list` (`frappe/database/query.py`).
//!
//! Semua cek berlaku untuk pengguna `ctx.user`; `Administrator` selalu boleh, dan `ctx.flags.ignore_permissions`
//! mematikan cek di pipeline dokumen. Data yang dibaca: `Has Role`, `User.user_type`, `User Permission`, dan
//! `DocShare` (DocType-nya ada di [`crate::CORE_DOCTYPE_JSON`]).
//!
//! Beda dengan Python: belum ada cache per request, field `mask`, Custom DocPerm, dan permission type kustom. Syarat
//! list dievaluasi per baris di Rust, belum didorong ke SQL (menunggu query builder FRM-03-003).

use std::collections::{BTreeMap, HashMap};

use frappe_meta::serde_json::Value;
use frappe_meta::{DocField, DocPerm, DocType};

use crate::document::{self, Controller, to_row};
use crate::query::{self, StoreQuery};
use crate::store::{self, Filters, Row};
use crate::{Ctx, Error, Result, nestedset};

/// Pengguna super; semua cek permission dilewati.
pub const ADMINISTRATOR: &str = "Administrator";
/// Pengguna tamu dan role-nya.
pub const GUEST: &str = "Guest";
/// Role otomatis semua pengguna, termasuk pengguna website.
pub const ALL: &str = "All";
/// Role otomatis pengguna desk (`user_type` = System User).
pub const DESK_USER: &str = "Desk User";
const AUTOMATIC_ROLES: [&str; 4] = [GUEST, ALL, DESK_USER, ADMINISTRATOR];

/// Jenis permission (`std_rights`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[allow(missing_docs)]
pub enum Perm {
    Select,
    Read,
    Write,
    Create,
    Delete,
    Submit,
    Cancel,
    Amend,
    Print,
    Email,
    Report,
    Import,
    Export,
    Share,
}

impl Perm {
    /// Semua jenis, urut seperti `std_rights`.
    pub const ALL: [Perm; 14] = [
        Perm::Select,
        Perm::Read,
        Perm::Write,
        Perm::Create,
        Perm::Delete,
        Perm::Submit,
        Perm::Cancel,
        Perm::Amend,
        Perm::Print,
        Perm::Email,
        Perm::Report,
        Perm::Import,
        Perm::Export,
        Perm::Share,
    ];

    /// Nama kolom di DocPerm/DocShare, mis. `"read"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Perm::Select => "select",
            Perm::Read => "read",
            Perm::Write => "write",
            Perm::Create => "create",
            Perm::Delete => "delete",
            Perm::Submit => "submit",
            Perm::Cancel => "cancel",
            Perm::Amend => "amend",
            Perm::Print => "print",
            Perm::Email => "email",
            Perm::Report => "report",
            Perm::Import => "import",
            Perm::Export => "export",
            Perm::Share => "share",
        }
    }

    fn granted_by(self, p: &DocPerm) -> bool {
        match self {
            Perm::Select => p.select,
            Perm::Read => p.read,
            Perm::Write => p.write,
            Perm::Create => p.create,
            Perm::Delete => p.delete,
            Perm::Submit => p.submit,
            Perm::Cancel => p.cancel,
            Perm::Amend => p.amend,
            Perm::Print => p.print,
            Perm::Email => p.email,
            Perm::Report => p.report,
            Perm::Import => p.import,
            Perm::Export => p.export,
            Perm::Share => p.share,
        }
    }
}

/// Setting permission dari `System Settings`.
#[derive(Debug, Clone, Copy, Default)]
pub struct PermissionSettings {
    /// `apply_strict_user_permissions`: Link kosong ikut ditolak bila pengguna punya User Permission untuk
    /// DocType tujuannya.
    pub strict_user_permissions: bool,
    /// `disable_document_sharing`.
    pub disable_document_sharing: bool,
}

/// Hook `has_permission` app: dipanggil untuk cek per dokumen, hanya bisa menolak (`Ok(false)`).
pub type DocHook = fn(&mut Ctx<'_>, &Row, Perm) -> Result<bool>;
/// Pengganti `permission_query_conditions`: `Ok(false)` menyembunyikan baris dari [`get_list`].
pub type QueryHook = fn(&mut Ctx<'_>, &Row) -> Result<bool>;

type Grants = BTreeMap<Perm, bool>;

/// Hasil `get_role_permissions` untuk satu DocType.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RolePermissions {
    /// Permission per jenis.
    pub perms: Grants,
    /// Jenis yang hanya diberikan kepada pembuat dokumen (`if_owner`), beserta nilainya untuk dokumen ini.
    pub if_owner: Grants,
    /// Ada aturan `if_owner` yang berlaku untuk role pengguna.
    pub has_if_owner: bool,
}

impl RolePermissions {
    /// Permission `ptype` diberikan.
    pub fn get(&self, ptype: Perm) -> bool {
        self.perms.get(&ptype).copied().unwrap_or(false)
    }
}

/// Satu User Permission (`get_user_permissions`).
#[derive(Debug, Clone, PartialEq)]
pub struct UserPermission {
    /// Nama dokumen yang boleh diakses.
    pub doc: String,
    /// Hanya berlaku untuk DocType ini; kosong = semua DocType.
    pub applicable_for: String,
    /// Dipakai sebagai default.
    pub is_default: bool,
    /// Turunan pohon tidak ikut diizinkan.
    pub hide_descendants: bool,
}

/// User Permission pengguna per DocType yang dibatasi (`allow`).
pub type UserPermissions = HashMap<String, Vec<UserPermission>>;

fn text(row: &Row, key: &str) -> String {
    match row.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(v) => v.to_string(),
    }
}

fn flag(row: &Row, key: &str) -> bool {
    crate::num::cint(row.get(key).unwrap_or(&Value::Null), 0) != 0
}

fn allow_import(meta: &DocType) -> bool {
    meta.extra
        .get("allow_import")
        .is_some_and(|v| crate::num::cint(v, 0) != 0)
}

fn denied(msg: String) -> Error {
    Error::PermissionDenied(msg)
}

/// Role pengguna (`frappe.get_roles`), termasuk role otomatis `All`, `Guest`, dan `Desk User`.
pub fn roles(ctx: &mut Ctx<'_>, user: &str) -> Result<Vec<String>> {
    if user.is_empty() || user == GUEST {
        return Ok(vec![GUEST.into()]);
    }
    if user == ADMINISTRATOR {
        return Ok(ctx
            .store
            .find("Role", &[])?
            .iter()
            .map(|r| text(r, "name"))
            .collect());
    }
    let filters = [("parenttype", Value::from("User")), ("parent", Value::from(user))];
    let mut roles: Vec<String> = ctx
        .store
        .find("Has Role", &filters)?
        .iter()
        .map(|r| text(r, "role"))
        .filter(|r| !r.is_empty() && !AUTOMATIC_ROLES.contains(&r.as_str()))
        .collect();
    roles.extend([ALL.to_string(), GUEST.to_string()]);
    if is_system_user(ctx, user)? {
        roles.push(DESK_USER.into());
    }
    Ok(roles)
}

/// `user_type` pengguna adalah `System User`.
pub fn is_system_user(ctx: &mut Ctx<'_>, user: &str) -> Result<bool> {
    Ok(store::get(ctx.store, "User", user)?.is_some_and(|u| text(&u, "user_type") == "System User"))
}

/// `get_role_permissions`: permission level 0 dari role pengguna. `is_owner` mengisi nilai aturan `if_owner`.
pub fn role_permissions(ctx: &mut Ctx<'_>, meta: &DocType, is_owner: bool) -> Result<RolePermissions> {
    if ctx.user == ADMINISTRATOR {
        return Ok(RolePermissions {
            perms: Perm::ALL.iter().map(|p| (*p, true)).collect(),
            ..RolePermissions::default()
        });
    }
    let user = ctx.user.clone();
    let roles = roles(ctx, &user)?;
    let rules: Vec<&DocPerm> = meta
        .permissions
        .iter()
        .filter(|p| p.permlevel == 0 && roles.contains(&p.role))
        .collect();
    let mut out = RolePermissions {
        has_if_owner: rules.iter().any(|p| p.if_owner),
        ..RolePermissions::default()
    };
    for p in Perm::ALL {
        let granted = rules.iter().any(|r| p.granted_by(r));
        out.perms.insert(p, granted);
        let owner_only = !rules.iter().any(|r| p.granted_by(r) && !r.if_owner);
        if granted && out.has_if_owner && owner_only && p != Perm::Create {
            // Bukan pembuat: hanya boleh melihat list; dokumennya disaring per pembuat.
            out.if_owner.insert(p, is_owner);
            out.perms.insert(p, matches!(p, Perm::Select | Perm::Read));
        }
    }
    Ok(out)
}

/// `frappe.permissions.has_permission`: permission `ptype` atas DocType, atau atas dokumen `doc` bila diberikan
/// (ikut hook `has_permission`, aturan `if_owner`, User Permission, dan share). Child table dicek lewat induknya,
/// jadi `doc` wajib berisi `parenttype`/`parentfield`/`parent`.
pub fn has_permission(ctx: &mut Ctx<'_>, doctype: &str, ptype: Perm, doc: Option<&Row>) -> Result<bool> {
    allowed(ctx, doctype, ptype, doc, true)
}

fn allowed(ctx: &mut Ctx<'_>, doctype: &str, ptype: Perm, doc: Option<&Row>, shares: bool) -> Result<bool> {
    if ctx.user == ADMINISTRATOR {
        return Ok(true);
    }
    if ptype == Perm::Share && ctx.permission.disable_document_sharing {
        return Ok(false);
    }
    let meta = ctx.doctype(doctype)?;
    if meta.istable {
        return child_allowed(ctx, meta, ptype, doc);
    }
    let mut perm = match doc {
        Some(row) => doc_permissions(ctx, meta, row, ptype)?
            .get(&ptype)
            .copied()
            .unwrap_or(false),
        None if ptype == Perm::Submit && !meta.is_submittable => return Ok(false),
        None if ptype == Perm::Import && !allow_import(meta) => return Ok(false),
        None => role_permissions(ctx, meta, false)?.get(ptype),
    };
    if !perm && shares {
        perm = shared(ctx, doctype, ptype, doc)?;
    }
    if !perm && ptype == Perm::Select {
        perm = allowed(ctx, doctype, Perm::Read, doc, shares)?;
    }
    Ok(perm)
}

/// `has_child_permission`: baris anak mengikuti permission dokumen induknya.
fn child_allowed(ctx: &mut Ctx<'_>, meta: &DocType, ptype: Perm, doc: Option<&Row>) -> Result<bool> {
    let Some(row) = doc else { return Ok(false) };
    let parent_type = text(row, "parenttype");
    let Ok(parent_meta) = ctx.doctype(&parent_type) else {
        return Ok(false);
    };
    let parentfield = text(row, "parentfield");
    let level = parent_meta
        .table_fields()
        .find(|(f, child)| *child == meta.name && f.fieldname == parentfield)
        .map(|(f, _)| f.permlevel);
    let Some(level) = level.filter(|_| !parent_meta.istable) else {
        return Ok(false);
    };
    let level_ptype = if ptype == Perm::Select { Perm::Read } else { ptype };
    if level > 0 && !permlevel_access(ctx, parent_meta, level_ptype)?.contains(&level) {
        return Ok(false);
    }
    let parent = document::load(ctx, parent_meta, &text(row, "parent"))?;
    allowed(ctx, &parent_type, ptype, parent.as_ref(), true)
}

/// `get_doc_permissions`: permission efektif atas satu dokumen.
fn doc_permissions(ctx: &mut Ctx<'_>, meta: &DocType, row: &Row, ptype: Perm) -> Result<Grants> {
    let is_owner = text(row, "owner").to_lowercase() == ctx.user.to_lowercase();
    let registry = ctx.registry;
    for hook in registry.doc_hooks_for(&meta.name).into_iter().rev() {
        if !hook(ctx, row, ptype)? {
            return Ok(Grants::from([(ptype, false)]));
        }
    }
    let rp = role_permissions(ctx, meta, is_owner)?;
    let mut perms = rp.perms.clone();
    if !meta.is_submittable {
        perms.insert(Perm::Submit, false);
    }
    if !allow_import(meta) {
        perms.insert(Perm::Import, false);
    }
    if rp.has_if_owner {
        perms.extend(rp.if_owner.clone());
    }
    if !has_user_permission(ctx, meta, row, ptype)? {
        perms = Grants::new();
        if is_owner {
            perms = rp.if_owner;
            perms.insert(Perm::Create, false);
        }
    }
    Ok(perms)
}

/// `get_user_permissions`: User Permission `ctx.user`; turunan pohon ikut diizinkan kecuali `hide_descendants`.
pub fn user_permissions(ctx: &mut Ctx<'_>) -> Result<UserPermissions> {
    if ctx.flags.ignore_user_permissions {
        return Ok(Default::default());
    }
    let user = ctx.user.clone();
    let mut out = UserPermissions::new();
    if user.is_empty() || user == ADMINISTRATOR || user == GUEST {
        return Ok(out);
    }
    for up in ctx
        .store
        .find("User Permission", &[("user", Value::from(user.as_str()))])?
    {
        let allow = text(&up, "allow");
        let rule = UserPermission {
            doc: text(&up, "for_value"),
            applicable_for: text(&up, "applicable_for"),
            is_default: flag(&up, "is_default"),
            hide_descendants: flag(&up, "hide_descendants"),
        };
        let nested = ctx
            .registry
            .get(&allow)
            .is_ok_and(|m| m.field("lft").is_some() && m.field("rgt").is_some());
        let descendants = if nested && !rule.hide_descendants {
            or_empty(nestedset::descendants_of(ctx, &allow, &rule.doc))?
        } else {
            Vec::new()
        };
        let rules = out.entry(allow).or_default();
        rules.push(rule.clone());
        rules.extend(descendants.into_iter().map(|doc| UserPermission {
            doc,
            is_default: false,
            hide_descendants: false,
            ..rule.clone()
        }));
    }
    Ok(out)
}

/// Dokumen yang tidak ada dianggap tanpa leluhur/turunan, seperti `frappe.db.get_descendants`.
fn or_empty(found: Result<Vec<String>>) -> Result<Vec<String>> {
    match found {
        Err(Error::NotFound { .. }) => Ok(Vec::new()),
        other => other,
    }
}

/// `get_allowed_docs_for_doctype`.
fn allowed_docs(rules: &[UserPermission], doctype: &str) -> Vec<String> {
    rules
        .iter()
        .filter(|r| r.applicable_for.is_empty() || r.applicable_for == doctype)
        .map(|r| r.doc.clone())
        .collect()
}

/// `has_user_permission`: dokumen dan semua Link-nya (termasuk di baris anak) lolos User Permission.
fn has_user_permission(ctx: &mut Ctx<'_>, meta: &DocType, row: &Row, ptype: Perm) -> Result<bool> {
    let ups = user_permissions(ctx)?;
    if ups.is_empty() {
        return Ok(true);
    }
    let doctype = meta.name.as_str();
    let name = text(row, "name");
    let mut strict = !meta.issingle && ctx.permission.strict_user_permissions;
    if strict
        && matches!(ptype, Perm::Read | Perm::Write)
        && (name.is_empty() || store::get(ctx.store, doctype, &name)?.is_none())
    {
        strict = false; // dokumen lokal yang belum tersimpan
    }
    if let Some(own) = ups.get(doctype) {
        let allowed = allowed_docs(own, doctype);
        if !allowed.is_empty() {
            let permitted = if meta.is_tree && ptype == Perm::Create {
                let parent = text(row, &nestedset::parent_field(meta));
                let mut chain = Vec::new();
                if !parent.is_empty() {
                    chain.push(parent.clone());
                    chain.extend(or_empty(nestedset::ancestors_of(ctx, doctype, &parent))?);
                }
                chain.iter().any(|d| {
                    allowed.contains(d)
                        && own
                            .iter()
                            .rev()
                            .find(|u| u.doc == *d)
                            .is_some_and(|u| !u.hide_descendants)
                })
            } else {
                !name.is_empty() && allowed.contains(&name)
            };
            if !permitted {
                return Ok(false);
            }
        }
    }
    if !links_allowed(meta, row, &ups, doctype, strict) {
        return Ok(false);
    }
    for (field, child) in meta.table_fields() {
        let child_meta = ctx.doctype(child)?;
        let items = row.get(&field.fieldname).and_then(Value::as_array);
        for item in items.into_iter().flatten().filter_map(Value::as_object) {
            if !links_allowed(child_meta, item, &ups, doctype, strict) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Field Link yang terkena User Permission (`get_user_permission_link_fields`).
fn user_permission_links<'m>(
    meta: &'m DocType,
    ups: &UserPermissions,
) -> impl Iterator<Item = (&'m str, &'m str)> {
    meta.link_fields()
        .filter(|(f, target)| {
            !f.ignore_user_permissions && *target != "[Select]" && ups.contains_key(*target)
        })
        .map(|(f, target)| (f.fieldname.as_str(), target))
}

fn links_allowed(meta: &DocType, row: &Row, ups: &UserPermissions, doctype: &str, strict: bool) -> bool {
    user_permission_links(meta, ups).all(|(field, target)| {
        let value = text(row, field);
        if value.is_empty() && !strict {
            return true;
        }
        let allowed = ups
            .get(target)
            .map(|r| allowed_docs(r, doctype))
            .unwrap_or_default();
        allowed.is_empty() || allowed.contains(&value)
    })
}

const SHAREABLE: [Perm; 6] = [
    Perm::Read,
    Perm::Write,
    Perm::Share,
    Perm::Submit,
    Perm::Email,
    Perm::Print,
];

fn shared(ctx: &mut Ctx<'_>, doctype: &str, ptype: Perm, doc: Option<&Row>) -> Result<bool> {
    if !SHAREABLE.contains(&ptype) {
        return Ok(false);
    }
    let right = if matches!(ptype, Perm::Email | Perm::Print) {
        Perm::Read
    } else {
        ptype
    };
    let name = doc.map(|r| text(r, "name"));
    Ok(!shared_names(ctx, doctype, right, name.as_deref())?.is_empty())
}

/// `frappe.share.get_shared`: nama dokumen `doctype` yang dibagikan ke `ctx.user` (atau ke semua orang) dengan hak
/// `right`, opsional dibatasi ke satu `name`.
pub fn shared_names(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    right: Perm,
    name: Option<&str>,
) -> Result<Vec<String>> {
    let mut filters = vec![
        ("share_doctype", Value::from(doctype)),
        (right.as_str(), Value::from(1)),
    ];
    if let Some(name) = name {
        filters.push(("share_name", Value::from(name)));
    }
    let user = ctx.user.clone();
    Ok(ctx
        .store
        .find("DocShare", &filters)?
        .iter()
        .filter(|r| text(r, "user") == user || (user != GUEST && flag(r, "everyone")))
        .map(|r| text(r, "share_name"))
        .collect())
}

/// Level permission yang dapat diakses pengguna untuk `ptype` (`get_permlevel_access`), termasuk aturan `if_owner`.
pub fn permlevel_access(ctx: &mut Ctx<'_>, meta: &DocType, ptype: Perm) -> Result<Vec<i64>> {
    let user = ctx.user.clone();
    let roles = roles(ctx, &user)?;
    let mut levels = Vec::new();
    for p in meta
        .permissions
        .iter()
        .filter(|p| roles.contains(&p.role) && ptype.granted_by(p))
    {
        if !levels.contains(&p.permlevel) {
            levels.push(p.permlevel);
        }
    }
    Ok(levels)
}

/// Level `read` yang boleh dibaca user, atau `None` bila tidak ada yang perlu disaring: Administrator, atau semua
/// field DocType dan anaknya `permlevel` 0.
fn read_levels(ctx: &mut Ctx<'_>, meta: &DocType) -> Result<Option<Vec<i64>>> {
    if ctx.user == ADMINISTRATOR {
        return Ok(None);
    }
    let mut leveled = meta.fields.iter().any(|f| f.permlevel != 0);
    for (_, child) in meta.table_fields() {
        leveled |= ctx.doctype(child)?.fields.iter().any(|f| f.permlevel != 0);
    }
    if !leveled {
        return Ok(None);
    }
    permlevel_access(ctx, meta, Perm::Read).map(Some)
}

fn hidden(levels: &[i64], f: &DocField) -> bool {
    f.permlevel != 0 && !levels.contains(&f.permlevel)
}

/// `apply_fieldlevel_read_permissions`: hapus field yang `permlevel`-nya tidak boleh dibaca user, juga di baris
/// anak. Masking field (`mask_fields`) belum.
pub fn apply_fieldlevel_read_permissions(ctx: &mut Ctx<'_>, meta: &DocType, row: &mut Row) -> Result<()> {
    let Some(levels) = read_levels(ctx, meta)? else {
        return Ok(());
    };
    for f in meta.fields.iter().filter(|f| hidden(&levels, f)) {
        row.remove(&f.fieldname);
    }
    for (field, child) in meta.table_fields() {
        let child_meta = ctx.doctype(child)?;
        if let Some(Value::Array(items)) = row.get_mut(&field.fieldname) {
            for item in items.iter_mut().filter_map(Value::as_object_mut) {
                for f in child_meta.fields.iter().filter(|f| hidden(&levels, f)) {
                    item.remove(&f.fieldname);
                }
            }
        }
    }
    Ok(())
}

/// Field `meta` (tanpa baris anak) yang tidak boleh dibaca user karena `permlevel`.
pub fn unreadable_fields(ctx: &mut Ctx<'_>, meta: &DocType) -> Result<Vec<String>> {
    let Some(levels) = read_levels(ctx, meta)? else {
        return Ok(Vec::new());
    };
    Ok(meta
        .fields
        .iter()
        .filter(|f| hidden(&levels, f))
        .map(|f| f.fieldname.clone())
        .collect())
}

/// `frappe.has_permission(..., throw=True)`: [`Error::PermissionDenied`] "No permission for ...".
pub fn check(ctx: &mut Ctx<'_>, doctype: &str, ptype: Perm, doc: Option<&Row>) -> Result<()> {
    if has_permission(ctx, doctype, ptype, doc)? {
        return Ok(());
    }
    Err(denied(match doc {
        Some(row) => format!("No permission for {doctype} {}", text(row, "name")),
        None => format!("No permission for {doctype}"),
    }))
}

/// `doc.check_permission(ptype)`; dilewati bila `ctx.flags.ignore_permissions`.
pub fn check_doc<T: Controller>(ctx: &mut Ctx<'_>, doc: &T, ptype: Perm) -> Result<()> {
    check_row(ctx, ctx.doctype(T::DOCTYPE)?, &to_row(doc)?, ptype)
}

pub(crate) fn check_row(ctx: &mut Ctx<'_>, meta: &DocType, row: &Row, ptype: Perm) -> Result<()> {
    if ctx.flags.ignore_permissions || allowed(ctx, &meta.name, ptype, Some(row), true)? {
        return Ok(());
    }
    // `check_doctype_permission`: tanpa akses DocType sama sekali, pesannya umum.
    if !allowed(ctx, &meta.name, ptype, None, false)? {
        return Err(denied(format!("No permission for {}", meta.name)));
    }
    Err(denied(format!(
        "You need the '{}' permission on <strong>{}</strong> {} to perform this action.",
        ptype.as_str(),
        meta.name,
        text(row, "name")
    )))
}

fn insufficient(doctype: &str) -> Error {
    denied(format!("Insufficient Permission for <strong>{doctype}</strong>"))
}

/// Saringan baris untuk `frappe.get_list` (`add_permission_conditions`).
struct ListCheck {
    /// Tanpa role read/select: hanya dokumen yang di-share.
    shared_only: bool,
    shared: Vec<String>,
    owner_only: bool,
    conditions: Vec<(String, Vec<String>)>,
    hooks: Vec<QueryHook>,
}

impl ListCheck {
    fn apply(&self, ctx: &mut Ctx<'_>, rows: Vec<Row>) -> Result<Vec<Row>> {
        let shared = |row: &Row| self.shared.contains(&text(row, "name"));
        if self.shared_only {
            return Ok(rows.into_iter().filter(|r| shared(r)).collect());
        }
        let (user, strict) = (ctx.user.clone(), ctx.permission.strict_user_permissions);
        let mut out = Vec::new();
        for row in rows {
            let mut ok = (!self.owner_only || text(&row, "owner") == user)
                && self.conditions.iter().all(|(field, docs)| {
                    let v = text(&row, field);
                    (!strict && v.is_empty()) || docs.contains(&v)
                });
            for hook in &self.hooks {
                ok = ok && hook(ctx, &row)?;
            }
            if ok || shared(&row) {
                out.push(row);
            }
        }
        Ok(out)
    }
}

/// Aturan `add_permission_conditions` untuk `ctx.user`; `None` bila semua baris boleh dilihat.
fn list_check(ctx: &mut Ctx<'_>, doctype: &str) -> Result<Option<ListCheck>> {
    if !has_permission(ctx, doctype, Perm::Select, None)? {
        return Err(insufficient(doctype));
    }
    let meta = ctx.doctype(doctype)?;
    let rp = role_permissions(ctx, meta, false)?;
    let shared = shared_names(ctx, doctype, Perm::Read, None)?;
    if !(rp.get(Perm::Read) || rp.get(Perm::Select)) {
        if shared.is_empty() {
            return Err(insufficient(doctype));
        }
        return Ok(Some(ListCheck {
            shared_only: true,
            shared,
            owner_only: false,
            conditions: Vec::new(),
            hooks: Vec::new(),
        }));
    }
    let owner_only = requires_owner_constraint(&rp);
    let conditions = if owner_only {
        Vec::new()
    } else {
        list_conditions(ctx, meta)?
    };
    let hooks = ctx.registry.query_hooks_for(doctype);
    if !owner_only && conditions.is_empty() && hooks.is_empty() {
        return Ok(None);
    }
    Ok(Some(ListCheck {
        shared_only: false,
        shared,
        owner_only,
        conditions,
        hooks,
    }))
}

/// `frappe.get_list`: baris `doctype` yang cocok dengan `filters` dan boleh dilihat `ctx.user`, dengan aturan
/// `add_permission_conditions`: tanpa role read/select hanya dokumen yang di-share; selain itu (pembuat untuk
/// `if_owner` ATAU User Permission) DAN hook query, lalu dokumen yang di-share selalu ikut.
pub fn get_list(ctx: &mut Ctx<'_>, doctype: &str, filters: Filters<'_>) -> Result<Vec<Row>> {
    let check = list_check(ctx, doctype)?;
    let rows = ctx.store.find(doctype, filters)?;
    match check {
        None => Ok(rows),
        Some(check) => check.apply(ctx, rows),
    }
}

/// Seperti [`get_list`] untuk [`StoreQuery`]. Bila ada aturan baris, store dibaca tanpa `offset`/`limit`, disaring,
/// lalu baru dipotong, sehingga halaman tetap benar.
pub fn query_list(ctx: &mut Ctx<'_>, doctype: &str, query: &StoreQuery) -> Result<Vec<Row>> {
    match list_check(ctx, doctype)? {
        None => ctx.store.query(doctype, query),
        Some(check) => {
            let rows = ctx.store.query(doctype, &query.unpaged())?;
            let rows = check.apply(ctx, rows)?;
            Ok(query::page(rows, query.offset, query.limit))
        }
    }
}

/// `requires_owner_constraint`: read/select hanya ada lewat aturan `if_owner`.
fn requires_owner_constraint(rp: &RolePermissions) -> bool {
    rp.has_if_owner
        && !rp.if_owner.is_empty()
        && ![Perm::Select, Perm::Read]
            .iter()
            .any(|p| rp.get(*p) && !rp.if_owner.contains_key(p))
}

/// `get_user_permission_conditions`: per field (`name` dan Link) daftar nilai yang diizinkan.
fn list_conditions(ctx: &mut Ctx<'_>, meta: &DocType) -> Result<Vec<(String, Vec<String>)>> {
    let ups = user_permissions(ctx)?;
    if ups.is_empty() {
        return Ok(Vec::new());
    }
    let fields = std::iter::once(("name", meta.name.as_str())).chain(user_permission_links(meta, &ups));
    Ok(fields
        .filter_map(|(field, target)| {
            let docs = allowed_docs(ups.get(target)?, &meta.name);
            (!docs.is_empty()).then(|| (field.to_string(), docs))
        })
        .collect())
}
