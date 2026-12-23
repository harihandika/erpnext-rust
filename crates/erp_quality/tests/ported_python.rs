//! Tes Python `erpnext/quality_management/**/test_*.py` yang diport ke Rust.
//!
//! `as_user(...)` diganti `ctx.user = fenced_user(...)`; `add_node()` dengan `frappe.local.form_dict` diganti
//! `method::execute`. Belum diport: `search_link` (diganti `permissions::get_list`) dan `test_review.py` (laporan,
//! FRM-08-001).

mod common;

use common::{ctx, doc, fenced_user, freeze, row, setup};
use erp_quality::*;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::{Ctx, Result, Store};
use frappe_core::{Error, document, method, nestedset, permissions};

/// `get_quality_goal()` dari `test_quality_goal.py`.
fn quality_goal(ctx: &mut Ctx<'_>) -> Result<QualityGoal> {
    let mut g: QualityGoal = doc(json!({
        "goal": "Test Quality Module", "frequency": "Daily",
        "objectives": [{"objective": "Check test cases", "target": "100", "uom": "Percent"}]
    }))?;
    document::insert(ctx, &mut g)?;
    Ok(g)
}

/// `make_template()` dari `test_quality_feedback.py`.
fn template(ctx: &mut Ctx<'_>, name: &str, parameters: &[&str]) -> Result<QualityFeedbackTemplate> {
    let params: Vec<Value> = parameters.iter().map(|p| json!({"parameter": p})).collect();
    let mut t: QualityFeedbackTemplate = doc(json!({"template": name, "parameters": params}))?;
    document::insert(ctx, &mut t)?;
    Ok(t)
}

fn review_dates(ctx: &mut Ctx<'_>, goal: &str) -> Result<Vec<String>> {
    let rows = ctx.store.find("Quality Review", &[("goal", Value::from(goal))])?;
    let mut dates: Vec<String> = rows
        .iter()
        .filter_map(|r| r["date"].as_str().map(String::from))
        .collect();
    dates.sort();
    Ok(dates)
}

// test_non_conformance.py
#[test]
fn quality_manager_can_raise_non_conformance() -> Result<()> {
    let (reg, mut store) = setup()?;
    store.insert(
        "Quality Procedure",
        row(json!({"name": "_Test Procedure", "process_owner": "Administrator"})),
    )?;
    let mut ctx = ctx(&mut store, &reg);
    ctx.user = fenced_user(
        &mut ctx,
        "non-conformance-manager@example.com",
        &["Quality Manager"],
    )?;
    let mut nc: NonConformance =
        doc(json!({"subject": "_Test Non Conformance", "procedure": "_Test Procedure", "status": "Open"}))?;
    document::insert(&mut ctx, &mut nc)?;
    assert_eq!(
        nc.base.owner.as_deref(),
        Some("non-conformance-manager@example.com")
    );
    assert_eq!(
        nc.process_owner.as_deref(),
        Some("Administrator"),
        "fetch_from procedure.process_owner"
    );
    Ok(())
}

// test_quality_action.py
#[test]
fn action_without_resolutions_is_open() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let mut action: QualityAction = doc(json!({"corrective_preventive": "Corrective"}))?;
    document::insert(&mut ctx, &mut action)?;
    assert_eq!(action.status.as_deref(), Some("Open"));
    action
        .resolutions
        .push(doc(json!({"problem": "Late delivery", "status": "Completed"}))?);
    document::save(&mut ctx, &mut action)?;
    assert_eq!(action.status.as_deref(), Some("Completed"));
    Ok(())
}

// test_quality_feedback.py
#[test]
fn quality_feedback() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let t = template(
        &mut ctx,
        "Test Template",
        &["Test Parameter 1", "Test Parameter 2"],
    )?;
    let mut feedback: QualityFeedback = doc(json!({
        "template": t.base.name, "document_type": "User", "document_name": "Administrator"
    }))?;
    document::insert(&mut ctx, &mut feedback)?;
    assert_eq!(t.parameters[0].parameter, feedback.parameters[0].parameter);
    document::delete::<QualityFeedback>(&mut ctx, &feedback.base.name)?;
    document::delete::<QualityFeedbackTemplate>(&mut ctx, &t.base.name)?;
    Ok(())
}

#[test]
fn parameters_follow_template() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let first = template(&mut ctx, "Test Template", &["Quality", "Delivery"])?;
    let second = template(&mut ctx, "Test Template 2", &["Packaging"])?;

    let mut made_up: QualityFeedback =
        doc(json!({"template": first.base.name, "parameters": [{"parameter": "Made up", "rating": "5"}]}))?;
    assert!(document::insert(&mut ctx, &mut made_up).is_err());

    let mut feedback: QualityFeedback = doc(json!({"template": first.base.name}))?;
    document::insert(&mut ctx, &mut feedback)?;
    feedback.template = Some(second.base.name.clone());
    assert!(document::save(&mut ctx, &mut feedback).is_err());

    let mut feedback: QualityFeedback = document::get(&mut ctx, &feedback.base.name)?;
    feedback.template = Some(second.base.name.clone());
    feedback.set_parameters(&mut ctx)?;
    document::save(&mut ctx, &mut feedback)?;
    let params: Vec<_> = feedback
        .parameters
        .iter()
        .map(|d| d.parameter.as_deref())
        .collect();
    assert_eq!(params, [Some("Packaging")]);
    Ok(())
}

#[test]
fn parameters_follow_unchanged_template() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let t = template(&mut ctx, "Test Template", &["Quality", "Delivery"])?;
    let mut feedback: QualityFeedback = doc(json!({"template": t.base.name}))?;
    document::insert(&mut ctx, &mut feedback)?;
    let name = feedback.base.name.clone();

    feedback.parameters[0].parameter = Some("Made up".into());
    assert!(document::save(&mut ctx, &mut feedback).is_err());
    let mut feedback: QualityFeedback = document::get(&mut ctx, &name)?;
    feedback.parameters.push(QualityFeedbackParameter::default());
    assert!(document::save(&mut ctx, &mut feedback).is_err());
    Ok(())
}

#[test]
fn parameters_start_unrated() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let t = template(&mut ctx, "Test Template", &["Quality"])?;
    let mut feedback: QualityFeedback = doc(json!({"template": t.base.name}))?;
    document::insert(&mut ctx, &mut feedback)?;
    assert_eq!(feedback.parameters[0].rating, None);
    Ok(())
}

// test_quality_feedback_template.py
#[test]
fn quality_manager_can_pick_a_template() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let t = template(&mut ctx, "_Test Template Access", &["Test Parameter 1"])?;
    ctx.user = fenced_user(
        &mut ctx,
        "quality-feedback-manager@example.com",
        &["Quality Manager"],
    )?;
    // `search_link("Quality Feedback Template", "_Test Template")`: list yang boleh dibaca, disaring teks.
    let templates: Vec<Value> = permissions::get_list(&mut ctx, "Quality Feedback Template", &[])?
        .into_iter()
        .filter_map(|r| r.get("name").cloned())
        .filter(|n| n.as_str().is_some_and(|n| n.contains("_Test Template")))
        .collect();
    assert!(templates.contains(&json!(t.base.name)));
    Ok(())
}

#[test]
fn blank_and_duplicate_parameters_refused() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    for parameters in [["Quality", ""], ["Quality", "Quality"]] {
        assert!(
            template(&mut ctx, "Test Template", &parameters).is_err(),
            "{parameters:?}"
        );
    }
    Ok(())
}

// test_quality_goal.py
#[test]
fn quality_goal_created_and_deleted() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let g = quality_goal(&mut ctx)?;
    document::delete::<QualityGoal>(&mut ctx, &g.base.name)?;
    Ok(())
}

#[test]
fn quarterly_goal_reviewed_on_its_date() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let mut g: QualityGoal = doc(json!({
        "goal": "Test Quarterly Goal", "frequency": "Quarterly", "date": "15",
        "objectives": [{"objective": "Check test cases"}]
    }))?;
    document::insert(&mut ctx, &mut g)?;
    for day in ["2027-04-01", "2027-04-15"] {
        freeze(day);
        jobs::review(&mut ctx)?;
    }
    assert_eq!(review_dates(&mut ctx, "Test Quarterly Goal")?, ["2027-04-15"]);
    Ok(())
}

#[test]
fn month_end_and_sunday_goals_reviewed() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    for goal in [
        json!({"goal": "Test Month End Goal", "frequency": "Monthly", "date": "31"}),
        json!({"goal": "Test Sunday Goal", "frequency": "Weekly", "weekday": "Sunday"}),
    ] {
        let mut g: QualityGoal = doc(goal)?;
        g.objectives.push(doc(json!({"objective": "Check test cases"}))?);
        document::insert(&mut ctx, &mut g)?;
    }
    for day in ["2027-02-28", "2027-03-30", "2027-03-31"] {
        freeze(day);
        jobs::review(&mut ctx)?;
    }
    assert_eq!(
        review_dates(&mut ctx, "Test Month End Goal")?,
        ["2027-02-28", "2027-03-31"]
    );
    assert_eq!(review_dates(&mut ctx, "Test Sunday Goal")?, ["2027-02-28"]);
    Ok(())
}

// test_quality_meeting.py
#[test]
fn two_meetings_on_the_same_day() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let mut first: QualityMeeting = doc(json!({}))?;
    let mut second: QualityMeeting = doc(json!({}))?;
    document::insert(&mut ctx, &mut first)?;
    document::insert(&mut ctx, &mut second)?;
    assert_ne!(first.base.name, second.base.name);
    Ok(())
}

// test_quality_review.py
#[test]
fn review_creation() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let g = quality_goal(&mut ctx)?;
    jobs::review(&mut ctx)?;
    let found = ctx
        .store
        .find("Quality Review", &[("goal", Value::from(g.base.name.as_str()))])?;
    let name = found
        .first()
        .and_then(|r| r["name"].as_str())
        .unwrap_or_default()
        .to_string();
    let review: QualityReview = document::get(&mut ctx, &name)?;
    assert_eq!(g.objectives[0].target, review.reviews[0].target);
    document::delete::<QualityReview>(&mut ctx, &name)?;
    document::delete::<QualityGoal>(&mut ctx, &g.base.name)?;
    Ok(())
}

#[test]
fn scheduled_review_is_open() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let g = quality_goal(&mut ctx)?;
    let today = ctx.now().date();
    jobs::create_review(&mut ctx, &g.base.name, today)?;
    let review: QualityReview = document::get(&mut ctx, "QA-REV-00001")?;
    assert_eq!(review.status.as_deref(), Some("Open"));
    assert_eq!(review.reviews[0].status.as_deref(), Some("Open"));
    Ok(())
}

#[test]
fn objectives_must_belong_to_goal() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let g = quality_goal(&mut ctx)?;
    let mut other: QualityGoal =
        doc(json!({"goal": "Test Scrap Rate", "objectives": [{"objective": "Scrap rate"}]}))?;
    document::insert(&mut ctx, &mut other)?;

    let mut made_up: QualityReview =
        doc(json!({"goal": g.base.name, "reviews": [{"objective": "Anything", "status": "Passed"}]}))?;
    assert!(document::insert(&mut ctx, &mut made_up).is_err());

    let mut review: QualityReview = doc(json!({"goal": g.base.name}))?;
    document::insert(&mut ctx, &mut review)?;
    review.goal = Some(other.base.name.clone());
    assert!(document::save(&mut ctx, &mut review).is_err());
    Ok(())
}

#[test]
fn objectives_follow_unchanged_goal() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let g = quality_goal(&mut ctx)?;
    let mut review: QualityReview = doc(json!({"goal": g.base.name}))?;
    document::insert(&mut ctx, &mut review)?;
    review.reviews[0].objective = Some("Anything".into());
    review.reviews[0].status = Some("Passed".into());
    assert!(document::save(&mut ctx, &mut review).is_err());
    Ok(())
}

#[test]
fn review_job_runs_once_a_day() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let g = quality_goal(&mut ctx)?;
    jobs::review(&mut ctx)?;
    jobs::review(&mut ctx)?;
    assert_eq!(review_dates(&mut ctx, &g.base.name)?.len(), 1);
    Ok(())
}

// test_quality_procedure.py

/// `create_procedure()`.
fn procedure(ctx: &mut Ctx<'_>, v: Value) -> Result<QualityProcedure> {
    let mut d: QualityProcedure = doc(v)?;
    if d.quality_procedure_name.is_none() {
        d.quality_procedure_name = Some("_Test Procedure".into());
    }
    document::insert(ctx, &mut d)?;
    Ok(d)
}

fn reload(ctx: &mut Ctx<'_>, d: &QualityProcedure) -> Result<QualityProcedure> {
    document::get(ctx, &d.base.name)
}

fn has_child(d: &QualityProcedure, child: &str) -> bool {
    d.processes.iter().any(|p| p.procedure.as_deref() == Some(child))
}

#[test]
fn add_node() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let p = procedure(
        &mut ctx,
        json!({"quality_procedure_name": "Test Procedure 1", "is_group": 1,
               "processes": [{"process_description": "Test Step 1"}]}),
    )?;
    let form = row(
        json!({"doctype": "Quality Procedure", "quality_procedure_name": "Test Child 1",
        "parent_quality_procedure": p.base.name, "cmd": "test", "is_root": "false"}),
    );
    let node = method::execute(&mut ctx, api::ADD_NODE, "POST", form)?;
    let node = node["name"].as_str().unwrap_or_default().to_string();
    let p = reload(&mut ctx, &p)?;
    assert!(p.is_group);
    assert!(has_child(&p, &node), "baris anak dibuat");
    document::delete::<QualityProcedure>(&mut ctx, &node)?;
    let p = reload(&mut ctx, &p)?;
    assert!(!p.processes.iter().any(|d| d.base.name == node));
    Ok(())
}

#[test]
fn remove_parent_from_old_child() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let child = procedure(
        &mut ctx,
        json!({"quality_procedure_name": "Test Child 1", "is_group": 0}),
    )?;
    let group = procedure(
        &mut ctx,
        json!({"quality_procedure_name": "Test Group", "is_group": 1, "processes": [{"procedure": child.base.name}]}),
    )?;
    let child = reload(&mut ctx, &child)?;
    assert_eq!(
        child.parent_quality_procedure.as_deref(),
        Some(group.base.name.as_str())
    );

    let mut group = reload(&mut ctx, &group)?;
    group.processes.remove(0);
    document::save(&mut ctx, &mut group)?;
    let child = reload(&mut ctx, &child)?;
    assert_eq!(child.parent_quality_procedure, None);
    Ok(())
}

// Python: `remove_child_from_old_parent` (tanpa awalan `test_`, jadi tidak pernah dijalankan di sana).
#[test]
fn remove_child_from_old_parent() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let child = procedure(
        &mut ctx,
        json!({"quality_procedure_name": "Test Child 1", "is_group": 0}),
    )?;
    let group = procedure(
        &mut ctx,
        json!({"quality_procedure_name": "Test Group", "is_group": 1,
               "processes": [{"procedure": child.base.name}]}),
    )?;
    assert!(has_child(&reload(&mut ctx, &group)?, &child.base.name));
    let mut child = reload(&mut ctx, &child)?;
    assert_eq!(
        child.parent_quality_procedure.as_deref(),
        Some(group.base.name.as_str())
    );
    child.parent_quality_procedure = None;
    document::save(&mut ctx, &mut child)?;
    assert!(!has_child(&reload(&mut ctx, &group)?, &child.base.name));
    Ok(())
}

/// `set_parameters` lewat `/api/method`: parameter diisi dari template tanpa menyimpan dokumen.
#[test]
fn set_parameters_like_whitelist() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let t = template(&mut ctx, "Test Template", &["Quality", "Delivery"])?;
    let docs = json!({"doctype": "Quality Feedback", "template": t.base.name, "__islocal": 1}).to_string();
    let out = method::execute(&mut ctx, api::SET_PARAMETERS, "POST", row(json!({"docs": docs})))?;
    let parameters: Vec<&str> = out["parameters"]
        .as_array()
        .map(|rows| rows.iter().filter_map(|r| r["parameter"].as_str()).collect())
        .unwrap_or_default();
    assert_eq!(parameters, ["Quality", "Delivery"]);
    assert!(ctx.store.find("Quality Feedback", &[])?.is_empty());

    let get = method::execute(&mut ctx, api::SET_PARAMETERS, "GET", row(json!({"docs": docs})));
    assert!(matches!(get, Err(Error::PermissionDenied(_))));
    Ok(())
}

#[test]
fn on_trash_clears_referencing_process() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let child = procedure(
        &mut ctx,
        json!({"quality_procedure_name": "Test Child On Trash", "is_group": 0}),
    )?;
    procedure(
        &mut ctx,
        json!({"quality_procedure_name": "Test Group On Trash", "is_group": 1,
               "processes": [{"procedure": child.base.name}]}),
    )?;
    let by_child = [("procedure", Value::from(child.base.name.as_str()))];
    let referencing: Vec<Value> = ctx
        .store
        .find("Quality Procedure Process", &by_child)?
        .iter()
        .map(|r| r["name"].clone())
        .collect();
    assert!(!referencing.is_empty());

    document::delete::<QualityProcedure>(&mut ctx, &child.base.name)?;
    for name in referencing {
        let rows = ctx.store.find("Quality Procedure Process", &[("name", name)])?;
        assert_eq!(rows[0]["procedure"], json!(""));
    }
    Ok(())
}

#[test]
fn move_child_to_another_parent() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let first = procedure(&mut ctx, json!({"quality_procedure_name": "Test First Parent"}))?;
    let second = procedure(&mut ctx, json!({"quality_procedure_name": "Test Second Parent"}))?;
    let mut child = procedure(
        &mut ctx,
        json!({"quality_procedure_name": "Test Moved Child", "parent_quality_procedure": first.base.name}),
    )?;
    child.parent_quality_procedure = Some(second.base.name.clone());
    document::save(&mut ctx, &mut child)?;

    let saved = reload(&mut ctx, &child)?;
    assert_eq!(
        saved.parent_quality_procedure.as_deref(),
        Some(second.base.name.as_str())
    );
    assert!(
        !has_child(&reload(&mut ctx, &first)?, &child.base.name),
        "dilepas dari induk lama"
    );
    assert!(has_child(&reload(&mut ctx, &second)?, &child.base.name));
    assert_eq!(
        nestedset::ancestors_of(&mut ctx, "Quality Procedure", &child.base.name)?,
        [second.base.name.as_str()]
    );
    Ok(())
}

#[test]
fn processes_update_the_tree() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let mut parent = procedure(&mut ctx, json!({"quality_procedure_name": "Test Tree Parent"}))?;
    let child = procedure(&mut ctx, json!({"quality_procedure_name": "Test Tree Child"}))?;

    parent.processes.push(doc(json!({"procedure": child.base.name}))?);
    document::save(&mut ctx, &mut parent)?;
    let descendants = nestedset::descendants_of(&mut ctx, "Quality Procedure", &parent.base.name)?;
    assert_eq!(descendants, [child.base.name.as_str()]);

    parent.processes.clear();
    document::save(&mut ctx, &mut parent)?;
    assert!(nestedset::descendants_of(&mut ctx, "Quality Procedure", &parent.base.name)?.is_empty());
    Ok(())
}

#[test]
fn procedure_cannot_be_its_own_ancestor() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let kind = |r: Result<()>| r.map_err(|e| e.kind().to_string());
    let recursion = Err("NestedSetRecursionError".to_string());

    let mut own = procedure(&mut ctx, json!({"quality_procedure_name": "Test Self Parent"}))?;
    own.processes.push(doc(json!({"procedure": own.base.name}))?);
    assert_eq!(kind(document::save(&mut ctx, &mut own)), recursion);

    let parent = procedure(&mut ctx, json!({"quality_procedure_name": "Test Loop Parent"}))?;
    let mut child = procedure(
        &mut ctx,
        json!({"quality_procedure_name": "Test Loop Child", "parent_quality_procedure": parent.base.name}),
    )?;
    child.processes.push(doc(json!({"procedure": parent.base.name}))?);
    assert_eq!(kind(document::save(&mut ctx, &mut child)), recursion);
    Ok(())
}

#[test]
fn get_children_needs_read_permission() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let parent = procedure(
        &mut ctx,
        json!({"quality_procedure_name": "_Test Procedure Tree", "is_group": 1}),
    )?;
    let desk_user = fenced_user(&mut ctx, "quality-procedure-desk@example.com", &["Stock User"])?;
    let website_user = fenced_user(&mut ctx, "quality-procedure-website@example.com", &[])?;

    ctx.user = desk_user;
    let roots: Vec<String> = QualityProcedure::get_children(&mut ctx, None)?
        .into_iter()
        .map(|n| n.value)
        .collect();
    assert!(roots.contains(&parent.base.name));

    ctx.user = website_user;
    let refused = |r: Result<Vec<nestedset::TreeNode>>| matches!(r, Err(Error::PermissionDenied(_)));
    assert!(refused(QualityProcedure::get_children(&mut ctx, None)));
    assert!(refused(QualityProcedure::get_children(
        &mut ctx,
        Some(&parent.base.name)
    )));
    Ok(())
}

/// `get_children` dan `add_node` lewat `/api/method`: hanya POST untuk `add_node`, Website User ditolak
/// (`enforce_website_user_check` ERPNext), induk `All Quality Procedures` berarti root, `expandable` berupa 1/0.
#[test]
fn tree_methods_like_whitelist() -> Result<()> {
    let (reg, mut store) = setup()?;
    let mut ctx = ctx(&mut store, &reg);
    let form = |name: &str| {
        row(
            json!({"doctype": "Quality Procedure", "quality_procedure_name": name, "is_group": 1,
            "parent_quality_procedure": "All Quality Procedures", "is_root": "true"}),
        )
    };
    let not_permitted = method::execute(&mut ctx, api::ADD_NODE, "GET", form("Root"));
    assert!(matches!(not_permitted, Err(Error::PermissionDenied(m)) if m == "Not permitted"));
    let root = method::execute(&mut ctx, api::ADD_NODE, "POST", form("Root"))?;
    assert_eq!(root["parent_quality_procedure"], Value::Null);
    let child = row(
        json!({"doctype": "Quality Procedure", "quality_procedure_name": "Leaf",
        "parent": root["name"], "is_root": "false"}),
    );
    let leaf = method::execute(&mut ctx, api::ADD_NODE, "POST", child)?;
    assert_eq!(leaf["parent_quality_procedure"], root["name"]);

    let args =
        |parent: &Value| row(json!({"doctype": "Quality Procedure", "parent": parent, "is_root": "false"}));
    let roots = method::execute(
        &mut ctx,
        api::GET_CHILDREN,
        "GET",
        args(&json!("All Quality Procedures")),
    )?;
    assert_eq!(roots, json!([{"value": root["name"], "expandable": 1}]));
    let children = method::execute(&mut ctx, api::GET_CHILDREN, "QUERY", args(&root["name"]))?;
    assert_eq!(children, json!([{"value": leaf["name"], "expandable": 0}]));

    ctx.user = fenced_user(&mut ctx, "portal@example.com", &[])?;
    let refused = method::execute(&mut ctx, api::GET_CHILDREN, "GET", args(&Value::Null));
    assert!(
        matches!(&refused, Err(Error::PermissionDenied(m)) if m.contains("not available to Website Users")),
        "{refused:?}"
    );
    ctx.user = "Guest".into();
    let refused = method::execute(&mut ctx, api::GET_CHILDREN, "GET", args(&Value::Null));
    assert!(matches!(&refused, Err(Error::PermissionDenied(m)) if m.contains("is not whitelisted")));
    Ok(())
}
