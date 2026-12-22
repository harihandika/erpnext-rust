//! Komentar, penugasan ToDo, dan Tag.

use frappe_core::collab::{self, Assignment};
use frappe_core::doctypes::{Comment, ErrorLog, Gender};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::rename::{RenameOptions, rename};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, document, store, test_store, users};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    Ok(reg)
}

fn column(ctx: &mut Ctx<'_>, name: &str, column: &str) -> Result<String> {
    Ok(store::get(ctx.store, "Gender", name)?
        .and_then(|r| r.get(column).and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default())
}

#[test]
fn comments_assignments_and_tags() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;
    users::add_user(&mut ctx, "budi@example.com", "Budi", &[])?;
    let mut g: Gender = document::new_doc(&ctx)?;
    g.gender = Some("Other".into());
    document::insert(&mut ctx, &mut g)?;

    let mut c = collab::add_comment(&mut ctx, "Gender", "Other", "Comment", "<b onclick=x()>halo</b>")?;
    assert_eq!(c.content.as_deref(), Some("<b>halo</b>"));
    assert_eq!(c.comment_email.as_deref(), Some("Administrator"));
    assert_eq!(
        column(&mut ctx, "Other", "_comments")?,
        json!([{"name": c.base.name}]).to_string()
    );
    c.content = Some("ubah".into());
    document::save(&mut ctx, &mut c)?;
    document::delete::<Comment>(&mut ctx, &c.base.name)?;
    assert_eq!(column(&mut ctx, "Other", "_comments")?, "[]");

    let users_now = collab::assign(
        &mut ctx,
        "Gender",
        "Other",
        &["budi@example.com"],
        &Assignment::default(),
    )?;
    assert_eq!(users_now, ["budi@example.com"]);
    // Penugasan kedua untuk penerima yang sama tidak membuat ToDo baru.
    collab::assign(
        &mut ctx,
        "Gender",
        "Other",
        &["budi@example.com"],
        &Assignment::default(),
    )?;
    assert_eq!(ctx.store.find("ToDo", &[])?.len(), 1, "tidak ada ToDo ganda");
    assert_eq!(column(&mut ctx, "Other", "_assign")?, r#"["budi@example.com"]"#);
    assert!(
        ctx.store.find("DocShare", &[])?.is_empty(),
        "Desk User sudah boleh membaca Gender"
    );
    // Error Log hanya untuk System Manager: penerima diberi share baca.
    let mut log: ErrorLog = document::new_doc(&ctx)?;
    log.method = Some("x".into());
    document::insert(&mut ctx, &mut log)?;
    collab::assign(
        &mut ctx,
        "Error Log",
        &log.base.name,
        &["budi@example.com"],
        &Assignment::default(),
    )?;
    assert_eq!(ctx.store.find("DocShare", &[])?.len(), 1);
    let assigned = ctx.store.find(
        "Comment",
        &[
            ("comment_type", json!("Assigned")),
            ("reference_name", json!("Other")),
        ],
    )?;
    assert_eq!(
        assigned[0]["content"],
        "Administrator assigned Budi: Assignment for Gender Other"
    );

    assert!(
        collab::set_assignment_status(&mut ctx, "Gender", "Other", "budi@example.com", "Closed").is_err(),
        "hanya penerima yang boleh menutup"
    );
    let left = collab::set_assignment_status(&mut ctx, "Gender", "Other", "budi@example.com", "Cancelled")?;
    assert!(left.is_empty());
    assert_eq!(column(&mut ctx, "Other", "_assign")?, "");

    assert_eq!(
        collab::add_tag(&mut ctx, "Gender", "Other", "Penting")?,
        "Penting"
    );
    assert_eq!(
        collab::add_tag(&mut ctx, "Gender", "Other", "penting")?,
        "Penting"
    );
    collab::add_tag(&mut ctx, "Gender", "Other", "Baru")?;
    assert_eq!(column(&mut ctx, "Other", "_user_tags")?, ",Penting,Baru");
    collab::remove_tag(&mut ctx, "Gender", "Other", "PENTING")?;
    assert_eq!(column(&mut ctx, "Other", "_user_tags")?, ",Baru");

    // Rename membawa komentar dan menambah komentar "Edit".
    let options = RenameOptions {
        force: true,
        merge: false,
    };
    rename::<Gender>(&mut ctx, "Other", "Lainnya", options)?;
    let comments = ctx
        .store
        .find("Comment", &[("reference_name", json!("Lainnya"))])?;
    assert!(
        comments
            .iter()
            .any(|c| c["content"] == "renamed from Other to Lainnya")
    );
    assert!(
        ctx.store
            .find("Comment", &[("reference_name", json!("Other"))])?
            .is_empty()
    );
    Ok(())
}
