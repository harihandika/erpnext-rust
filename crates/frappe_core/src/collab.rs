//! Komentar (FRM-09-001), penugasan ToDo, dan Tag (bagian FRM-09-002). Port dari
//! `core/doctype/comment`, `desk/doctype/todo`, `desk/form/assign_to.py`, dan `desk/doctype/tag`.
//!
//! Belum: notifikasi email/mention, realtime, Auto Repeat, "follow" dokumen.

use frappe_meta::DocTypeInfo;
use frappe_meta::serde_json::{self, Value, json};

use crate::context::Ctx;
use crate::doctypes::{ActivityLog, Comment, Tag, TagLink, ToDo};
use crate::document::{self, Controller};
use crate::permissions::{self, Perm};
use crate::store::{self, Row};
use crate::{Error, Result, sanitize, users};

impl Controller for ActivityLog {}
impl Controller for Tag {}
impl Controller for TagLink {}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `frappe.utils.get_fullname`.
pub fn fullname(ctx: &mut Ctx<'_>, user: &str) -> Result<String> {
    let row = store::get(ctx.store, "User", user)?.unwrap_or_default();
    let full = ["full_name", "first_name"]
        .iter()
        .map(|k| text(&row, k))
        .find(|v| !v.is_empty());
    Ok(full.unwrap_or(user).to_string())
}

/// Kolom JSON opsional (`_comments`, `_assign`) pada dokumen yang dirujuk. Single dan DocType yang tidak dikenal
/// dilewati.
fn has_optional_columns(ctx: &Ctx<'_>, doctype: &str) -> bool {
    ctx.registry
        .get(doctype)
        .is_ok_and(|m| !m.issingle && !m.istable && !m.is_virtual)
}

fn set_column(ctx: &mut Ctx<'_>, doctype: &str, name: &str, column: &str, value: String) -> Result<()> {
    if has_optional_columns(ctx, doctype) && store::get(ctx.store, doctype, name)?.is_some() {
        store::set_value(ctx.store, doctype, name, &[(column, Value::from(value))])?;
    }
    Ok(())
}

/// `_comments` induk: daftar `{"name": ...}` (maksimum 100), dipakai list view untuk jumlah komentar.
fn cache_comment(ctx: &mut Ctx<'_>, comment: &Comment, keep: bool) -> Result<()> {
    let (Some(doctype), Some(name)) = (&comment.reference_doctype, &comment.reference_name) else {
        return Ok(());
    };
    if !has_optional_columns(ctx, doctype) || comment.comment_type.as_deref() != Some("Comment") {
        return Ok(());
    }
    let row = store::get(ctx.store, doctype, name)?.unwrap_or_default();
    let mut list: Vec<Value> = serde_json::from_str(text(&row, "_comments")).unwrap_or_default();
    list.retain(|c| c.get("name").and_then(Value::as_str) != Some(comment.base.name.as_str()));
    if keep {
        list.push(json!({"name": comment.base.name}));
    }
    let skip = list.len().saturating_sub(100);
    let value = Value::Array(list.into_iter().skip(skip).collect()).to_string();
    set_column(ctx, doctype, name, "_comments", value)
}

impl Controller for Comment {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.comment_email.as_deref().is_none_or(str::is_empty) {
            let user = ctx.user.clone();
            self.comment_by = Some(fullname(ctx, &user)?);
            self.comment_email = Some(user);
        }
        if let Some(content) = &self.content {
            self.content = Some(sanitize::comment_html(content));
        }
        Ok(())
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        cache_comment(ctx, self, true)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        cache_comment(ctx, self, false)
    }
}

/// `doc.add_comment(comment_type, text)`: komentar pada dokumen, tanpa cek permission.
pub fn add_comment(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
    comment_type: &str,
    content: &str,
) -> Result<Comment> {
    let mut comment = Comment {
        comment_type: Some(comment_type.to_string()),
        reference_doctype: Some(doctype.to_string()),
        reference_name: Some(name.to_string()),
        content: Some(if content.is_empty() { comment_type } else { content }.to_string()),
        ..Comment::default()
    };
    ctx.with_flags(
        |f| f.ignore_permissions = true,
        |ctx| document::insert(ctx, &mut comment),
    )?;
    Ok(comment)
}

fn open_filters(doctype: &str, name: &str) -> [(&'static str, Value); 2] {
    [
        ("reference_type", Value::from(doctype)),
        ("reference_name", Value::from(name)),
    ]
}

/// Penerima tugas yang masih terbuka (`ToDo` berstatus selain Cancelled/Closed), urut terlama dulu.
pub fn assignees(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Vec<String>> {
    let mut rows = ctx.store.find(ToDo::DOCTYPE, &open_filters(doctype, name))?;
    rows.sort_by(|a, b| (text(a, "creation"), text(a, "name")).cmp(&(text(b, "creation"), text(b, "name"))));
    Ok(rows
        .iter()
        .filter(|r| {
            !matches!(text(r, "status"), "Cancelled" | "Closed") && !text(r, "allocated_to").is_empty()
        })
        .map(|r| text(r, "allocated_to").to_string())
        .collect())
}

/// `update_in_reference`: `_assign` dokumen mengikuti ToDo terbuka.
fn update_assign(ctx: &mut Ctx<'_>, todo: &ToDo, excluding: Option<&str>) -> Result<()> {
    let (Some(doctype), Some(name)) = (&todo.reference_type, &todo.reference_name) else {
        return Ok(());
    };
    let mut users = assignees(ctx, doctype, name)?;
    if let Some(gone) = excluding {
        if let Some(i) = users.iter().position(|u| u == gone) {
            users.remove(i);
        }
    }
    let value = if users.is_empty() {
        String::new()
    } else {
        Value::from(users).to_string()
    };
    set_column(ctx, doctype, name, "_assign", value)
}

impl Controller for ToDo {
    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let previous = document::previous(ctx, &*self)?;
        let allocated = self.allocated_to.clone().unwrap_or_default();
        let message = match &previous {
            None => {
                let by = self.assigned_by.clone().unwrap_or_default();
                let description = self.description.clone().unwrap_or_default();
                let by_name = fullname(ctx, &by)?;
                let text = if by == allocated {
                    format!("{by_name} self assigned this task: {description}")
                } else {
                    let to = fullname(ctx, &allocated)?;
                    format!("{by_name} assigned {to}: {description}")
                };
                Some(("Assigned", text))
            }
            Some(old) if old.status != self.status => {
                let user = ctx.user.clone();
                let me = fullname(ctx, &user)?;
                let text = if allocated == user {
                    format!("{me} removed their assignment.")
                } else {
                    let to = fullname(ctx, &allocated)?;
                    format!("Assignment of {to} removed by {me}")
                };
                Some(("Assignment Completed", text))
            }
            Some(_) => None,
        };
        if let (Some((kind, text)), Some(doctype), Some(name)) =
            (message, self.reference_type.clone(), self.reference_name.clone())
        {
            if ctx.registry.has(Comment::DOCTYPE) {
                add_comment(ctx, &doctype, &name, kind, &text)?;
            }
        }
        update_assign(ctx, self, None)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // Baris ini belum terhapus saat `on_trash`, jadi dikeluarkan dari daftar.
        let open = !matches!(self.status.as_deref(), Some("Cancelled" | "Closed"));
        let me = self.allocated_to.clone().filter(|_| open);
        update_assign(ctx, self, me.as_deref())
    }
}

/// Isian `assign_to.add` di luar daftar penerima.
#[derive(Debug, Clone, Default)]
pub struct Assignment {
    /// Deskripsi tugas; bawaan `Assignment for <doctype> <name>`.
    pub description: Option<String>,
    /// `Low`, `Medium` (bawaan), atau `High`.
    pub priority: Option<String>,
    /// Tanggal jatuh tempo; bawaan hari ini.
    pub date: Option<frappe_meta::chrono::NaiveDate>,
}

fn can_read(ctx: &mut Ctx<'_>, doctype: &str, name: &str, user: &str) -> Result<bool> {
    let row = store::get(ctx.store, doctype, name)?.ok_or_else(|| Error::not_found(doctype, name))?;
    let session = std::mem::replace(&mut ctx.user, user.to_string());
    let out = permissions::has_permission(ctx, doctype, Perm::Read, Some(&row));
    ctx.user = session;
    out
}

/// `frappe.desk.form.assign_to.add`: satu ToDo per penerima. Penerima yang sudah punya ToDo terbuka dilewati, dan
/// penerima tanpa hak baca diberi share. Mengembalikan penerima tugas saat ini.
pub fn assign(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
    to: &[&str],
    options: &Assignment,
) -> Result<Vec<String>> {
    ctx.transaction(|ctx| {
        if !ctx.flags.ignore_permissions {
            let row = store::get(ctx.store, doctype, name)?.ok_or_else(|| Error::not_found(doctype, name))?;
            permissions::check(ctx, doctype, Perm::Read, Some(&row))?;
        }
        for user in to {
            if assignees(ctx, doctype, name)?.iter().any(|u| u == user) {
                continue;
            }
            let mut todo = ToDo {
                allocated_to: Some((*user).to_string()),
                reference_type: Some(doctype.to_string()),
                reference_name: Some(name.to_string()),
                description: Some(
                    options
                        .description
                        .clone()
                        .filter(|d| !d.trim().is_empty())
                        .unwrap_or_else(|| format!("Assignment for {doctype} {name}")),
                ),
                priority: Some(options.priority.clone().unwrap_or_else(|| "Medium".into())),
                status: Some("Open".into()),
                date: Some(options.date.unwrap_or_else(|| ctx.now().date())),
                assigned_by: Some(ctx.user.clone()),
                ..ToDo::default()
            };
            ctx.with_flags(
                |f| f.ignore_permissions = true,
                |ctx| document::insert(ctx, &mut todo),
            )?;
            if !can_read(ctx, doctype, name, user)? {
                if ctx.permission.disable_document_sharing {
                    return Err(Error::validation(format!(
                        "User {user} is not permitted to access this document. As document sharing is disabled, \
                         please give them the required permissions before assigning."
                    )));
                }
                ctx.with_flags(
                    |f| f.ignore_permissions = true,
                    |ctx| users::add_share(ctx, doctype, name, Some(user), &[Perm::Read], false),
                )?;
            }
        }
        assignees(ctx, doctype, name)
    })
}

/// `assign_to.remove` (`Cancelled`) atau `assign_to.close` (`Closed`, hanya oleh penerimanya).
pub fn set_assignment_status(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
    user: &str,
    status: &str,
) -> Result<Vec<String>> {
    ctx.transaction(|ctx| {
        if status == "Closed" && user != ctx.user {
            return Err(Error::validation("Only the assignee can complete this to-do."));
        }
        let mut filters = open_filters(doctype, name).to_vec();
        filters.push(("allocated_to", Value::from(user)));
        let rows = ctx.store.find(ToDo::DOCTYPE, &filters)?;
        for row in rows.iter().filter(|r| text(r, "status") != status) {
            let todo_name = text(row, "name").to_string();
            let mut todo: ToDo = document::get(ctx, &todo_name)?;
            todo.status = Some(status.to_string());
            ctx.with_flags(
                |f| f.ignore_permissions = true,
                |ctx| document::save(ctx, &mut todo),
            )?;
        }
        assignees(ctx, doctype, name)
    })
}

fn tags_of(row: &Row) -> Vec<String> {
    text(row, "_user_tags")
        .split(',')
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

fn write_tags(ctx: &mut Ctx<'_>, doctype: &str, name: &str, tags: &[String]) -> Result<()> {
    let value: String = tags.iter().map(|t| format!(",{t}")).collect();
    set_column(ctx, doctype, name, "_user_tags", value)
}

fn tagged_row(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Row> {
    let row = store::get(ctx.store, doctype, name)?.ok_or_else(|| Error::not_found(doctype, name))?;
    if !ctx.flags.ignore_permissions {
        permissions::check(ctx, doctype, Perm::Write, Some(&row))?;
    }
    Ok(row)
}

/// `add_tag`: membuat Tag bila belum ada, lalu menempelkannya (nama tag tidak membedakan huruf besar).
pub fn add_tag(ctx: &mut Ctx<'_>, doctype: &str, name: &str, tag: &str) -> Result<String> {
    ctx.transaction(|ctx| {
        let row = tagged_row(ctx, doctype, name)?;
        let wanted = tag.trim().replace(',', "");
        if wanted.is_empty() {
            return Err(Error::validation("Tag is required"));
        }
        let stored = ctx.store.find(Tag::DOCTYPE, &[])?;
        let tag = match stored
            .iter()
            .map(|r| text(r, "name"))
            .find(|n| n.eq_ignore_ascii_case(&wanted))
        {
            Some(existing) => existing.to_string(),
            None => {
                let mut doc = Tag::default();
                doc.base.name = wanted.clone();
                ctx.with_flags(
                    |f| f.ignore_permissions = true,
                    |ctx| document::insert(ctx, &mut doc),
                )?;
                wanted
            }
        };
        let mut tags = tags_of(&row);
        if tags.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
            return Ok(tag);
        }
        tags.push(tag.clone());
        write_tags(ctx, doctype, name, &tags)?;
        let title_field = ctx.doctype(doctype)?.title_field.clone();
        let title = title_field.map_or_else(|| name.to_string(), |f| text(&row, &f).to_string());
        let mut link = TagLink {
            document_type: Some(doctype.to_string()),
            document_name: Some(name.to_string()),
            tag: Some(tag.clone()),
            title: Some(title),
            ..TagLink::default()
        };
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| document::insert(ctx, &mut link),
        )?;
        Ok(tag)
    })
}

/// `remove_tag`.
pub fn remove_tag(ctx: &mut Ctx<'_>, doctype: &str, name: &str, tag: &str) -> Result<()> {
    ctx.transaction(|ctx| {
        let row = tagged_row(ctx, doctype, name)?;
        let mut tags = tags_of(&row);
        tags.retain(|t| !t.eq_ignore_ascii_case(tag));
        write_tags(ctx, doctype, name, &tags)?;
        let filters = [
            ("document_type", Value::from(doctype)),
            ("document_name", Value::from(name)),
            ("tag", Value::from(tag)),
        ];
        ctx.store.delete(TagLink::DOCTYPE, &filters)?;
        Ok(())
    })
}
