//! Lampiran file (FRM-09-003).

use std::path::PathBuf;

use frappe_core::doctypes::{File, Gender};
use frappe_core::files::{self, Upload};
use frappe_core::meta::serde_json::json;
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Error, Registry, Result, builtin, document, test_store, users};

struct Site(PathBuf);

impl Drop for Site {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn site(name: &str) -> Site {
    Site(std::env::temp_dir().join(format!("frappe_files_{name}_{}", std::process::id())))
}

#[test]
fn upload_dedup_permissions_and_delete() -> Result<()> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    let mut store = test_store(&reg)?;
    let dir = site("upload");
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.site_path = Some(dir.0.clone());
    users::add_user(&mut ctx, "budi@example.com", "Budi", &[])?;
    let mut g: Gender = document::new_doc(&ctx)?;
    g.gender = Some("Other".into());
    document::insert(&mut ctx, &mut g)?;

    let note = Upload {
        file_name: "../../etc/catatan.txt",
        content: b"halo",
        is_private: true,
        attached_to_doctype: Some("Gender"),
        attached_to_name: Some("Other"),
        ..Upload::default()
    };
    let first = files::upload(&mut ctx, &note)?;
    assert_eq!(first.file_name.as_deref(), Some("catatan.txt"));
    assert_eq!(first.file_url.as_deref(), Some("/private/files/catatan.txt"));
    assert_eq!(
        std::fs::read(dir.0.join("private/files/catatan.txt")).ok(),
        Some(b"halo".to_vec())
    );
    // Isi sama memakai file yang sama; isi lain mendapat nama lain.
    let second = files::upload(&mut ctx, &note)?;
    assert_eq!(second.file_url, first.file_url);
    let other = files::upload(
        &mut ctx,
        &Upload {
            content: b"lain",
            ..note.clone()
        },
    )?;
    assert_ne!(other.file_url, first.file_url);
    assert_eq!(
        ctx.store
            .find("Comment", &[("comment_type", json!("Attachment"))])?
            .len(),
        3
    );

    let (_, content) = files::read(&mut ctx, &other.base.name)?;
    assert_eq!(content, b"lain");

    // Transaksi batal: file yang baru ditulis ikut hilang.
    let undone: Result<()> = ctx.transaction(|ctx| {
        files::upload(
            ctx,
            &Upload {
                file_name: "batal.txt",
                content: b"x",
                is_private: true,
                ..Upload::default()
            },
        )?;
        Err(Error::validation("batal"))
    });
    assert!(undone.is_err());
    assert!(!dir.0.join("private/files/batal.txt").exists());

    // Pengguna tanpa hak tulis atas dokumen tidak bisa melampirkan; file privat tanpa lampiran milik orang
    // lain tidak terbaca; konten aktif publik ditolak.
    let loose = files::upload(
        &mut ctx,
        &Upload {
            file_name: "rahasia.txt",
            content: b"s",
            is_private: true,
            ..Upload::default()
        },
    )?;
    ctx.user = "budi@example.com".into();
    assert!(matches!(
        files::upload(&mut ctx, &note),
        Err(Error::PermissionDenied(_))
    ));
    assert!(matches!(
        files::read(&mut ctx, &loose.base.name),
        Err(Error::PermissionDenied(_))
    ));
    let script = Upload {
        file_name: "x.html",
        content: b"<script>",
        ..Upload::default()
    };
    assert!(matches!(
        files::upload(&mut ctx, &script),
        Err(Error::PermissionDenied(_))
    ));
    ctx.user = "Administrator".into();

    // Hapus: file di disk tetap selama masih dipakai dokumen File lain.
    document::delete::<File>(&mut ctx, &first.base.name)?;
    assert!(dir.0.join("private/files/catatan.txt").exists());
    document::delete::<Gender>(&mut ctx, "Other")?;
    assert!(
        !dir.0.join("private/files/catatan.txt").exists(),
        "lampiran ikut terhapus"
    );
    assert_eq!(ctx.store.find("File", &[])?.len(), 1);

    assert!(files::disk_path(&dir.0, "/files/../x").is_err());
    assert!(files::disk_path(&dir.0, "/etc/passwd").is_err());
    Ok(())
}
