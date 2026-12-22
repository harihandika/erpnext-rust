//! Lampiran file (FRM-09-003): DocType `File` dan penyimpanan di folder site. Port bagian penting dari
//! `frappe/core/doctype/file`.
//!
//! File publik disimpan di `<site>/public/files`, privat di `<site>/private/files`; `file_url` sama dengan
//! Frappe, jadi file yang dibuat Python terbaca di sini dan sebaliknya. Folder site diberikan lewat
//! [`crate::Ctx::site_path`]. Penghapusan dari disk dilakukan setelah transaksi disimpan, dan file yang ditulis
//! dihapus lagi bila transaksi dibatalkan.
//!
//! Belum: folder (Home/Attachments), thumbnail, hapus EXIF, penyimpanan objek (`File Blob`), URL jarak jauh
//! selain disimpan apa adanya, dan `protect_attached_files`.

use std::path::{Path, PathBuf};

use frappe_meta::DocTypeInfo;
use frappe_meta::serde_json::Value;

use crate::context::Ctx;
use crate::doctypes::File;
use crate::document::{self, Controller};
use crate::permissions::{self, Perm};
use crate::store;
use crate::{Error, Result, collab, naming, single};

/// `max_file_size` bawaan.
const DEFAULT_MAX_SIZE: i64 = 25 * 1024 * 1024;

/// Ekstensi yang dijalankan browser; tidak boleh diunggah sebagai file publik kecuali oleh System Manager.
const ACTIVE_CONTENT: &[&str] = &["html", "htm", "xhtml", "js", "mjs", "svg", "xml"];

/// Isian unggahan.
#[derive(Debug, Clone, Default)]
pub struct Upload<'a> {
    /// Nama file asli.
    pub file_name: &'a str,
    /// Isi.
    pub content: &'a [u8],
    /// File privat.
    pub is_private: bool,
    /// DocType dokumen yang dilampiri.
    pub attached_to_doctype: Option<&'a str>,
    /// Nama dokumen yang dilampiri.
    pub attached_to_name: Option<&'a str>,
    /// Field Attach.
    pub attached_to_field: Option<&'a str>,
}

/// Nama file tanpa bagian folder dan karakter kontrol.
fn clean_name(name: &str) -> Result<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = base
        .chars()
        .filter(|c| !c.is_control() && !"#?%".contains(*c))
        .collect();
    let clean = clean.trim().trim_start_matches('.').to_string();
    if clean.is_empty() || clean.chars().count() > 140 {
        return Err(Error::validation(format!("Invalid file name: {name}")));
    }
    Ok(clean)
}

fn folder(is_private: bool) -> (&'static str, &'static str) {
    if is_private {
        ("private/files", "/private/files/")
    } else {
        ("public/files", "/files/")
    }
}

/// Path di disk untuk `file_url` lokal; `None` untuk URL jarak jauh. Menolak path yang keluar dari folder file.
pub fn disk_path(site: &Path, file_url: &str) -> Result<Option<PathBuf>> {
    for is_private in [true, false] {
        let (dir, prefix) = folder(is_private);
        if let Some(name) = file_url.strip_prefix(prefix) {
            if name.is_empty() || name.contains(['/', '\\']) || name == "." || name == ".." {
                return Err(Error::validation(format!(
                    "The File URL you've entered is incorrect: {file_url}"
                )));
            }
            return Ok(Some(site.join(dir).join(name)));
        }
    }
    if file_url.starts_with("http://") || file_url.starts_with("https://") {
        return Ok(None);
    }
    Err(Error::validation(format!(
        "URL must start with http:// or https://, /files/ or /private/files/: {file_url}"
    )))
}

fn site_path(ctx: &Ctx<'_>) -> Result<PathBuf> {
    ctx.site_path
        .clone()
        .ok_or_else(|| Error::validation("Site folder is not configured for file storage"))
}

fn io_error(path: &Path, e: &std::io::Error) -> Error {
    Error::Database(format!("file {}: {e}", path.display()))
}

/// `frappe.generate_hash(length)`.
fn suffix(ctx: &Ctx<'_>, length: usize) -> String {
    naming::hash_name(ctx.now()).chars().rev().take(length).collect()
}

fn max_size(ctx: &mut Ctx<'_>) -> Result<i64> {
    let known = ctx
        .registry
        .get("System Settings")
        .is_ok_and(|m| m.fields.iter().any(|f| f.fieldname == "max_file_size"));
    let set = if known {
        crate::num::cint(&single::get_value(ctx, "System Settings", "max_file_size")?, 0)
    } else {
        0
    };
    Ok(if set > 0 { set } else { DEFAULT_MAX_SIZE })
}

impl Controller for File {
    fn before_insert(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.attached_to_name.as_deref().is_none_or(str::is_empty) {
            self.attached_to_doctype = None;
            self.attached_to_field = None;
        }
        let url = self.file_url.clone().unwrap_or_default();
        if url.starts_with("/private") {
            self.is_private = true;
        }
        if self.file_name.as_deref().is_none_or(str::is_empty) {
            if url.is_empty() {
                return Err(Error::validation(
                    "Fields `file_name` or `file_url` must be set for File",
                ));
            }
            let last = url
                .rsplit('/')
                .next()
                .unwrap_or("")
                .split('?')
                .next()
                .unwrap_or("");
            self.file_name = Some(clean_name(last)?);
        }
        // `validate_attachment_limit`
        if let (Some(doctype), Some(name)) = (&self.attached_to_doctype, &self.attached_to_name) {
            let limit = ctx
                .registry
                .get(doctype)
                .ok()
                .and_then(|m| m.extra.get("max_attachments"))
                .map_or(0, |v| crate::num::cint(v, 0));
            if limit > 0 {
                let filters = [
                    ("attached_to_doctype", Value::from(doctype.as_str())),
                    ("attached_to_name", Value::from(name.as_str())),
                ];
                if i64::try_from(ctx.store.find(Self::DOCTYPE, &filters)?.len()).unwrap_or(i64::MAX) >= limit
                {
                    return Err(Error::validation_kind(
                        "AttachmentLimitReached",
                        format!("Maximum Attachment Limit of {limit} has been reached for {doctype} {name}."),
                    ));
                }
            }
        }
        Ok(())
    }

    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        let url = self.file_url.clone().unwrap_or_default();
        if !url.is_empty() {
            disk_path(Path::new(""), &url)?;
        }
        Ok(())
    }

    fn after_insert(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        attachment_comment(ctx, self, "Attachment")
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let url = self.file_url.clone().unwrap_or_default();
        if !url.is_empty() && ctx.site_path.is_some() {
            let others = ctx
                .store
                .find(Self::DOCTYPE, &[("file_url", Value::from(url.as_str()))])?;
            let shared = others
                .iter()
                .any(|r| r.get("name").and_then(Value::as_str) != Some(self.base.name.as_str()));
            if let Some(path) = disk_path(&site_path(ctx)?, &url)?.filter(|_| !shared) {
                ctx.after_commit(move || {
                    if let Err(e) = std::fs::remove_file(&path) {
                        tracing::warn!(path = %path.display(), error = %e, "file tidak terhapus");
                    }
                });
            }
        }
        attachment_comment(ctx, self, "Attachment Removed")
    }
}

fn attachment_comment(ctx: &mut Ctx<'_>, file: &File, kind: &str) -> Result<()> {
    let (Some(doctype), Some(name)) = (&file.attached_to_doctype, &file.attached_to_name) else {
        return Ok(());
    };
    if !ctx.registry.has("Comment") || store::get(ctx.store, doctype, name)?.is_none() {
        return Ok(());
    }
    let label = file.file_name.clone().unwrap_or_default().replace('<', "&lt;");
    collab::add_comment(ctx, doctype, name, kind, &label).map(drop)
}

/// Unggah file: simpan ke disk (isi yang sama memakai `file_url` yang sudah ada) lalu buat dokumen `File`.
/// Melampirkan ke dokumen butuh hak tulis atas dokumen itu.
pub fn upload(ctx: &mut Ctx<'_>, upload: &Upload<'_>) -> Result<File> {
    let file_name = clean_name(upload.file_name)?;
    ctx.transaction(|ctx| {
        if let (Some(doctype), Some(name)) = (upload.attached_to_doctype, upload.attached_to_name) {
            if !ctx.flags.ignore_permissions {
                let row =
                    store::get(ctx.store, doctype, name)?.ok_or_else(|| Error::not_found(doctype, name))?;
                permissions::check(ctx, doctype, Perm::Write, Some(&row))?;
            }
        }
        let size = i64::try_from(upload.content.len()).unwrap_or(i64::MAX);
        let max = max_size(ctx)?;
        if size > max {
            return Err(Error::validation_kind(
                "MaxFileSizeReachedError",
                format!(
                    "File size exceeded the maximum allowed size of {} MB",
                    max / 1_048_576
                ),
            ));
        }
        let extension = file_name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
        if !upload.is_private && extension.as_deref().is_some_and(|e| ACTIVE_CONTENT.contains(&e)) {
            let user = ctx.user.clone();
            let manager = user == permissions::ADMINISTRATOR
                || permissions::roles(ctx, &user)?
                    .iter()
                    .any(|r| r == "System Manager");
            if !manager {
                return Err(Error::PermissionDenied(
                    "Only System Manager can upload public files with executable content".into(),
                ));
            }
        }

        let hash = format!("{:x}", md5::compute(upload.content));
        let site = site_path(ctx)?;
        let (dir, prefix) = folder(upload.is_private);
        let same = ctx
            .store
            .find(File::DOCTYPE, &[("content_hash", Value::from(hash.as_str()))])?
            .iter()
            .filter_map(|r| r.get("file_url").and_then(Value::as_str))
            .filter(|url| url.starts_with(prefix))
            .find(|url| matches!(disk_path(&site, url), Ok(Some(p)) if p.is_file()))
            .map(str::to_string);
        let file_url = match same {
            Some(url) => url,
            None => {
                let base = site.join(dir);
                std::fs::create_dir_all(&base).map_err(|e| io_error(&base, &e))?;
                let mut stored = file_name.clone();
                while base.join(&stored).exists() {
                    let (stem, ext) = file_name
                        .rsplit_once('.')
                        .map_or((file_name.as_str(), String::new()), |(s, e)| (s, format!(".{e}")));
                    stored = format!("{stem}{}{ext}", suffix(ctx, 6));
                }
                let path = base.join(&stored);
                std::fs::write(&path, upload.content).map_err(|e| io_error(&path, &e))?;
                let written = path.clone();
                ctx.after_rollback(move || {
                    let _ = std::fs::remove_file(written);
                });
                format!("{prefix}{stored}")
            }
        };
        let mut file = File {
            file_name: Some(file_name.clone()),
            file_url: Some(file_url),
            is_private: upload.is_private,
            content_hash: Some(hash),
            file_size: size,
            attached_to_doctype: upload.attached_to_doctype.map(str::to_string),
            attached_to_name: upload.attached_to_name.map(str::to_string),
            attached_to_field: upload.attached_to_field.map(str::to_string),
            ..File::default()
        };
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| document::insert(ctx, &mut file),
        )?;
        Ok(file)
    })
}

/// Hak baca file: publik, pemilik, System Manager, atau bisa membaca dokumen yang dilampiri.
pub fn has_read_access(ctx: &mut Ctx<'_>, file: &File) -> Result<bool> {
    let user = ctx.user.clone();
    if !file.is_private || user == permissions::ADMINISTRATOR {
        return Ok(true);
    }
    if user == permissions::GUEST {
        return Ok(false);
    }
    if file.base.owner.as_deref() == Some(user.as_str())
        || permissions::roles(ctx, &user)?
            .iter()
            .any(|r| r == "System Manager")
    {
        return Ok(true);
    }
    let (Some(doctype), Some(name)) = (&file.attached_to_doctype, &file.attached_to_name) else {
        return Ok(false);
    };
    let Some(row) = store::get(ctx.store, doctype, name)? else {
        return Ok(false);
    };
    permissions::has_permission(ctx, doctype, Perm::Read, Some(&row))
}

/// Isi file `name` setelah cek hak baca.
pub fn read(ctx: &mut Ctx<'_>, name: &str) -> Result<(File, Vec<u8>)> {
    let file: File = document::get(ctx, name)?;
    if !has_read_access(ctx, &file)? {
        return Err(Error::PermissionDenied(format!("No permission for File {name}")));
    }
    let url = file.file_url.clone().unwrap_or_default();
    let path = disk_path(&site_path(ctx)?, &url)?
        .ok_or_else(|| Error::validation(format!("{url} is a remote file")))?;
    let content = std::fs::read(&path).map_err(|e| io_error(&path, &e))?;
    Ok((file, content))
}

/// `remove_all`: hapus semua lampiran dokumen (dipanggil saat dokumen dihapus).
pub(crate) fn remove_all(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<()> {
    if !ctx.registry.has(File::DOCTYPE) {
        return Ok(());
    }
    let filters = [
        ("attached_to_doctype", Value::from(doctype)),
        ("attached_to_name", Value::from(name)),
    ];
    let names: Vec<String> = ctx
        .store
        .find(File::DOCTYPE, &filters)?
        .iter()
        .filter_map(|r| r.get("name").and_then(Value::as_str).map(str::to_string))
        .collect();
    for file in names {
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| document::force_delete::<File>(ctx, &file),
        )?;
    }
    Ok(())
}
