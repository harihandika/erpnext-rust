//! Pilot pipeline dokumen: Quality Management disimpan lewat `frappe_core::document` ke `MemoryStore`, atau PostgreSQL bila `FRAPPE_TEST_PG_URL` di-set.

mod common;

use std::cell::RefCell;

use common::{ctx, doc, fenced_user, setup};
use erp_quality::*;
use frappe_core::document::{self, Controller};
use frappe_core::meta::DocStatus;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{Ctx, Error, Result, permissions, users};

fn goal(ctx: &mut Ctx<'_>, name: &str, objectives: &[&str]) -> Result<QualityGoal> {
    let mut g: QualityGoal = document::new_doc(ctx)?;
    g.goal = Some(name.into());
    g.objectives = objectives
        .iter()
        .map(|o| QualityGoalObjective {
            objective: Some((*o).into()),
            target: Some("2".into()),
            uom: Some("Percent".into()),
            ..Default::default()
        })
        .collect();
    document::insert(ctx, &mut g)?;
    Ok(g)
}

#[test]
fn master_crud_with_children_defaults_and_conflict() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let mut g = goal(&mut ctx, "Reduce Returns", &["Return rate", "Refund time"])?;

    assert_eq!(g.base.name, "Reduce Returns", "autoname field:goal");
    assert_eq!(g.frequency.as_deref(), Some("None"), "default dari metadata");
    assert_eq!(
        g.date.as_deref(),
        Some("1"),
        "Select tanpa default memakai pilihan pertama"
    );
    assert_eq!(g.base.owner.as_deref(), Some("Administrator"));
    let row = &g.objectives[1];
    assert_eq!(
        (row.base.idx, row.child.parent.as_deref()),
        (2, Some("Reduce Returns"))
    );
    assert_eq!(row.base.name.len(), 10, "baris anak diberi nama hash");

    let again: QualityGoal = document::get(&mut ctx, "Reduce Returns")?;
    assert_eq!(again, g, "dibaca ulang sama persis");
    assert!(matches!(
        goal(&mut ctx, "Reduce Returns", &[]),
        Err(Error::Duplicate { .. })
    ));

    let mut stale = again.clone();
    g.objectives.remove(0);
    g.frequency = Some("Daily".into());
    document::save(&mut ctx, &mut g)?;
    let saved: QualityGoal = document::get(&mut ctx, "Reduce Returns")?;
    assert_eq!(
        saved.objectives.len(),
        1,
        "baris yang dihapus ikut hilang dari tabel anak"
    );
    assert_eq!(saved.objectives[0].base.idx, 1);
    stale.frequency = Some("Weekly".into());
    assert!(matches!(
        document::save(&mut ctx, &mut stale),
        Err(Error::Conflict { .. })
    ));

    document::delete::<QualityGoal>(&mut ctx, "Reduce Returns")?;
    assert!(matches!(
        document::get::<QualityGoal>(&mut ctx, "Reduce Returns"),
        Err(Error::NotFound { .. })
    ));
    assert_eq!(ctx.store.find("Quality Goal Objective", &[])?.len(), 0);
    Ok(())
}

#[test]
fn generic_validation_and_rollback() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);

    let mut g: QualityGoal = document::new_doc(&ctx)?;
    // Penamaan `field:goal` berjalan sebelum cek field wajib, seperti `set_name_from_naming_options`.
    assert!(matches!(
        document::insert(&mut ctx, &mut g),
        Err(Error::Validation { ref message, .. }) if message == "Goal is required"
    ));

    g.goal = Some("X".into());
    g.frequency = Some("Hourly".into());
    let err = document::insert(&mut ctx, &mut g)
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(err.contains("cannot be \"Hourly\""), "{err}");

    g.frequency = Some("Daily".into());
    g.procedure = Some("Missing Procedure".into());
    assert!(
        matches!(document::insert(&mut ctx, &mut g), Err(Error::Validation { ref kind, .. }) if kind == "LinkValidationError")
    );

    let mut template: QualityFeedbackTemplate = document::new_doc(&ctx)?;
    template.template = Some("Survey".into());
    template.parameters = ["Speed", "Speed"]
        .map(|p| QualityFeedbackTemplateParameter {
            parameter: Some(p.into()),
            ..Default::default()
        })
        .into();
    let err = document::insert(&mut ctx, &mut template)
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert_eq!(err, "Row #2: Parameter Speed is already added");
    assert_eq!(ctx.store.find("Quality Feedback Template", &[])?.len(), 0);
    assert_eq!(
        ctx.store.find("Quality Feedback Template Parameter", &[])?.len(),
        0
    );
    Ok(())
}

#[test]
fn review_controller_fetches_objectives_and_sets_status() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    goal(&mut ctx, "Reduce Returns", &["Return rate", "Refund time"])?;

    // Gagal di `validate` setelah naming: transaksi dibatalkan, nomor series ikut kembali.
    let mut bad: QualityReview = document::new_doc(&ctx)?;
    bad.goal = Some("Reduce Returns".into());
    bad.reviews = vec![QualityReviewObjective {
        objective: Some("Unknown".into()),
        ..Default::default()
    }];
    assert!(document::insert(&mut ctx, &mut bad).is_err());

    let mut review: QualityReview = document::new_doc(&ctx)?;
    review.goal = Some("Reduce Returns".into());
    document::insert(&mut ctx, &mut review)?;
    assert_eq!(
        review.base.name, "QA-REV-00001",
        "format:QA-REV-{{#####}}, series di-rollback"
    );
    assert_eq!(
        review.date,
        NaiveDate::from_ymd_opt(2026, 12, 21),
        "default Today"
    );
    assert_eq!(review.reviews.len(), 2, "objective disalin dari Quality Goal");
    assert_eq!(review.status.as_deref(), Some("Open"));

    review.reviews[0].status = Some("Passed".into());
    review.reviews[1].status = Some("Failed".into());
    document::save(&mut ctx, &mut review)?;
    assert_eq!(review.status.as_deref(), Some("Failed"));

    review.reviews[1].objective = Some("Not in goal".into());
    let err = document::save(&mut ctx, &mut review)
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert_eq!(
        err,
        "Row #2: Objective Not in goal is not part of Quality Goal Reduce Returns"
    );
    Ok(())
}

#[test]
fn action_and_feedback_controllers() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);

    let mut action: QualityAction = document::new_doc(&ctx)?;
    action.resolutions = ["Completed", "Completed"]
        .map(|s| QualityActionResolution {
            problem: Some("p".into()),
            status: Some(s.into()),
            ..Default::default()
        })
        .into();
    document::insert(&mut ctx, &mut action)?;
    assert_eq!(action.status.as_deref(), Some("Completed"));
    assert_eq!(
        action.corrective_preventive.as_deref(),
        Some("Corrective"),
        "default"
    );

    let mut template: QualityFeedbackTemplate = document::new_doc(&ctx)?;
    template.template = Some("Survey".into());
    template.parameters = vec![QualityFeedbackTemplateParameter {
        parameter: Some("Speed".into()),
        ..Default::default()
    }];
    document::insert(&mut ctx, &mut template)?;

    let mut feedback: QualityFeedback = document::new_doc(&ctx)?;
    feedback.template = Some("Survey".into());
    document::insert(&mut ctx, &mut feedback)?;
    assert_eq!(
        feedback.document_name.as_deref(),
        Some("Administrator"),
        "pengguna sesi"
    );
    assert_eq!(feedback.parameters.len(), 1, "parameter diambil dari template");
    // Penomoran `format:...{#####}` di Frappe memakai counter bersama (kunci series kosong).
    assert_eq!(
        (action.base.name.as_str(), feedback.base.name.as_str()),
        ("QA-ACT-00001", "QA-FB-00002")
    );
    Ok(())
}

thread_local! {
    static HOOKS: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

#[test]
fn hooks_run_in_frappe_order() -> Result<()> {
    use frappe_core::meta::serde::{Deserialize, Serialize};

    #[derive(Debug, Default, Serialize, Deserialize)]
    #[serde(crate = "frappe_core::meta::serde")]
    struct Probe {
        #[serde(flatten)]
        inner: QualityMeeting,
    }
    impl frappe_core::meta::DocTypeInfo for Probe {
        const DOCTYPE: &'static str = "Quality Meeting";
        const MODULE: &'static str = "Quality Management";
        const IS_CHILD: bool = false;
        const IS_SINGLE: bool = false;
        const IS_SUBMITTABLE: bool = false;
        const IS_TREE: bool = false;
        fn base(&self) -> &frappe_core::meta::DocBase {
            &self.inner.base
        }
        fn base_mut(&mut self) -> &mut frappe_core::meta::DocBase {
            &mut self.inner.base
        }
    }
    macro_rules! log_hooks {
        ($($h:ident),*) => {
            impl Controller for Probe {
                $(fn $h(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
                    HOOKS.with(|h| h.borrow_mut().push(stringify!($h)));
                    Ok(())
                })*
            }
        };
    }
    log_hooks!(
        before_insert,
        before_naming,
        autoname,
        before_validate,
        validate,
        before_save,
        after_insert,
        on_update,
        on_change,
        on_trash,
        after_delete
    );

    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let mut m: Probe = document::new_doc(&ctx)?;
    document::insert(&mut ctx, &mut m)?;
    assert_eq!(
        m.inner.base.name, "QA-MEET-26-12-21-001",
        "format dengan {{YY}}-{{MM}}-{{DD}}-.###"
    );
    assert_eq!(m.inner.status.as_deref(), Some("Open"));
    assert_eq!(m.inner.base.docstatus, DocStatus::Draft);
    let insert_order = [
        "before_insert",
        "before_naming",
        "autoname",
        "before_validate",
        "validate",
        "before_save",
        "after_insert",
        "on_update",
        "on_change",
    ];
    assert_eq!(HOOKS.with(|h| h.take()), insert_order);

    document::save(&mut ctx, &mut m)?;
    assert_eq!(
        HOOKS.with(|h| h.take()),
        [
            "before_validate",
            "validate",
            "before_save",
            "on_update",
            "on_change"
        ]
    );
    document::delete::<Probe>(&mut ctx, "QA-MEET-26-12-21-001")?;
    assert_eq!(
        HOOKS.with(|h| h.take()),
        ["on_trash", "on_change", "after_delete"]
    );
    Ok(())
}

#[test]
fn daily_review_job_creates_once() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let mut g = goal(&mut ctx, "Daily Goal", &["Uptime"])?;
    g.frequency = Some("Daily".into());
    document::save(&mut ctx, &mut g)?;
    let mut w = goal(&mut ctx, "Weekly Goal", &["Audit"])?;
    w.frequency = Some("Weekly".into());
    w.weekday = Some("Monday".into());
    document::save(&mut ctx, &mut w)?;
    goal(&mut ctx, "Never", &["x"])?;

    jobs::review(&mut ctx)?;
    jobs::review(&mut ctx)?;
    let reviews = ctx.store.find("Quality Review", &[])?;
    let mut goals: Vec<&str> = reviews
        .iter()
        .filter_map(|r| r.get("goal").and_then(Value::as_str))
        .collect();
    goals.sort_unstable();
    assert_eq!(
        goals,
        ["Daily Goal", "Weekly Goal"],
        "sekali per goal per hari; 21 Des 2026 hari Senin"
    );
    Ok(())
}

/// User Permission atas node pohon ikut mengizinkan turunannya, kecuali `hide_descendants`.
#[test]
fn tree_user_permission_covers_descendants() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    for (name, parent) in [
        ("Root", ""),
        ("Child", "Root"),
        ("Grandchild", "Child"),
        ("Other", ""),
    ] {
        let mut p: QualityProcedure = doc(json!({"quality_procedure_name": name, "is_group": 1,
            "parent_quality_procedure": parent}))?;
        document::insert(&mut ctx, &mut p)?;
    }
    let viewer = fenced_user(&mut ctx, "tree-viewer@example.com", &["Stock User"])?;
    let hidden = fenced_user(&mut ctx, "tree-hidden@example.com", &["Stock User"])?;
    users::add_user_permission(&mut ctx, "Quality Procedure", "Root", &viewer, None, false)?;
    users::add_user_permission(&mut ctx, "Quality Procedure", "Root", &hidden, None, true)?;

    let visible = |ctx: &mut Ctx<'_>| -> Result<Vec<String>> {
        let rows = permissions::get_list(ctx, "Quality Procedure", &[])?;
        Ok(rows
            .iter()
            .filter_map(|r| r["name"].as_str().map(String::from))
            .collect())
    };
    ctx.user = viewer;
    assert_eq!(visible(&mut ctx)?, ["Child", "Grandchild", "Root"]);
    ctx.user = hidden;
    assert_eq!(visible(&mut ctx)?, ["Root"]);
    Ok(())
}
