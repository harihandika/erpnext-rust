//! Task (PRJ-02-006), port `projects/doctype/task/task.py`: pohon `parent_task` (nested set), dependensi
//! (`depends_on`, cek referensi melingkar, penjadwalan ulang tugas yang bergantung), status dan progres, serta
//! pembaruan Project. Juga job `set_tasks_as_overdue` (PRJ-08-004) dan `make_timesheet` (PRJ-06-001).
//!
//! Belum: izin Web Form dan `require_permission("Project", ..., "select")`, `get_project` (pencarian), dan
//! `get_children`/`add_node` untuk tampilan pohon.

use std::cell::Cell;
use std::collections::BTreeSet;

use frappe_core::doctypes::ToDo;
use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime, NaiveTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::nestedset;
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Result};

use crate::project::update_project;
use crate::util::{bold, int, s, text, throw};
use crate::{Task, TaskDependsOn, Timesheet, TimesheetDetail};

thread_local! {
    /// `task.flags.rescheduled` + `ignore_recursion_check`: simpan oleh penjadwalan ulang.
    static RESCHEDULED: Cell<bool> = const { Cell::new(false) };
}

fn invalid_dates<T>(message: String) -> Result<T> {
    Err(Error::validation_kind("InvalidDates", message))
}

fn midnight(d: NaiveDate) -> NaiveDateTime {
    d.and_time(NaiveTime::MIN)
}

/// `get_latest_date`: tanggal terakhir (tanggal tanpa jam dianggap tengah malam).
fn latest(dates: &[Option<NaiveDateTime>]) -> Option<NaiveDateTime> {
    dates.iter().flatten().max().copied()
}

fn task_row(ctx: &mut Ctx<'_>, name: &str) -> Result<Option<Row>> {
    if name.is_empty() {
        return Ok(None);
    }
    frappe_core::store::get(ctx.store, Task::DOCTYPE, name)
}

/// `close_all_assignments` (`Closed`) atau `assign_to.clear` (`Cancelled`) untuk ToDo terbuka dokumen ini.
pub(crate) fn set_open_todos(ctx: &mut Ctx<'_>, doctype: &str, name: &str, status: &str) -> Result<()> {
    if !ctx.registry.has(ToDo::DOCTYPE) {
        return Ok(());
    }
    let rows = ctx.store.find(
        ToDo::DOCTYPE,
        &[
            ("reference_type", Value::from(doctype)),
            ("reference_name", Value::from(name)),
            ("status", Value::from("Open")),
        ],
    )?;
    for row in rows {
        let mut todo: ToDo = document::get(ctx, text(&row, "name"))?;
        todo.status = Some(status.to_string());
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| document::save(ctx, &mut todo),
        )?;
    }
    Ok(())
}

impl Controller for Task {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let previous = document::previous(ctx, self)?;
        let is_new = previous.is_none();
        let prev = previous.clone().unwrap_or_default();
        let parent_changed = is_new || prev.parent_task != self.parent_task;
        let project_changed = is_new || prev.project != self.project;

        // validate_parent_project
        if self.parent_task.is_some() && (parent_changed || project_changed) {
            if let Some(parent) = task_row(ctx, s(&self.parent_task))? {
                let parent_project = text(&parent, "project");
                if self.project.is_none() && !parent_project.is_empty() {
                    self.project = Some(parent_project.to_string());
                    self.company = Some(text(&parent, "company").to_string()).filter(|c| !c.is_empty());
                } else if s(&self.project) != parent_project {
                    return throw(format!(
                        "Parent Task {} is not in Project {}. Pick a group task of the same project.",
                        s(&self.parent_task),
                        bold(s(&self.project))
                    ));
                }
            }
        }
        let children = ctx.store.find(
            Self::DOCTYPE,
            &[("parent_task", Value::from(self.base.name.as_str()))],
        )?;
        // validate_children_project
        if !is_new
            && prev.project != self.project
            && children.iter().any(|c| text(c, "project") != s(&self.project))
        {
            return throw(format!(
                "Task {} has child tasks in another project. Move them out of this group first.",
                self.base.name
            ));
        }
        // validate_group_has_no_children
        if !self.is_group && !is_new && prev.is_group != self.is_group && !children.is_empty() {
            let names: Vec<&str> = children.iter().map(|c| text(c, "name")).collect();
            return throw(format!(
                "Cannot convert Task to non-group because the following child Tasks exist: {}.",
                names.join(", ")
            ));
        }
        // set_default_end_date_if_missing
        if let (Some(start), None) = (self.exp_start_date, self.exp_end_date) {
            if !self.expected_time.is_zero() {
                let seconds = (self.expected_time * Decimal::from(3600)).round();
                let seconds = i64::try_from(seconds.mantissa()).unwrap_or(0) / 10i64.pow(seconds.scale());
                self.exp_end_date = Some(start + Duration::seconds(seconds));
            }
        }
        self.validate_dates(ctx, previous.as_ref(), &children)?;
        // validate_progress
        if self.progress < Decimal::ZERO || self.progress > Decimal::from(100) {
            return throw("Progress % for a task must be between 0 and 100.");
        }
        if s(&self.status) == "Completed" {
            self.progress = Decimal::from(100);
        }
        self.validate_status(ctx, previous.as_ref())?;
        // clear_completion_on_reopen
        if s(&prev.status) == "Completed" && !matches!(s(&self.status), "Completed" | "Cancelled") {
            self.completed_on = None;
            self.completed_by = None;
            if prev.progress == self.progress {
                self.progress = Decimal::ZERO;
            }
        }
        // update_depends_on
        let mut depends = String::new();
        for d in &self.depends_on {
            let task = s(&d.task);
            if !task.is_empty() && !depends.contains(task) {
                depends.push_str(task);
                depends.push(',');
            }
        }
        self.depends_on_tasks = Some(depends);
        if self.is_template {
            self.validate_template_dependencies(ctx)?;
        }
        if self.completed_on.is_some_and(|d| d > ctx.now().date()) {
            return throw("Completed On cannot be greater than Today");
        }
        // set_default_weight
        let type_changed_alone =
            !is_new && prev.r#type != self.r#type && prev.task_weight == self.task_weight;
        if self.r#type.is_some() && ((is_new && self.task_weight.is_zero()) || type_changed_alone) {
            if let Some(task_type) = frappe_core::store::get(ctx.store, "Task Type", s(&self.r#type))? {
                self.task_weight = task_type
                    .get("weight")
                    .map_or(Decimal::ZERO, frappe_core::num::flt);
            }
        }
        if let Some(parent) = task_row(ctx, s(&self.parent_task))? {
            // validate_parent_is_group
            if int(&parent, "is_group") == 0 {
                return Err(Error::validation_kind(
                    "ParentIsGroupError",
                    format!("Parent Task {} must be a Group Task", s(&self.parent_task)),
                ));
            }
            // validate_parent_not_completed
            if !matches!(s(&self.status), "Completed" | "Cancelled")
                && parent_changed
                && text(&parent, "status") == "Completed"
            {
                return throw(format!(
                    "Cannot add an open task under completed Parent Task {}.",
                    s(&self.parent_task)
                ));
            }
        }
        Ok(())
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let previous = document::previous(ctx, self)?;
        nestedset::on_update(ctx, self)?;
        if !RESCHEDULED.with(Cell::get) {
            self.check_recursion(ctx)?;
        }
        let previous_parent = previous.as_ref().and_then(|p| p.parent_task.clone());
        if previous_parent != self.parent_task {
            remove_from_parent_depends_on(ctx, previous_parent.as_deref(), &self.base.name)?;
        }
        self.reschedule_dependent_tasks(ctx, previous.as_ref())?;
        if let Some(project) = self.project.clone() {
            update_project(ctx, &project)?;
        }
        let previous_project = previous.as_ref().and_then(|p| p.project.clone());
        if previous_project.is_some() && previous_project != self.project {
            update_project(ctx, previous_project.as_deref().unwrap_or(""))?;
        }
        match s(&self.status) {
            "Completed" => set_open_todos(ctx, Self::DOCTYPE, &self.base.name, "Closed")?,
            "Cancelled" => set_open_todos(ctx, Self::DOCTYPE, &self.base.name, "Cancelled")?,
            _ => {}
        }
        self.populate_depends_on(ctx)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let children = ctx.store.find(
            Self::DOCTYPE,
            &[("parent_task", Value::from(self.base.name.as_str()))],
        )?;
        if !children.is_empty() {
            return throw("Child Task exists for this Task. You cannot delete this Task.");
        }
        remove_from_parent_depends_on(ctx, self.parent_task.as_deref(), &self.base.name)?;
        nestedset::on_trash(ctx, self)
    }

    fn after_delete(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if let Some(project) = self.project.clone() {
            update_project(ctx, &project)?;
        }
        Ok(())
    }
}

impl Task {
    fn report_date_conflict(&self, message: String, changed: bool) -> Result<()> {
        if RESCHEDULED.with(Cell::get) || !changed {
            return Ok(());
        }
        invalid_dates(message)
    }

    fn validate_dates(&self, ctx: &mut Ctx<'_>, previous: Option<&Task>, children: &[Row]) -> Result<()> {
        let is_new = previous.is_none();
        let changed_end = previous.is_none_or(|p| p.exp_end_date != self.exp_end_date);
        if let (Some(from), Some(to)) = (self.exp_start_date, self.exp_end_date) {
            if to.date() < from.date() {
                return invalid_dates(format!(
                    "{} must be after {}",
                    bold("Expected End Date"),
                    bold("Expected Start Date")
                ));
            }
        }
        if let (Some(from), Some(to)) = (self.act_start_date, self.act_end_date) {
            if to < from {
                return invalid_dates(format!(
                    "{} must be after {}",
                    bold("Actual End Date"),
                    bold("Actual Start Date")
                ));
            }
        }
        let Some(end) = self.exp_end_date else {
            return Ok(());
        };
        if let Some(parent) = task_row(ctx, s(&self.parent_task))? {
            let parent_end =
                NaiveDateTime::parse_from_str(text(&parent, "exp_end_date"), "%Y-%m-%d %H:%M:%S%.f")
                    .ok()
                    .or_else(|| {
                        NaiveDate::parse_from_str(text(&parent, "exp_end_date"), "%Y-%m-%d")
                            .ok()
                            .map(midnight)
                    });
            if let Some(parent_end) = parent_end {
                if end.date() > parent_end.date() {
                    let changed =
                        is_new || changed_end || previous.is_some_and(|p| p.parent_task != self.parent_task);
                    self.report_date_conflict(
                        format!(
                            "Expected End Date should be less than or equal to parent task's Expected End Date {}.",
                            parent_end.date().format("%d-%m-%Y")
                        ),
                        changed,
                    )?;
                }
            }
        }
        if !is_new && changed_end {
            let later: Vec<&str> = children
                .iter()
                .filter(|c| text(c, "status") != "Cancelled")
                .filter(|c| {
                    let d = text(c, "exp_end_date");
                    d.get(..10)
                        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
                        .is_some_and(|d| d > end.date())
                })
                .map(|c| text(c, "name"))
                .collect();
            if !later.is_empty() {
                self.report_date_conflict(
                    format!(
                        "Expected End Date cannot be before the Expected End Date of child tasks {}.",
                        later.join(", ")
                    ),
                    true,
                )?;
            }
        }
        Ok(())
    }

    fn validate_status(&mut self, ctx: &mut Ctx<'_>, previous: Option<&Task>) -> Result<()> {
        if self.is_template && s(&self.status) != "Template" {
            self.status = Some("Template".into());
        }
        if s(&self.status) == "Template" && !self.is_template {
            self.status = Some("Open".into());
        }
        let today = ctx.now().date();
        let overdue = self.exp_end_date.is_some_and(|d| d.date() < today);
        if s(&self.status) == "Overdue" && !overdue {
            self.status = Some(
                if self.actual_time.is_zero() {
                    "Open"
                } else {
                    "Working"
                }
                .into(),
            );
        }
        let was = previous.and_then(|p| p.status.clone());
        if s(&self.status) == "Completed" && was.as_deref() != Some("Completed") {
            for d in &self.depends_on {
                let status = task_row(ctx, s(&d.task))?
                    .map(|r| text(&r, "status").to_string())
                    .unwrap_or_default();
                if !matches!(status.as_str(), "Completed" | "Cancelled") {
                    return throw(format!(
                        "Cannot complete task {} as its dependent task {} is not completed / cancelled.",
                        bold(&self.base.name),
                        bold(s(&d.task))
                    ));
                }
            }
            if self.completed_on.is_none() {
                self.completed_on = Some(today);
            }
            set_open_todos(ctx, Self::DOCTYPE, &self.base.name, "Closed")?;
        }
        Ok(())
    }

    fn validate_template_dependencies(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if let Some(parent) = task_row(ctx, s(&self.parent_task))? {
            if int(&parent, "is_template") == 0 {
                return throw(format!(
                    "Parent Task {} is not a Template Task",
                    s(&self.parent_task)
                ));
            }
        }
        for d in &self.depends_on {
            let is_template = task_row(ctx, s(&d.task))?.is_some_and(|r| int(&r, "is_template") != 0);
            if !is_template {
                return throw(format!("Dependent Task {} is not a Template Task", s(&d.task)));
            }
        }
        Ok(())
    }

    /// `check_recursion`: tugas tidak boleh (lewat `depends_on`) bergantung pada dirinya sendiri.
    fn check_recursion(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let edges: Vec<(String, String)> = ctx
            .store
            .find(TaskDependsOn::DOCTYPE, &[("parenttype", Value::from("Task"))])?
            .iter()
            .map(|r| (text(r, "parent").to_string(), text(r, "task").to_string()))
            .collect();
        for forward in [true, false] {
            let mut seen: BTreeSet<String> = BTreeSet::new();
            let mut stack = vec![self.base.name.clone()];
            while let Some(node) = stack.pop() {
                for (parent, task) in &edges {
                    let (from, to) = if forward { (parent, task) } else { (task, parent) };
                    if *from != node {
                        continue;
                    }
                    if *to == self.base.name {
                        return Err(Error::validation_kind(
                            "CircularReferenceError",
                            "Circular Reference Error",
                        ));
                    }
                    if seen.insert(to.clone()) {
                        stack.push(to.clone());
                    }
                }
            }
        }
        Ok(())
    }

    fn schedule_end(&self) -> Option<NaiveDateTime> {
        latest(&[self.exp_end_date, self.act_end_date.map(midnight)])
    }

    /// `reschedule_dependent_tasks`: tugas yang bergantung pada tugas ini dimulai sehari setelah tugas ini selesai.
    pub(crate) fn reschedule_dependent_tasks(
        &self,
        ctx: &mut Ctx<'_>,
        previous: Option<&Task>,
    ) -> Result<()> {
        let Some(end) = self.schedule_end() else {
            return Ok(());
        };
        let rows = ctx.store.find(
            TaskDependsOn::DOCTYPE,
            &[("task", Value::from(self.base.name.as_str()))],
        )?;
        let mut dependents: Vec<String> = rows
            .iter()
            .filter(|r| text(r, "parenttype") == "Task" && text(r, "parent") != s(&self.parent_task))
            .map(|r| text(r, "parent").to_string())
            .collect();
        dependents.sort();
        dependents.dedup();
        if dependents.is_empty() {
            return Ok(());
        }
        let previous_end = previous
            .and_then(Task::schedule_end)
            .filter(|p| p.date() > end.date());
        let mut other_ends: Vec<(String, Option<NaiveDateTime>)> = Vec::new();
        if previous_end.is_some() {
            for dependent in &dependents {
                let task: Task = document::get(ctx, dependent)?;
                let mut best = None;
                for d in task.depends_on.iter().filter(|d| s(&d.task) != self.base.name) {
                    if let Ok(other) = document::get::<Task>(ctx, s(&d.task)) {
                        best = latest(&[best, other.schedule_end()]);
                    }
                }
                other_ends.push((dependent.clone(), best));
            }
        }
        for name in dependents {
            let mut task: Task = document::get(ctx, &name)?;
            if task.project != self.project {
                continue;
            }
            let Some(start) = task.exp_start_date else {
                continue;
            };
            if !matches!(s(&task.status), "Open" | "Working" | "Overdue") {
                continue;
            }
            if start <= end {
                task.move_to_start_after(end);
            } else if let Some(previous_end) =
                previous_end.filter(|p| start.date() == p.date() + Duration::days(1))
            {
                let other = other_ends.iter().find(|(n, _)| *n == name).and_then(|(_, e)| *e);
                let new_end = latest(&[Some(end), other]).unwrap_or(end);
                if new_end.date() >= previous_end.date() {
                    continue;
                }
                task.move_to_start_after(new_end);
            } else {
                continue;
            }
            let was = RESCHEDULED.with(|r| r.replace(true));
            let saved = document::save(ctx, &mut task);
            RESCHEDULED.with(|r| r.set(was));
            saved?;
        }
        Ok(())
    }

    fn move_to_start_after(&mut self, end: NaiveDateTime) {
        let Some(start) = self.exp_start_date else {
            return;
        };
        let new_start = (end.date() + Duration::days(1)).and_time(start.time());
        let shift = new_start - start;
        self.exp_start_date = Some(new_start);
        if let Some(e) = self.exp_end_date {
            self.exp_end_date = Some(e + shift);
        }
    }

    /// `populate_depends_on`: tugas anak masuk `depends_on` induknya.
    fn populate_depends_on(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(parent_name) = self.parent_task.clone().filter(|p| !p.is_empty()) else {
            return Ok(());
        };
        let mut parent: Task = document::get(ctx, &parent_name)?;
        if parent.depends_on.iter().any(|d| s(&d.task) == self.base.name) {
            return Ok(());
        }
        parent.depends_on.push(TaskDependsOn {
            task: Some(self.base.name.clone()),
            subject: self.subject.clone(),
            ..TaskDependsOn::default()
        });
        document::save(ctx, &mut parent)
    }
}

fn remove_from_parent_depends_on(ctx: &mut Ctx<'_>, parent: Option<&str>, task: &str) -> Result<()> {
    let Some(parent) = parent.filter(|p| !p.is_empty()) else {
        return Ok(());
    };
    let Ok(mut doc) = document::get::<Task>(ctx, parent) else {
        return Ok(());
    };
    let before = doc.depends_on.len();
    doc.depends_on.retain(|d| s(&d.task) != task);
    if doc.depends_on.len() == before {
        return Ok(());
    }
    ctx.with_flags(
        |f| f.ignore_permissions = true,
        |ctx| document::save(ctx, &mut doc),
    )
}

/// `set_multiple_status`.
pub fn set_multiple_status(ctx: &mut Ctx<'_>, names: &[&str], status: &str) -> Result<()> {
    for name in names {
        let mut task: Task = document::get(ctx, name)?;
        task.status = Some(status.to_string());
        document::save(ctx, &mut task)?;
    }
    Ok(())
}

/// `check_if_child_exists`: nama tugas anak.
pub fn check_if_child_exists(ctx: &mut Ctx<'_>, name: &str) -> Result<Vec<String>> {
    let task: Task = document::get(ctx, name)?;
    let row = match frappe_core::meta::serde_json::to_value(&task)? {
        Value::Object(r) => r,
        _ => Row::new(),
    };
    frappe_core::permissions::check(ctx, Task::DOCTYPE, frappe_core::Perm::Read, Some(&row))?;
    Ok(ctx
        .store
        .find(Task::DOCTYPE, &[("parent_task", Value::from(name))])?
        .iter()
        .map(|r| text(r, "name").to_string())
        .collect())
}

/// Method Python yang digantikan [`set_tasks_as_overdue`].
pub const OVERDUE_JOB: &str = "erpnext.projects.doctype.task.task.set_tasks_as_overdue";

/// `set_tasks_as_overdue`: tugas yang lewat tanggal akhir menjadi `Overdue` (Pending Review menunggu tanggal
/// review), lalu Project-nya diperbarui.
pub fn set_tasks_as_overdue(ctx: &mut Ctx<'_>) -> Result<()> {
    let today = ctx.now().date();
    for row in ctx.store.find(Task::DOCTYPE, &[])? {
        let status = text(&row, "status");
        if matches!(status, "Cancelled" | "Completed" | "Template" | "Overdue") {
            continue;
        }
        let end = text(&row, "exp_end_date")
            .get(..10)
            .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
        if !end.is_some_and(|d| d < today) {
            continue;
        }
        if status == "Pending Review" {
            let review = text(&row, "review_date")
                .get(..10)
                .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
            if review.is_some_and(|d| d > today) {
                continue;
            }
        }
        let name = text(&row, "name").to_string();
        frappe_core::store::set_value(
            ctx.store,
            Task::DOCTYPE,
            &name,
            &[("status", Value::from("Overdue"))],
        )?;
        let project = text(&row, "project").to_string();
        if !project.is_empty() {
            update_project(ctx, &project)?;
        }
    }
    Ok(())
}

/// `make_timesheet` (Task -> Timesheet): Timesheet baru yang belum disimpan dengan satu baris waktu.
pub fn make_timesheet(ctx: &mut Ctx<'_>, task: &str) -> Result<Timesheet> {
    let source: Task = document::get(ctx, task)?;
    let mut timesheet: Timesheet = document::new_doc(ctx)?;
    timesheet.company = source.company.clone();
    timesheet.department = source.department.clone();
    timesheet.parent_project = source.project.clone();
    timesheet.time_logs.push(TimesheetDetail {
        hours: source.actual_time,
        completed: s(&source.status) == "Completed",
        project: source.project.clone(),
        task: Some(source.base.name.clone()),
        ..TimesheetDetail::default()
    });
    Ok(timesheet)
}
