//! Project (PRJ-02-002), port `projects/doctype/project/project.py`: persentase selesai (Manual, Task
//! Completion, Task Progress, Task Weight), biaya dari Timesheet yang di-submit, margin kotor, validasi tanggal,
//! dan salinan tugas dari Project Template (offset `start`/`duration`, lompat hari libur, induk dan
//! dependensi).
//!
//! Pengguna proyek diberi DocShare baca. Belum: email undangan pengguna (`send_welcome_email`), `onload` ringkasan
//! aktivitas, portal, dan email progres harian. Biaya pembelian, penjualan, tagihan, dan material dihitung
//! `crate::costing`.

use std::collections::BTreeSet;

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::{Datelike, Duration, NaiveDate, NaiveTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Perm, Result, permissions, single, users};

use crate::costing::{ProjectCostQueries, total};
use crate::util::{bold, find, get_row, int, parse, s, text, throw};
use crate::{Project, ProjectTemplate, Task, TimesheetDetail};

/// Field yang ditulis ulang oleh [`update_project`] (`db_update`).
const COMPUTED: &[&str] = &[
    "percent_complete_method",
    "percent_complete",
    "status",
    "actual_start_date",
    "actual_end_date",
    "total_costing_amount",
    "total_billable_amount",
    "actual_time",
    "total_purchase_cost",
    "total_sales_amount",
    "total_billed_amount",
    "total_consumed_material_cost",
    "gross_margin",
    "per_gross_margin",
];

impl Controller for Project {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if let Some(previous) = document::previous(ctx, self)? {
            self.control_access_for_project_users(ctx, Some(&previous))?;
        }
        // validate_project_template
        if self.project_template.is_some() && document::has_value_changed(ctx, self, "project_template")? {
            let disabled = get_row(ctx, ProjectTemplate::DOCTYPE, s(&self.project_template))?
                .is_some_and(|r| int(&r, "disabled") != 0);
            if disabled {
                return throw(format!(
                    "Project Template {} is disabled",
                    bold(s(&self.project_template))
                ));
            }
        }
        self.update_costing(ctx)?;
        let previous = document::previous(ctx, self)?;
        self.update_percent_complete(ctx, previous.as_ref())?;
        validate_from_to(
            self.expected_start_date,
            self.expected_end_date,
            "Expected Start date",
            "Expected End date",
        )?;
        validate_from_to(
            self.actual_start_date,
            self.actual_end_date,
            "Actual Start date (via Timesheet)",
            "Actual End date (via Timesheet)",
        )
    }

    fn after_insert(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.copy_from_template(ctx)?;
        self.link_with_sales_order(ctx)?;
        self.control_access_for_project_users(ctx, None)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        for row in find(
            ctx,
            "Sales Order",
            &[("project", Value::from(self.base.name.as_str()))],
        )? {
            store::set_value(
                ctx.store,
                "Sales Order",
                text(&row, "name"),
                &[("project", Value::from(""))],
            )?;
        }
        Ok(())
    }
}

/// `Document.validate_from_to_dates`.
fn validate_from_to(
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    from_label: &str,
    to_label: &str,
) -> Result<()> {
    if let (Some(from), Some(to)) = (from, to) {
        if to < from {
            return Err(Error::validation_kind(
                "InvalidDates",
                format!("{} must be after {}", bold(to_label), bold(from_label)),
            ));
        }
    }
    Ok(())
}

/// `round_percent_complete`: dua desimal, pekerjaan yang belum selesai tetap di bawah 100 agar proyek tetap Open.
pub fn round_percent_complete(percent: Decimal, unfinished: bool) -> Decimal {
    if !unfinished {
        return Decimal::from(100);
    }
    percent.round_dp(2).min(Decimal::new(9999, 2))
}

impl Project {
    fn tasks(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Row>> {
        if self.base.name.is_empty() {
            return Ok(Vec::new());
        }
        ctx.store.find(
            Task::DOCTYPE,
            &[("project", Value::from(self.base.name.as_str()))],
        )
    }

    fn update_percent_complete(&mut self, ctx: &mut Ctx<'_>, previous: Option<&Project>) -> Result<()> {
        let tasks = self.tasks(ctx)?;
        if s(&self.status) == "Completed" && tasks.is_empty() {
            self.percent_complete_method = Some("Manual".into());
            self.percent_complete = Decimal::from(100);
        }
        let method = s(&self.percent_complete_method).to_string();
        if method == "Manual" {
            if s(&self.status) == "Completed" {
                self.percent_complete = Decimal::from(100);
            } else if self.percent_complete < Decimal::ZERO || self.percent_complete > Decimal::from(100) {
                return throw("% Complete must be between 0 and 100");
            }
            return Ok(());
        }
        let total = tasks.len();
        if total == 0 {
            self.percent_complete = Decimal::ZERO;
        } else if method == "Task Completion" || method.is_empty() {
            let completed = tasks
                .iter()
                .filter(|t| matches!(text(t, "status"), "Cancelled" | "Completed"))
                .count();
            let percent = Decimal::from(completed) / Decimal::from(total) * Decimal::from(100);
            self.percent_complete = round_percent_complete(percent, completed < total);
        } else if matches!(method.as_str(), "Task Progress" | "Task Weight") {
            let (progress, unfinished) = task_progress(&tasks, method == "Task Weight");
            self.percent_complete = round_percent_complete(progress, unfinished);
        }
        if matches!(s(&self.status), "Cancelled" | "On hold") {
            return Ok(());
        }
        // validate_completed_status
        if let Some(previous) = previous {
            if s(&previous.status) != "Completed"
                && s(&self.status) == "Completed"
                && self.percent_complete < Decimal::from(100)
            {
                return throw(format!(
                    "Project {} is only {}% complete. Complete or cancel its tasks first.",
                    bold(&self.base.name),
                    self.percent_complete.normalize()
                ));
            }
        }
        self.status = Some(
            if self.percent_complete == Decimal::from(100) {
                "Completed"
            } else {
                "Open"
            }
            .into(),
        );
        Ok(())
    }

    /// `set_consumed_material_cost`: stok terpakai dan biaya yang dikapitalisasi.
    pub(crate) fn set_consumed_material_cost(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.total_consumed_material_cost =
            total(&ProjectCostQueries::new(&self.base.name).material_cost(ctx)?);
        Ok(())
    }

    /// `update_costing`: waktu dari Timesheet, pembelian, Sales Order, dan tagihan yang di-submit.
    fn update_costing(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut logs: Vec<TimesheetDetail> = Vec::new();
        if !self.base.name.is_empty() {
            for row in find(
                ctx,
                TimesheetDetail::DOCTYPE,
                &[
                    ("project", Value::from(self.base.name.as_str())),
                    ("docstatus", Value::from(1)),
                ],
            )? {
                logs.push(parse(row)?);
            }
        }
        self.actual_start_date = logs.iter().filter_map(|l| l.from_time).min().map(|d| d.date());
        self.actual_end_date = logs.iter().filter_map(|l| l.to_time).max().map(|d| d.date());
        self.total_costing_amount = logs.iter().map(|l| l.base_costing_amount).sum();
        self.total_billable_amount = logs.iter().map(|l| l.base_billing_amount).sum();
        self.actual_time = logs.iter().map(|l| l.hours).sum();
        let queries = ProjectCostQueries::new(&self.base.name);
        self.total_purchase_cost = total(&queries.purchase_cost(ctx)?);
        self.total_sales_amount = queries.sales_order_amount(ctx)?;
        self.total_billed_amount = total(&queries.billed_amount(ctx)?);
        self.calculate_gross_margin();
        Ok(())
    }

    fn calculate_gross_margin(&mut self) {
        let expense =
            self.total_costing_amount + self.total_purchase_cost + self.total_consumed_material_cost;
        self.gross_margin = self.total_billed_amount - expense;
        self.per_gross_margin = if self.total_billed_amount.is_zero() {
            Decimal::ZERO
        } else {
            self.gross_margin / self.total_billed_amount * Decimal::from(100)
        };
    }

    /// `control_access_for_project_users`: pengguna baru diberi akses baca (DocShare), yang dikeluarkan dicabut.
    fn control_access_for_project_users(&self, ctx: &mut Ctx<'_>, previous: Option<&Project>) -> Result<()> {
        let users_of = |project: &Project| -> BTreeSet<String> {
            project
                .users
                .iter()
                .filter_map(|u| u.user.clone())
                .filter(|u| !u.is_empty())
                .collect()
        };
        let current = users_of(self);
        let before = previous.map(users_of).unwrap_or_default();
        let name = self.base.name.as_str();
        for user in before.difference(&current) {
            let filters = [
                ("share_doctype", Value::from(Self::DOCTYPE)),
                ("share_name", Value::from(name)),
                ("user", Value::from(user.as_str())),
            ];
            if ctx.store.find("DocShare", &filters)?.is_empty() {
                continue;
            }
            if !ctx.flags.ignore_permissions {
                let row = ctx.store.find(Self::DOCTYPE, &[("name", Value::from(name))])?;
                permissions::check(ctx, Self::DOCTYPE, Perm::Share, row.first())?;
            }
            ctx.store.delete("DocShare", &filters)?;
        }
        for user in current.difference(&before) {
            users::add_share(ctx, Self::DOCTYPE, name, Some(user), &[], false)?;
        }
        Ok(())
    }

    fn link_with_sales_order(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(order) = get_row(ctx, "Sales Order", s(&self.sales_order))? else {
            return Ok(());
        };
        let existing = text(&order, "project");
        if !existing.is_empty() && existing != self.base.name {
            return Ok(());
        }
        store::set_value(
            ctx.store,
            "Sales Order",
            s(&self.sales_order),
            &[("project", Value::from(self.base.name.as_str()))],
        )
    }

    fn update_if_holiday(&self, ctx: &mut Ctx<'_>, mut date: NaiveDate) -> Result<NaiveDate> {
        let holiday_list = match self.holiday_list.clone().filter(|h| !h.is_empty()) {
            Some(list) => list,
            None => get_row(ctx, "Company", s(&self.company))?
                .map(|r| text(&r, "default_holiday_list").to_string())
                .unwrap_or_default(),
        };
        let mut guard = 0;
        while guard < 3660 && erp_setup::controllers::is_holiday(ctx, &holiday_list, date, false)? {
            date += Duration::days(1);
            guard += 1;
        }
        Ok(date)
    }

    /// `copy_from_template`: tugas proyek dari tugas templat.
    fn copy_from_template(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.project_template.is_none() || !self.tasks(ctx)?.is_empty() {
            return Ok(());
        }
        let start = match self.expected_start_date {
            Some(d) => d,
            None => {
                let today = ctx.now().date();
                self.expected_start_date = Some(today);
                store::set_value(
                    ctx.store,
                    Self::DOCTYPE,
                    &self.base.name,
                    &[("expected_start_date", Value::from(today.to_string()))],
                )?;
                today
            }
        };
        let template: ProjectTemplate = document::get(ctx, s(&self.project_template))?;
        if self.project_type.is_none() && template.project_type.is_some() {
            self.project_type = template.project_type.clone();
            store::set_value(
                ctx.store,
                Self::DOCTYPE,
                &self.base.name,
                &[("project_type", Value::from(s(&self.project_type)))],
            )?;
        }
        let mut template_tasks: Vec<Task> = Vec::new();
        let mut project_tasks: Vec<Task> = Vec::new();
        for row in &template.tasks {
            let source: Task = document::get(ctx, s(&row.task))?;
            let task_start = self.update_if_holiday(ctx, start + Duration::days(source.start))?;
            let task_end = self.update_if_holiday(ctx, task_start + Duration::days(source.duration))?;
            let mut task = Task {
                subject: source.subject.clone(),
                project: Some(self.base.name.clone()),
                status: Some("Open".into()),
                exp_start_date: Some(task_start.and_time(NaiveTime::MIN)),
                exp_end_date: Some(task_end.and_time(NaiveTime::MIN)),
                description: source.description.clone(),
                task_weight: source.task_weight,
                r#type: source.r#type.clone(),
                issue: source.issue.clone(),
                is_group: source.is_group,
                color: source.color.clone(),
                template_task: Some(source.base.name.clone()),
                priority: source.priority.clone(),
                expected_time: source.expected_time,
                is_milestone: source.is_milestone,
                ..document::new_doc(ctx)?
            };
            document::insert(ctx, &mut task)?;
            template_tasks.push(source);
            project_tasks.push(task);
        }
        // dependency_mapping
        for (i, template_task) in template_tasks.iter().enumerate() {
            self.check_for_parent_tasks(ctx, template_task, i, &mut project_tasks)?;
        }
        for (i, template_task) in template_tasks.iter().enumerate() {
            check_depends_on_value(ctx, template_task, i, &mut project_tasks)?;
        }
        // reschedule_tasks_moved_by_holidays
        for (template_task, project_task) in template_tasks.iter().zip(project_tasks.iter_mut()) {
            let task_start = start + Duration::days(template_task.start);
            let task_end = task_start + Duration::days(template_task.duration);
            if project_task.exp_start_date.map(|d| d.date()) != Some(task_start)
                || project_task.exp_end_date.map(|d| d.date()) != Some(task_end)
            {
                *project_task = document::get(ctx, &project_task.base.name)?;
                project_task.reschedule_dependent_tasks(ctx, None)?;
            }
        }
        Ok(())
    }

    fn check_for_parent_tasks(
        &self,
        ctx: &mut Ctx<'_>,
        template_task: &Task,
        index: usize,
        project_tasks: &mut [Task],
    ) -> Result<()> {
        if template_task.parent_task.is_none() || project_tasks[index].parent_task.is_some() {
            return Ok(());
        }
        let Some(group) = project_tasks
            .iter()
            .position(|pt| pt.template_task == template_task.parent_task)
        else {
            return Ok(());
        };
        let end = project_tasks[index].exp_end_date;
        extend_group_to_cover(ctx, group, end, project_tasks)?;
        let mut task: Task = document::get(ctx, &project_tasks[index].base.name)?;
        task.parent_task = Some(project_tasks[group].base.name.clone());
        document::save(ctx, &mut task)?;
        project_tasks[index] = task;
        Ok(())
    }
}

/// `extend_group_to_cover`: hari libur bisa mendorong anak melewati akhir grupnya, maka grup ikut mundur.
fn extend_group_to_cover(
    ctx: &mut Ctx<'_>,
    group: usize,
    end: Option<frappe_core::meta::chrono::NaiveDateTime>,
    project_tasks: &mut [Task],
) -> Result<()> {
    let (Some(end), Some(group_end)) = (end, project_tasks[group].exp_end_date) else {
        return Ok(());
    };
    if end.date() <= group_end.date() {
        return Ok(());
    }
    let mut doc: Task = document::get(ctx, &project_tasks[group].base.name)?;
    if let Some(parent) = doc.parent_task.clone() {
        if let Some(parent_group) = project_tasks.iter().position(|pt| pt.base.name == parent) {
            extend_group_to_cover(ctx, parent_group, Some(end), project_tasks)?;
            doc = document::get(ctx, &project_tasks[group].base.name)?;
        }
    }
    doc.exp_end_date = Some(end);
    document::save(ctx, &mut doc)?;
    project_tasks[group] = doc;
    Ok(())
}

fn check_depends_on_value(
    ctx: &mut Ctx<'_>,
    template_task: &Task,
    index: usize,
    project_tasks: &mut [Task],
) -> Result<()> {
    if template_task.depends_on.is_empty() {
        return Ok(());
    }
    let map: Vec<(String, String)> = project_tasks
        .iter()
        .map(|pt| (s(&pt.template_task).to_string(), pt.base.name.clone()))
        .collect();
    // anak-anaknya sudah menambahkan diri ke depends_on
    let mut task: Task = document::get(ctx, &project_tasks[index].base.name)?;
    let count = task.depends_on.len();
    for row in &template_task.depends_on {
        let Some((_, name)) = map.iter().find(|(t, _)| t == s(&row.task)) else {
            continue;
        };
        if task.depends_on.iter().any(|d| s(&d.task) == name) {
            continue;
        }
        task.depends_on.push(crate::TaskDependsOn {
            task: Some(name.clone()),
            ..crate::TaskDependsOn::default()
        });
    }
    if task.depends_on.len() > count {
        document::save(ctx, &mut task)?;
    }
    project_tasks[index] = task;
    Ok(())
}

/// `get_task_progress`: rata-rata progres tugas (berbobot untuk Task Weight) dan apakah ada tugas yang dihitung
/// tetapi belum selesai. Tugas Completed dan Cancelled dihitung selesai.
fn task_progress(tasks: &[Row], by_weight: bool) -> (Decimal, bool) {
    let mut weights: Vec<Decimal> = tasks.iter().map(|t| crate::util::dec(t, "task_weight")).collect();
    if !by_weight || weights.iter().copied().sum::<Decimal>().is_zero() {
        weights = vec![Decimal::ONE; tasks.len()];
    }
    let mut weighted = Decimal::ZERO;
    let mut unfinished = false;
    for (task, weight) in tasks.iter().zip(&weights) {
        let progress = if matches!(text(task, "status"), "Completed" | "Cancelled") {
            Decimal::from(100)
        } else {
            crate::util::dec(task, "progress")
        };
        weighted += progress * weight;
        if !weight.is_zero() && progress < Decimal::from(100) {
            unfinished = true;
        }
    }
    let total: Decimal = weights.iter().copied().sum();
    if total.is_zero() {
        return (Decimal::ZERO, unfinished);
    }
    (weighted / total, unfinished)
}

/// `Project.update_project` (dipanggil Task dan Timesheet): hitung ulang persentase dan biaya lalu tulis tanpa
/// hook (`db_update`).
pub fn update_project(ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
    if name.is_empty() || !ctx.registry.has(Project::DOCTYPE) {
        return Ok(());
    }
    let Ok(mut project) = document::get::<Project>(ctx, name) else {
        return Ok(());
    };
    project.update_percent_complete(ctx, None)?;
    project.update_costing(ctx)?;
    let row = match serde_json::to_value(&project)? {
        Value::Object(row) => row,
        _ => Row::new(),
    };
    let values: Vec<(&str, Value)> = COMPUTED
        .iter()
        .map(|k| (*k, row.get(*k).cloned().unwrap_or(Value::Null)))
        .collect();
    store::set_value(ctx.store, Project::DOCTYPE, name, &values)
}

/// Method Python yang digantikan [`update_project_sales_billing`].
pub const SALES_BILLING_JOB: &str = "erpnext.projects.doctype.project.project.update_project_sales_billing";

/// `update_project_sales_billing`: bila Selling Settings tidak memperbarui per transaksi, simpan ulang proyek
/// yang tidak batal (bulanan hanya tanggal 1).
pub fn update_project_sales_billing(ctx: &mut Ctx<'_>) -> Result<()> {
    let frequency = if ctx.registry.has("Selling Settings") {
        single::get_value(ctx, "Selling Settings", "sales_update_frequency")?
    } else {
        Value::Null
    };
    let frequency = frequency.as_str().unwrap_or("");
    if frequency == "Each Transaction" || (frequency == "Monthly" && ctx.now().date().day() != 1) {
        return Ok(());
    }
    for row in ctx.store.find(Project::DOCTYPE, &[])? {
        if text(&row, "status") == "Cancelled" {
            continue;
        }
        let mut project: Project = document::get(ctx, text(&row, "name"))?;
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| document::save(ctx, &mut project),
        )?;
    }
    Ok(())
}
