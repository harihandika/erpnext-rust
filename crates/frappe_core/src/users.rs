//! Penulis data permission: pengguna, role, User Permission, dan share. DocType-nya ada di
//! [`crate::CORE_DOCTYPE_JSON`]. Controller User lengkap (password, sesi, token API) masih bagian FRM-05-001.

use frappe_meta::serde_json::Value;

use crate::permissions::{self, Perm};
use crate::store::{self, Row};
use crate::{Ctx, Error, Result, naming};

/// Menyisipkan baris apa adanya (tanpa controller) dengan kolom standar diisi, seperti `db_insert`.
pub(crate) fn insert_raw(ctx: &mut Ctx<'_>, doctype: &str, mut row: Row) -> Result<String> {
    let now = Value::String(ctx.now().format("%Y-%m-%d %H:%M:%S%.6f").to_string());
    let user = Value::String(ctx.user.clone());
    if row.get("name").and_then(Value::as_str).is_none_or(str::is_empty) {
        row.insert("name".into(), Value::String(naming::hash_name(ctx.now())));
    }
    let name = row["name"].as_str().unwrap_or_default().to_string();
    for (k, v) in [
        ("owner", &user),
        ("modified_by", &user),
        ("creation", &now),
        ("modified", &now),
    ] {
        row.entry(k).or_insert_with(|| v.clone());
    }
    row.entry("docstatus").or_insert(Value::from(0));
    ctx.store.insert(doctype, row)?;
    Ok(name)
}

fn object(v: Value) -> Row {
    match v {
        Value::Object(row) => row,
        _ => Row::new(),
    }
}

/// Pengguna `email` dengan `roles` (setara `User.insert` + `add_roles`). `user_type` mengikuti `set_system_user`:
/// System User bila salah satu role-nya punya `desk_access`, selain itu Website User.
pub fn add_user(ctx: &mut Ctx<'_>, email: &str, first_name: &str, roles: &[&str]) -> Result<()> {
    let mut desk = false;
    for role in roles {
        desk |= store::get(ctx.store, "Role", role)?
            .is_some_and(|r| crate::num::cint(r.get("desk_access").unwrap_or(&Value::Null), 0) != 0);
    }
    let user_type = if desk { "System User" } else { "Website User" };
    let user = frappe_meta::serde_json::json!({"name": email, "email": email, "first_name": first_name,
        "full_name": first_name, "enabled": 1, "user_type": user_type});
    insert_raw(ctx, "User", object(user))?;
    for (i, role) in roles.iter().enumerate() {
        let row = frappe_meta::serde_json::json!({"parent": email, "parenttype": "User", "parentfield": "roles",
            "idx": i + 1, "role": role});
        insert_raw(ctx, "Has Role", object(row))?;
    }
    Ok(())
}

/// `user.add_roles(*roles)`: role yang belum dimiliki ditambahkan; `user_type` menjadi System User bila salah
/// satunya punya `desk_access`. Izin menulis User diperiksa pemanggil.
pub fn add_roles(ctx: &mut Ctx<'_>, user: &str, roles: &[&str]) -> Result<()> {
    if store::get(ctx.store, "User", user)?.is_none() {
        return Err(Error::not_found("User", user));
    }
    let existing = ctx.store.find(
        "Has Role",
        &[("parent", Value::from(user)), ("parenttype", Value::from("User"))],
    )?;
    let mut index = existing.len();
    let mut desk = false;
    for role in roles {
        if existing
            .iter()
            .any(|r| r.get("role").and_then(Value::as_str) == Some(*role))
        {
            continue;
        }
        index += 1;
        let row = frappe_meta::serde_json::json!({"parent": user, "parenttype": "User", "parentfield": "roles",
            "idx": index, "role": role});
        insert_raw(ctx, "Has Role", object(row))?;
        desk |= store::get(ctx.store, "Role", role)?
            .is_some_and(|r| crate::num::cint(r.get("desk_access").unwrap_or(&Value::Null), 0) != 0);
    }
    if desk {
        store::set_value(
            ctx.store,
            "User",
            user,
            &[("user_type", Value::from("System User"))],
        )?;
    }
    Ok(())
}

/// Role baru (`Role.insert`), mis. untuk data setup dan tes.
pub fn add_role(ctx: &mut Ctx<'_>, role: &str, desk_access: bool) -> Result<()> {
    let row = frappe_meta::serde_json::json!({"name": role, "role_name": role, "desk_access": i64::from(desk_access)});
    insert_raw(ctx, "Role", object(row)).map(drop)
}

/// `frappe.permissions.add_user_permission`: batasi `user` ke dokumen `allow`/`for_value`. Tidak menambah duplikat.
pub fn add_user_permission(
    ctx: &mut Ctx<'_>,
    allow: &str,
    for_value: &str,
    user: &str,
    applicable_for: Option<&str>,
    hide_descendants: bool,
) -> Result<()> {
    let filters = [
        ("user", Value::from(user)),
        ("allow", Value::from(allow)),
        ("for_value", Value::from(for_value)),
    ];
    let exists = ctx.store.find("User Permission", &filters)?.iter().any(|r| {
        r.get("applicable_for")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            == applicable_for
    });
    if exists {
        return Ok(());
    }
    if store::get(ctx.store, allow, for_value)?.is_none() {
        return Err(Error::not_found(allow, for_value));
    }
    let row = frappe_meta::serde_json::json!({"user": user, "allow": allow, "for_value": for_value, "is_default": 0,
        "applicable_for": applicable_for, "apply_to_all_doctypes": i64::from(applicable_for.is_none()),
        "hide_descendants": i64::from(hide_descendants)});
    insert_raw(ctx, "User Permission", object(row)).map(drop)
}

/// `frappe.share.add_docshare`: bagikan dokumen ke `user` (`None` + `everyone` = semua orang). `read` selalu
/// diberikan; `rights` menambah `write`/`submit`/`share`. Pembagi harus punya permission share atas dokumen.
pub fn add_share(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
    user: Option<&str>,
    rights: &[Perm],
    everyone: bool,
) -> Result<()> {
    let doc = store::get(ctx.store, doctype, name)?.ok_or_else(|| Error::not_found(doctype, name))?;
    if !ctx.flags.ignore_permissions && !permissions::has_permission(ctx, doctype, Perm::Share, Some(&doc))? {
        return Err(Error::PermissionDenied(format!(
            "No permission to share {doctype} {name}"
        )));
    }
    let mut row = Row::new();
    for p in [Perm::Read, Perm::Write, Perm::Submit, Perm::Share] {
        row.insert(
            p.as_str().into(),
            Value::from(i64::from(p == Perm::Read || rights.contains(&p))),
        );
    }
    let mut filters = vec![
        ("share_doctype", Value::from(doctype)),
        ("share_name", Value::from(name)),
    ];
    match user {
        Some(user) if !everyone => filters.push(("user", Value::from(user))),
        _ => filters.push(("everyone", Value::from(1))),
    }
    if let Some(existing) = ctx.store.find("DocShare", &filters)?.into_iter().next() {
        row.insert("name".into(), existing["name"].clone());
        return ctx.store.update("DocShare", row);
    }
    row.extend(filters.into_iter().map(|(k, v)| (k.to_string(), v)));
    row.insert("everyone".into(), Value::from(i64::from(everyone)));
    row.insert("user".into(), user.map_or(Value::Null, Value::from));
    insert_raw(ctx, "DocShare", row).map(drop)
}

/// `frappe.utils.get_user_by_email`: nama User dengan email itu.
pub fn user_by_email(ctx: &mut Ctx<'_>, email: &str) -> Result<Option<String>> {
    Ok(ctx
        .store
        .find("User", &[("email", frappe_meta::serde_json::Value::from(email))])?
        .first()
        .and_then(|r| r.get("name"))
        .and_then(|v| v.as_str())
        .map(str::to_string))
}
