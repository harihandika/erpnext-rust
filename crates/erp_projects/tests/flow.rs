//! Task, Project, Project Template, dan Timesheet. Port sebagian `test_task.py`, `test_project.py`, dan
//! `test_timesheet.py`. Berjalan di memori dan PostgreSQL.

use erp_projects::*;
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{
    CORE_DOCTYPE_JSON, Controller, Ctx, Registry, Result, Row, builtin, defaults, document, method, single,
    store, test_store, users,
};

// PostgreSQL di CI kehabisan lock bila banyak skema tes dibuat sekaligus; sementara sampai `frappe_core`
// membuat skema secara bertahap, tes di file ini berjalan satu per satu.
static DB: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock_db() -> std::sync::MutexGuard<'static, ()> {
    DB.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_projects::register(&mut reg)?;
    Ok(reg)
}

fn insert<T: Controller>(ctx: &mut Ctx<'_>, v: Value) -> Result<T> {
    let mut d: T = serde_json::from_value(v)?;
    document::insert(ctx, &mut d)?;
    Ok(d)
}

fn message<T>(result: Result<T>) -> String {
    match result {
        Err(e) => e.to_string(),
        Ok(_) => String::from("tidak ada galat"),
    }
}

fn row(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Row> {
    Ok(store::get(ctx.store, doctype, name)?.unwrap_or_default())
}

fn day(d: &str) -> NaiveDate {
    NaiveDate::parse_from_str(d, "%Y-%m-%d").unwrap_or_default()
}

fn at(d: &str, time: &str) -> String {
    format!("{d} {time}")
}

fn task(ctx: &mut Ctx<'_>, name: &str) -> Result<Task> {
    document::get(ctx, name)
}

fn start_of(t: &Task) -> Option<NaiveDate> {
    t.exp_start_date.map(|d| d.date())
}

fn end_of(t: &Task) -> Option<NaiveDate> {
    t.exp_end_date.map(|d| d.date())
}

fn new_task(ctx: &mut Ctx<'_>, subject: &str, start: &str, end: &str, extra: Value) -> Result<Task> {
    let mut v = json!({"subject": subject, "status": "Open", "exp_start_date": at(start, "00:00:00"),
        "exp_end_date": at(end, "00:00:00")});
    if let (Some(obj), Value::Object(more)) = (v.as_object_mut(), extra) {
        obj.extend(more);
    }
    insert(ctx, v)
}

fn new_project(ctx: &mut Ctx<'_>, name: &str, method: &str) -> Result<Project> {
    insert(
        ctx,
        json!({"project_name": name, "company": "_Test Company", "percent_complete_method": method}),
    )
}

fn setup(ctx: &mut Ctx<'_>) -> Result<()> {
    ctx.flags.ignore_links = true;
    users::add_user(ctx, "Administrator", "Administrator", &[])
}

#[test]
fn task_dependencies_reschedule_and_recursion() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    let project = new_project(&mut ctx, "_Test Project", "Task Completion")?;
    let p = json!({"project": project.base.name});
    // test_reschedule_dependent_task
    let t1 = new_task(&mut ctx, "_Test Task 1", "2026-03-01", "2026-03-11", p.clone())?;
    let mut extra = p.clone();
    extra["depends_on"] = json!([{"task": t1.base.name}]);
    let t2 = new_task(&mut ctx, "_Test Task 2", "2026-03-12", "2026-03-16", extra)?;
    let mut extra = p.clone();
    extra["depends_on"] = json!([{"task": t2.base.name}]);
    let t3 = new_task(&mut ctx, "_Test Task 3", "2026-03-12", "2026-03-16", extra)?;
    let mut first = task(&mut ctx, &t1.base.name)?;
    first.exp_end_date = Some(day("2026-03-21").and_hms_opt(0, 0, 0).unwrap_or_default());
    document::save(&mut ctx, &mut first)?;
    let second = task(&mut ctx, &t2.base.name)?;
    assert_eq!(start_of(&second), Some(day("2026-03-22")));
    assert_eq!(end_of(&second), Some(day("2026-03-26")));
    let third = task(&mut ctx, &t3.base.name)?;
    assert_eq!(start_of(&third), Some(day("2026-03-27")));
    assert_eq!(end_of(&third), Some(day("2026-03-31")));

    // test_circular_reference
    let mut first = task(&mut ctx, &t1.base.name)?;
    first.depends_on.push(TaskDependsOn {
        task: Some(t3.base.name.clone()),
        ..TaskDependsOn::default()
    });
    let e = message(document::save(&mut ctx, &mut first));
    assert!(e.contains("Circular Reference Error"), "{e}");

    // Tugas belum bisa selesai sebelum tugas yang menjadi dependensinya selesai.
    let mut second = task(&mut ctx, &t2.base.name)?;
    second.status = Some(String::from("Completed"));
    let e = message(document::save(&mut ctx, &mut second));
    assert!(e.contains("is not completed / cancelled"), "{e}");

    // test_completing_sets_completed_on dan test_set_multiple_status
    task::set_multiple_status(&mut ctx, &[&t1.base.name], "Completed")?;
    let done = task(&mut ctx, &t1.base.name)?;
    assert_eq!(done.completed_on, Some(ctx.now().date()));
    assert_eq!(done.progress, Decimal::from(100));
    let project_row = row(&mut ctx, "Project", &project.base.name)?;
    assert_eq!(
        project_row.get("percent_complete").map(frappe_core::num::flt),
        Some(Decimal::new(3333, 2))
    );

    // test_reopen_completed_task
    let mut reopened = task(&mut ctx, &t1.base.name)?;
    reopened.status = Some(String::from("Open"));
    document::save(&mut ctx, &mut reopened)?;
    let reopened = task(&mut ctx, &t1.base.name)?;
    assert_eq!(reopened.completed_on, None);
    assert_eq!(reopened.progress, Decimal::ZERO);

    // test_negative_progress
    let e = message(new_task(
        &mut ctx,
        "_Test Task 4",
        "2026-03-01",
        "2026-03-02",
        json!({"progress": -1}),
    ));
    assert!(
        e.contains("Progress % for a task must be between 0 and 100"),
        "{e}"
    );
    // tanggal akhir sebelum tanggal mulai
    let e = message(new_task(
        &mut ctx,
        "_Test Task 5",
        "2026-03-05",
        "2026-03-02",
        json!({}),
    ));
    assert!(e.contains("must be after"), "{e}");
    Ok(())
}

#[test]
fn task_tree_and_overdue() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    let project = new_project(&mut ctx, "_Test Project", "Task Completion")?;
    let plain = new_task(&mut ctx, "Bukan grup", "2026-03-01", "2026-03-10", json!({}))?;
    // test_parent_task_must_be_group
    let e = message(new_task(
        &mut ctx,
        "Anak",
        "2026-03-01",
        "2026-03-02",
        json!({"parent_task": plain.base.name}),
    ));
    assert!(e.contains("must be a Group Task"), "{e}");

    let group = new_task(
        &mut ctx,
        "Grup",
        "2026-03-01",
        "2026-03-10",
        json!({"is_group": 1, "project": project.base.name}),
    )?;
    // test_child_takes_the_company_of_the_inherited_project: proyek diwarisi dari induk.
    let child = new_task(
        &mut ctx,
        "Anak",
        "2026-03-01",
        "2026-03-05",
        json!({"parent_task": group.base.name}),
    )?;
    assert_eq!(child.project.as_deref(), Some(project.base.name.as_str()));
    // test_child_task_registers_in_parent_depends_on
    let parent = task(&mut ctx, &group.base.name)?;
    assert!(
        parent
            .depends_on
            .iter()
            .any(|d| d.task.as_deref() == Some(child.base.name.as_str()))
    );
    // test_group_cannot_end_before_its_child
    let e = message(new_task(
        &mut ctx,
        "Anak lewat",
        "2026-03-01",
        "2026-03-20",
        json!({"parent_task": group.base.name}),
    ));
    assert!(e.contains("parent task's Expected End Date"), "{e}");
    // test_group_with_children_cannot_become_non_group
    let mut parent = task(&mut ctx, &group.base.name)?;
    parent.is_group = false;
    let e = message(document::save(&mut ctx, &mut parent));
    assert!(e.contains("Cannot convert Task to non-group"), "{e}");
    // test_cannot_delete_task_with_children
    let e = message(document::delete::<Task>(&mut ctx, &group.base.name));
    assert!(e.contains("Child Task exists"), "{e}");
    assert_eq!(
        task::check_if_child_exists(&mut ctx, &group.base.name)?,
        vec![child.base.name.clone()]
    );
    // Menghapus anak mengeluarkannya dari depends_on induk.
    document::delete::<Task>(&mut ctx, &child.base.name)?;
    let parent = task(&mut ctx, &group.base.name)?;
    assert!(parent.depends_on.is_empty());

    // test_overdue dan test_template_task_is_not_overdue
    let today = ctx.now().date();
    let past = (today - Duration::days(3)).to_string();
    let late = new_task(
        &mut ctx,
        "Telat",
        &past,
        &past,
        json!({"project": project.base.name}),
    )?;
    let template = new_task(&mut ctx, "Templat", &past, &past, json!({"is_template": 1}))?;
    let due = today.to_string();
    let due_today = new_task(&mut ctx, "Hari ini", &due, &due, json!({}))?;
    task::set_tasks_as_overdue(&mut ctx)?;
    let status = |ctx: &mut Ctx<'_>, name: &str| -> Result<String> {
        Ok(row(ctx, "Task", name)?
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string())
    };
    assert_eq!(status(&mut ctx, &late.base.name)?, "Overdue");
    assert_eq!(status(&mut ctx, &template.base.name)?, "Template");
    assert_eq!(status(&mut ctx, &due_today.base.name)?, "Open");
    // test_overdue_cleared_when_end_date_moves_out
    let mut moved = task(&mut ctx, &late.base.name)?;
    moved.exp_end_date = Some(
        (today + Duration::days(2))
            .and_hms_opt(0, 0, 0)
            .unwrap_or_default(),
    );
    document::save(&mut ctx, &mut moved)?;
    assert_eq!(status(&mut ctx, &late.base.name)?, "Open");

    // make_timesheet
    let sheet = task::make_timesheet(&mut ctx, &late.base.name)?;
    assert_eq!(sheet.parent_project.as_deref(), Some(project.base.name.as_str()));
    assert_eq!(sheet.time_logs.len(), 1);
    Ok(())
}

#[test]
fn project_percent_complete() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    let with_tasks = |ctx: &mut Ctx<'_>, method: &str| -> Result<(Project, Vec<String>)> {
        let project = new_project(ctx, &format!("Proyek {method}"), method)?;
        let mut names = Vec::new();
        for i in 0..2 {
            let t = new_task(
                ctx,
                &format!("{method} {i}"),
                "2026-03-01",
                "2026-03-02",
                json!({"project": project.base.name}),
            )?;
            names.push(t.base.name);
        }
        Ok((project, names))
    };
    let percent = |ctx: &mut Ctx<'_>, name: &str| -> Result<(Decimal, String)> {
        let p: Project = document::get(ctx, name)?;
        Ok((p.percent_complete, p.status.unwrap_or_default()))
    };

    // test_percent_complete_by_task_completion
    let (project, tasks) = with_tasks(&mut ctx, "Task Completion")?;
    task::set_multiple_status(&mut ctx, &[&tasks[0]], "Completed")?;
    assert_eq!(
        percent(&mut ctx, &project.base.name)?,
        (Decimal::from(50), String::from("Open"))
    );
    // test_completed_status_is_refused_until_tasks_are_done
    let mut p: Project = document::get(&mut ctx, &project.base.name)?;
    p.status = Some(String::from("Completed"));
    let e = message(document::save(&mut ctx, &mut p));
    assert!(e.contains("is only 50% complete"), "{e}");
    task::set_multiple_status(&mut ctx, &[&tasks[1]], "Cancelled")?;
    assert_eq!(
        percent(&mut ctx, &project.base.name)?,
        (Decimal::from(100), String::from("Completed"))
    );

    // test_percent_complete_by_task_progress
    let (project, tasks) = with_tasks(&mut ctx, "Task Progress")?;
    store::set_value(ctx.store, "Task", &tasks[0], &[("progress", json!(50))])?;
    store::set_value(ctx.store, "Task", &tasks[1], &[("progress", json!(100))])?;
    project::update_project(&mut ctx, &project.base.name)?;
    assert_eq!(
        percent(&mut ctx, &project.base.name)?,
        (Decimal::from(75), String::from("Open"))
    );

    // test_percent_complete_by_task_weight
    let (project, tasks) = with_tasks(&mut ctx, "Task Weight")?;
    store::set_value(
        ctx.store,
        "Task",
        &tasks[0],
        &[("progress", json!(100)), ("task_weight", json!(3))],
    )?;
    store::set_value(
        ctx.store,
        "Task",
        &tasks[1],
        &[("progress", json!(0)), ("task_weight", json!(1))],
    )?;
    project::update_project(&mut ctx, &project.base.name)?;
    assert_eq!(
        percent(&mut ctx, &project.base.name)?,
        (Decimal::from(75), String::from("Open"))
    );

    // test_unfinished_task_does_not_round_project_to_completed
    assert_eq!(
        project::round_percent_complete(Decimal::new(99999, 3), true),
        Decimal::new(9999, 2)
    );
    assert_eq!(
        project::round_percent_complete(Decimal::from(40), false),
        Decimal::from(100)
    );

    // test_percent_complete_manual
    let (project, tasks) = with_tasks(&mut ctx, "Manual")?;
    let mut p: Project = document::get(&mut ctx, &project.base.name)?;
    p.percent_complete = Decimal::from(42);
    document::save(&mut ctx, &mut p)?;
    task::set_multiple_status(&mut ctx, &[&tasks[0]], "Completed")?;
    assert_eq!(percent(&mut ctx, &project.base.name)?.0, Decimal::from(42));
    let mut p: Project = document::get(&mut ctx, &project.base.name)?;
    p.percent_complete = Decimal::from(150);
    let e = message(document::save(&mut ctx, &mut p));
    assert!(e.contains("% Complete must be between 0 and 100"), "{e}");
    let mut p: Project = document::get(&mut ctx, &project.base.name)?;
    p.status = Some(String::from("Completed"));
    document::save(&mut ctx, &mut p)?;
    assert_eq!(percent(&mut ctx, &project.base.name)?.0, Decimal::from(100));

    // test_project_having_no_tasks_complete
    let mut empty = new_project(&mut ctx, "Kosong", "Task Completion")?;
    assert_eq!(empty.percent_complete, Decimal::ZERO);
    empty.status = Some(String::from("Completed"));
    document::save(&mut ctx, &mut empty)?;
    assert_eq!(empty.percent_complete_method.as_deref(), Some("Manual"));
    assert_eq!(empty.percent_complete, Decimal::from(100));

    // tanggal proyek
    let e = message(insert::<Project>(
        &mut ctx,
        json!({"project_name": "Tanggal", "company": "_Test Company",
            "expected_start_date": "2026-03-05", "expected_end_date": "2026-03-01"}),
    ));
    assert!(e.contains("must be after"), "{e}");
    // Project Template nonaktif
    ctx.store.insert(
        "Project Template",
        serde_json::from_value(json!({"name": "Mati", "disabled": 1, "docstatus": 0}))?,
    )?;
    let e = message(insert::<Project>(
        &mut ctx,
        json!({"project_name": "Templat mati", "company": "_Test Company", "project_template": "Mati"}),
    ));
    assert!(e.contains("is disabled"), "{e}");
    Ok(())
}

#[test]
fn project_from_template() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    let template_task = |ctx: &mut Ctx<'_>, subject: &str, extra: Value| -> Result<Task> {
        let mut v = json!({"subject": subject, "is_template": 1});
        if let (Some(obj), Value::Object(more)) = (v.as_object_mut(), extra) {
            obj.extend(more);
        }
        insert(ctx, v)
    };
    let a = template_task(&mut ctx, "A", json!({"start": 0, "duration": 2}))?;
    let b = template_task(
        &mut ctx,
        "B",
        json!({"start": 3, "duration": 1, "depends_on": [{"task": a.base.name}]}),
    )?;
    let group = template_task(
        &mut ctx,
        "Grup",
        json!({"start": 0, "duration": 6, "is_group": 1}),
    )?;
    let child = template_task(
        &mut ctx,
        "Anak",
        json!({"start": 1, "duration": 2, "parent_task": group.base.name, "expected_time": 4,
            "is_milestone": 1}),
    )?;
    assert_eq!(a.status.as_deref(), Some("Template"));
    let names = [&a, &b, &group, &child].map(|t| t.base.name.clone());
    insert::<ProjectTemplate>(
        &mut ctx,
        json!({"name": "Templat", "tasks": names.iter().map(|t| json!({"task": t})).collect::<Vec<_>>()}),
    )?;
    // Hari libur pada tanggal mulai menggeser tugas A dan tugas yang bergantung padanya.
    ctx.store.insert(
        "Holiday",
        serde_json::from_value(
            json!({"name": "libur-1", "parent": "Libur", "parenttype": "Holiday List",
            "parentfield": "holidays", "holiday_date": "2026-01-05", "is_half_day": 0, "docstatus": 0,
            "idx": 1}),
        )?,
    )?;
    let project: Project = insert(
        &mut ctx,
        json!({"project_name": "Dari templat", "company": "_Test Company", "project_template": "Templat",
            "expected_start_date": "2026-01-05", "holiday_list": "Libur"}),
    )?;
    let mut tasks: Vec<Task> = Vec::new();
    for r in ctx
        .store
        .find("Task", &[("project", Value::from(project.base.name.as_str()))])?
    {
        let name = r.get("name").and_then(Value::as_str).unwrap_or("").to_string();
        tasks.push(task(&mut ctx, &name)?);
    }
    assert_eq!(tasks.len(), 4);
    let by_subject = |subject: &str| {
        tasks
            .iter()
            .find(|t| t.subject.as_deref() == Some(subject))
            .cloned()
    };
    let (Some(pa), Some(pb), Some(pg), Some(pc)) = (
        by_subject("A"),
        by_subject("B"),
        by_subject("Grup"),
        by_subject("Anak"),
    ) else {
        panic!("tugas templat tidak tersalin");
    };
    assert_eq!(
        (start_of(&pa), end_of(&pa)),
        (Some(day("2026-01-06")), Some(day("2026-01-08")))
    );
    // B dimulai 01-08 (tidak libur), lalu dijadwalkan ulang ke sehari setelah A selesai.
    assert_eq!(
        (start_of(&pb), end_of(&pb)),
        (Some(day("2026-01-09")), Some(day("2026-01-10")))
    );
    assert_eq!(pb.depends_on.len(), 1);
    assert_eq!(pb.depends_on[0].task.as_deref(), Some(pa.base.name.as_str()));
    assert_eq!(pc.parent_task.as_deref(), Some(pg.base.name.as_str()));
    assert!(
        pg.depends_on
            .iter()
            .any(|d| d.task.as_deref() == Some(pc.base.name.as_str()))
    );
    assert_eq!(pc.template_task.as_deref(), Some(child.base.name.as_str()));
    assert_eq!(pc.expected_time, Decimal::from(4));
    assert!(pc.is_milestone);
    assert!(pa.status.as_deref() == Some("Open") && !pa.is_template);
    Ok(())
}

fn time_log(from: &str, to: &str, extra: Value) -> Value {
    let mut v = json!({"from_time": from, "to_time": to});
    if let (Some(obj), Value::Object(more)) = (v.as_object_mut(), extra) {
        obj.extend(more);
    }
    v
}

#[test]
fn timesheet_costs_overlap_and_task_update() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    insert::<ActivityType>(
        &mut ctx,
        json!({"activity_type": "Dev", "costing_rate": 10, "billing_rate": 20}),
    )?;
    let project = new_project(&mut ctx, "_Test Project", "Task Completion")?;
    let t = new_task(
        &mut ctx,
        "Kerja",
        "2026-01-05",
        "2026-01-09",
        json!({"project": project.base.name}),
    )?;
    let log = time_log(
        "2026-01-05 09:00:00",
        "2026-01-05 11:00:00",
        json!({"activity_type": "Dev", "is_billable": 1, "task": t.base.name}),
    );
    let mut sheet: Timesheet = insert(&mut ctx, json!({"company": "_Test Company", "time_logs": [log]}))?;
    let first = &sheet.time_logs[0];
    assert_eq!(first.hours, Decimal::from(2));
    assert_eq!(first.billing_hours, Decimal::from(2));
    assert_eq!(first.costing_amount, Decimal::from(20));
    assert_eq!(first.billing_amount, Decimal::from(40));
    assert_eq!(first.project.as_deref(), Some(project.base.name.as_str()));
    assert_eq!(sheet.total_billable_amount, Decimal::from(40));
    assert_eq!(sheet.exchange_rate, Decimal::ONE);
    assert_eq!(sheet.status.as_deref(), Some("Draft"));
    assert_eq!(sheet.start_date, Some(day("2026-01-05")));
    assert_eq!(sheet.user.as_deref(), Some("Administrator"));

    document::submit(&mut ctx, &mut sheet)?;
    assert_eq!(sheet.status.as_deref(), Some("Submitted"));
    let worked = task(&mut ctx, &t.base.name)?;
    assert_eq!(worked.status.as_deref(), Some("Working"));
    assert_eq!(worked.actual_time, Decimal::from(2));
    assert_eq!(worked.total_costing_amount, Decimal::from(20));
    assert_eq!(worked.act_start_date, Some(day("2026-01-05")));
    let p: Project = document::get(&mut ctx, &project.base.name)?;
    assert_eq!(p.actual_time, Decimal::from(2));
    assert_eq!(p.total_costing_amount, Decimal::from(20));
    assert_eq!(p.total_billable_amount, Decimal::from(40));
    assert_eq!(p.actual_start_date, Some(day("2026-01-05")));

    // make_sales_invoice: dokumen belum tersimpan dengan baris timesheet yang belum ditagih.
    let args = json!({"source_name": sheet.base.name, "item_code": "Jasa"});
    let invoice = method::execute(
        &mut ctx,
        "erpnext.projects.doctype.timesheet.timesheet.make_sales_invoice",
        "POST",
        args.as_object().cloned().unwrap_or_default(),
    )?;
    assert_eq!(invoice["project"], json!(project.base.name));
    assert_eq!(invoice["items"][0]["qty"], json!(2.0));
    assert_eq!(invoice["items"][0]["rate"], json!(20.0));
    assert_eq!(invoice["total_billing_amount"], json!(40.0));
    assert_eq!(invoice["timesheets"].as_array().map(Vec::len), Some(1));

    // test_user_time_overlap
    let overlap = time_log("2026-01-05 10:00:00", "2026-01-05 12:00:00", json!({}));
    let e = message(insert::<Timesheet>(
        &mut ctx,
        json!({"time_logs": [overlap.clone()]}),
    ));
    assert!(e.contains("is overlapping with"), "{e}");
    // Baris yang saling menimpa dalam satu Timesheet.
    let a = time_log("2026-01-06 09:00:00", "2026-01-06 11:00:00", json!({}));
    let b = time_log("2026-01-06 10:00:00", "2026-01-06 12:00:00", json!({}));
    let e = message(insert::<Timesheet>(
        &mut ctx,
        json!({"time_logs": [a.clone(), b]}),
    ));
    assert!(e.contains("is overlapping with"), "{e}");
    // test_timesheet_not_overlapping_with_continuous_timelogs
    let c = time_log("2026-01-06 11:00:00", "2026-01-06 12:00:00", json!({}));
    insert::<Timesheet>(&mut ctx, json!({"time_logs": [a, c]}))?;
    single::set_value(
        &mut ctx,
        "Projects Settings",
        &[("ignore_user_time_overlap", json!(1))],
    )?;
    insert::<Timesheet>(&mut ctx, json!({"time_logs": [overlap]}))?;

    // Tugas selesai lewat baris yang ditandai selesai, pada tanggal baris itu.
    let done = time_log(
        "2026-01-07 09:00:00",
        "2026-01-07 10:30:00",
        json!({"task": t.base.name, "completed": 1}),
    );
    let mut closing: Timesheet = insert(&mut ctx, json!({"time_logs": [done]}))?;
    assert_eq!(closing.time_logs[0].hours, Decimal::new(15, 1));
    assert_eq!(closing.time_logs[0].billing_hours, Decimal::ZERO);
    document::submit(&mut ctx, &mut closing)?;
    let completed = task(&mut ctx, &t.base.name)?;
    assert_eq!(completed.status.as_deref(), Some("Completed"));
    assert_eq!(completed.completed_on, Some(day("2026-01-07")));
    assert_eq!(completed.actual_time, Decimal::new(35, 1));

    // Pembatalan menghitung ulang waktu Task dan Project.
    document::cancel(&mut ctx, &mut sheet)?;
    assert_eq!(sheet.status.as_deref(), Some("Cancelled"));
    let after = task(&mut ctx, &t.base.name)?;
    assert_eq!(after.actual_time, Decimal::new(15, 1));
    let p: Project = document::get(&mut ctx, &project.base.name)?;
    assert_eq!(p.actual_time, Decimal::new(15, 1));
    assert_eq!(p.total_costing_amount, Decimal::ZERO);
    Ok(())
}

#[test]
fn timesheet_validations_and_exchange_rate() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    let project = new_project(&mut ctx, "_Test Project", "Task Completion")?;
    let other = new_project(&mut ctx, "Lain", "Task Completion")?;
    let t = new_task(
        &mut ctx,
        "Kerja",
        "2026-01-05",
        "2026-01-09",
        json!({"project": project.base.name}),
    )?;
    let e = message(insert::<Timesheet>(
        &mut ctx,
        json!({"time_logs": [time_log("2026-01-05 11:00:00", "2026-01-05 09:00:00", json!({}))]}),
    ));
    assert!(e.contains("To Time cannot be before From Time"), "{e}");
    let e = message(insert::<Timesheet>(
        &mut ctx,
        json!({"parent_project": other.base.name,
            "time_logs": [time_log("2026-01-05 09:00:00", "2026-01-05 10:00:00", json!({"task": t.base.name}))]}),
    ));
    assert!(
        e.contains("Project must be same as the one set in the Timesheet"),
        "{e}"
    );
    let e = message(insert::<Timesheet>(
        &mut ctx,
        json!({"time_logs": [time_log("2026-01-05 09:00:00", "2026-01-05 10:00:00",
            json!({"task": t.base.name, "project": other.base.name}))]}),
    ));
    assert!(e.contains("does not belong to Project"), "{e}");
    // test_timesheet_on_cancelled_task
    task::set_multiple_status(&mut ctx, &[&t.base.name], "Cancelled")?;
    let e = message(insert::<Timesheet>(
        &mut ctx,
        json!({"time_logs": [time_log("2026-01-05 09:00:00", "2026-01-05 10:00:00", json!({"task": t.base.name}))]}),
    ));
    assert!(e.contains("Cannot log time against cancelled Tasks"), "{e}");
    // Activity Type nonaktif
    insert::<ActivityType>(&mut ctx, json!({"activity_type": "Lama", "disabled": 1}))?;
    let e = message(insert::<Timesheet>(
        &mut ctx,
        json!({"time_logs": [time_log("2026-01-05 09:00:00", "2026-01-05 10:00:00",
            json!({"activity_type": "Lama"}))]}),
    ));
    assert!(e.contains("is disabled"), "{e}");
    // test_logs_entered_with_hours / test_time_log_without_from_time
    let sheet: Timesheet = insert(
        &mut ctx,
        json!({"time_logs": [{"to_time": "2026-01-08 12:00:00", "hours": 3}, {"from_time": "2026-01-09 08:00:00", "hours": 2}]}),
    )?;
    let expect = |s: &str| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok();
    assert_eq!(sheet.time_logs[0].from_time, expect("2026-01-08 09:00:00"));
    assert_eq!(sheet.time_logs[1].to_time, expect("2026-01-09 10:00:00"));
    assert_eq!(sheet.total_hours, Decimal::from(5));

    // Kurs: mata uang asing tanpa Currency Exchange tidak bisa di-submit, lalu kurs diambil pada tanggal mulai.
    defaults::set_default(&mut ctx, "currency", Some("IDR"), "__default")?;
    let mut foreign: Timesheet = insert(
        &mut ctx,
        json!({"currency": "USD", "time_logs": [time_log("2026-01-12 09:00:00", "2026-01-12 10:00:00",
            json!({"is_billable": 1, "billing_rate": 5}))]}),
    )?;
    assert_eq!(foreign.exchange_rate, Decimal::ZERO);
    let e = message(document::submit(&mut ctx, &mut foreign));
    assert!(e.contains("No exchange rate was found for USD to IDR"), "{e}");
    let mut foreign: Timesheet = document::get(&mut ctx, &foreign.base.name)?;
    ctx.store.insert(
        "Currency Exchange",
        serde_json::from_value(
            json!({"name": "USD-IDR", "date": "2026-01-01", "from_currency": "USD",
            "to_currency": "IDR", "exchange_rate": 16000, "for_selling": 1, "for_buying": 1,
            "docstatus": 0}),
        )?,
    )?;
    document::save(&mut ctx, &mut foreign)?;
    assert_eq!(foreign.exchange_rate, Decimal::from(16000));
    assert_eq!(foreign.time_logs[0].base_billing_amount, Decimal::from(80000));
    document::submit(&mut ctx, &mut foreign)?;

    // Tarif karyawan dari Activity Cost; tarif umum untuk karyawan tanpa tarif sendiri.
    insert::<ActivityType>(
        &mut ctx,
        json!({"activity_type": "Rapat", "costing_rate": 1, "billing_rate": 2}),
    )?;
    assert_eq!(
        timesheet::get_activity_cost(&mut ctx, "E1", "Rapat", "", "")?,
        Some((Decimal::ONE, Decimal::from(2)))
    );
    insert::<ActivityCost>(
        &mut ctx,
        json!({"activity_type": "Rapat", "costing_rate": 3, "billing_rate": 4}),
    )?;
    insert::<ActivityCost>(
        &mut ctx,
        json!({"activity_type": "Rapat", "employee": "E1", "employee_name": "Ani", "costing_rate": 5,
            "billing_rate": 6}),
    )?;
    assert_eq!(
        timesheet::get_activity_cost(&mut ctx, "E1", "Rapat", "", "")?,
        Some((Decimal::from(5), Decimal::from(6)))
    );
    assert_eq!(
        timesheet::get_activity_cost(&mut ctx, "E2", "Rapat", "", "")?,
        Some((Decimal::from(3), Decimal::from(4)))
    );
    Ok(())
}
