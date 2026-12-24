//! Tab Overview proyek (PRJ-04-001, 04-006, 04-008), port `projects/doctype/project/project_overview*.py`.

mod breakdown;
mod progress;

use std::collections::BTreeSet;

use frappe_core::meta::chrono::{Duration, NaiveDate};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::permissions::{self, ADMINISTRATOR, Perm};
use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result, defaults};

use crate::costing::{can, check_access, float, readable_names};
use crate::util::{company_currency, dec, find, get_row, int, text};

const CLOSED_STATUSES: [&str; 2] = ["Completed", "Cancelled"];
const DUE_SOON_DAYS: i64 = 7;
const ATTENTION_REASONS: [&str; 4] = ["Overdue", "Blocked", "Unassigned", "Due Soon"];
const TASK_PRIORITIES: [&str; 4] = ["Urgent", "High", "Medium", "Low"];
const ATTENTION_LIMIT: usize = 10;
const MARGIN_FIELDS: [&str; 3] = ["total_billed_amount", "gross_margin", "per_gross_margin"];

fn date(row: &Row, key: &str) -> Option<NaiveDate> {
    text(row, key)
        .get(..10)
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
}

pub(crate) fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Task yang dibaca Overview.
#[derive(Debug, Clone, Default)]
pub(crate) struct OverviewTask {
    pub(crate) name: String,
    pub(crate) subject: String,
    pub(crate) status: String,
    pub(crate) priority: String,
    pub(crate) expected_time: f64,
    pub(crate) is_group: bool,
    pub(crate) is_milestone: bool,
    pub(crate) assigned_to: Vec<String>,
    pub(crate) task_weight: f64,
    pub(crate) progress: f64,
    pub(crate) exp_start: Option<NaiveDate>,
    pub(crate) due: Option<NaiveDate>,
    pub(crate) completed_on: Option<NaiveDate>,
    pub(crate) review_date: Option<NaiveDate>,
    pub(crate) modified: Option<NaiveDate>,
}

impl OverviewTask {
    fn from_row(row: &Row) -> Self {
        OverviewTask {
            name: text(row, "name").to_string(),
            subject: text(row, "subject").to_string(),
            status: text(row, "status").to_string(),
            priority: text(row, "priority").to_string(),
            expected_time: float(dec(row, "expected_time")),
            is_group: int(row, "is_group") != 0,
            is_milestone: int(row, "is_milestone") != 0,
            assigned_to: serde_json::from_str(text(row, "_assign")).unwrap_or_default(),
            task_weight: float(dec(row, "task_weight")),
            progress: float(dec(row, "progress")),
            exp_start: date(row, "exp_start_date"),
            due: date(row, "exp_end_date"),
            completed_on: date(row, "completed_on"),
            review_date: date(row, "review_date"),
            modified: date(row, "modified"),
        }
    }

    pub(crate) fn is_closed(&self) -> bool {
        CLOSED_STATUSES.contains(&self.status.as_str())
    }

    /// Completed On, atau perubahan terakhir bila selesai tanpa tanggal.
    pub(crate) fn completed_date(&self, today: NaiveDate) -> NaiveDate {
        self.completed_on.or(self.modified).unwrap_or(today)
    }

    pub(crate) fn can_be_late(&self) -> bool {
        self.due.is_some() && self.completed_on.is_some()
    }

    pub(crate) fn finished_late(&self, today: NaiveDate) -> bool {
        self.can_be_late() && self.due.is_some_and(|due| self.completed_date(today) > due)
    }

    /// Lewat Expected End Date; Pending Review dengan tanggal review di depan tidak dihitung.
    pub(crate) fn is_overdue(&self, today: NaiveDate) -> bool {
        if !self.due.is_some_and(|due| due < today) {
            return false;
        }
        !(self.status == "Pending Review" && self.review_date.is_some_and(|d| d > today))
    }

    fn is_due_soon(&self, today: NaiveDate) -> bool {
        self.due
            .is_some_and(|due| today <= due && due <= today + Duration::days(DUE_SOON_DAYS))
    }

    /// Status tanpa Overdue (job harian bisa belum mengembalikannya).
    fn workflow_status(&self) -> &str {
        if self.status == "Overdue" {
            "Open"
        } else {
            &self.status
        }
    }

    pub(crate) fn open_status(&self, today: NaiveDate) -> &str {
        if self.is_overdue(today) {
            "Overdue"
        } else {
            self.workflow_status()
        }
    }

    fn priority_rank(&self) -> usize {
        TASK_PRIORITIES
            .iter()
            .position(|p| *p == self.priority)
            .unwrap_or(TASK_PRIORITIES.len())
    }
}

/// Setiap task proyek (bukan template) yang boleh dibaca pengguna.
fn tasks(ctx: &mut Ctx<'_>, project: &str) -> Result<Vec<OverviewTask>> {
    let list = ListQuery::filtered(vec![Filter::eq("project", project)]);
    let allowed: BTreeSet<String> = query::get_list(ctx, "Task", &list)?
        .iter()
        .map(|r| text(r, "name").to_string())
        .collect();
    Ok(find(ctx, "Task", &[("project", Value::from(project))])?
        .iter()
        .filter(|r| {
            allowed.contains(text(r, "name")) && int(r, "is_template") == 0 && text(r, "status") != "Template"
        })
        .map(OverviewTask::from_row)
        .collect())
}

struct Overview {
    today: NaiveDate,
    status: String,
    project: Row,
    tasks: Vec<OverviewTask>,
}

impl Overview {
    fn is_closed(&self) -> bool {
        CLOSED_STATUSES.contains(&self.status.as_str())
    }

    fn open_tasks(&self) -> impl Iterator<Item = &OverviewTask> {
        self.tasks.iter().filter(|t| !t.is_closed())
    }

    fn summary(&self) -> Value {
        let all_cancelled = !self.tasks.is_empty() && self.tasks.iter().all(|t| t.status == "Cancelled");
        json!({"has_tasks": !self.tasks.is_empty(), "all_cancelled": all_cancelled,
            "task_count": self.tasks.len()})
    }

    fn milestone(&self) -> Value {
        let milestones: Vec<&OverviewTask> = self.tasks.iter().filter(|t| t.is_milestone).collect();
        let mut upcoming: Vec<&OverviewTask> =
            milestones.iter().copied().filter(|t| !t.is_closed()).collect();
        upcoming.sort_by_key(|t| (t.due.is_none(), t.due.unwrap_or(self.today)));
        let next = upcoming.first().map(|t| {
            json!({"task": t.name, "subject": t.subject, "due_date": t.due,
                "days_left": t.due.map(|d| (d - self.today).num_days())})
        });
        json!({"next": next, "all_met": !milestones.is_empty() && upcoming.is_empty()})
    }

    fn stats(&self, hidden_hours: bool) -> Value {
        let open: Vec<&OverviewTask> = self.open_tasks().collect();
        let overdue: Vec<&OverviewTask> = open
            .iter()
            .copied()
            .filter(|t| t.is_overdue(self.today))
            .collect();
        let oldest = overdue
            .iter()
            .filter_map(|t| t.due)
            .map(|d| (self.today - d).num_days())
            .max()
            .unwrap_or(0);
        let hours = if hidden_hours {
            Value::Null
        } else {
            let expected: f64 = self
                .tasks
                .iter()
                .filter(|t| t.status != "Cancelled" && !t.is_group)
                .map(|t| t.expected_time)
                .sum();
            json!({"logged": float(dec(&self.project, "actual_time")), "expected": expected})
        };
        let names: Vec<&str> = overdue.iter().map(|t| t.name.as_str()).collect();
        json!({
            "open_tasks": {"count": open.len(),
                "due_soon": open.iter().filter(|t| t.is_due_soon(self.today)).count(),
                "due_soon_days": DUE_SOON_DAYS},
            "overdue": {"count": overdue.len(), "oldest_days_late": oldest, "tasks": names},
            "hours": hours,
        })
    }

    fn delivery(&self) -> Value {
        if !self.is_closed() {
            return Value::Null;
        }
        let completed: Vec<&OverviewTask> = self.tasks.iter().filter(|t| t.status == "Completed").collect();
        let finished_on = completed.iter().map(|t| t.completed_date(self.today)).max();
        let planned_end = date(&self.project, "expected_end_date");
        let rated: Vec<&OverviewTask> = completed.iter().copied().filter(|t| t.can_be_late()).collect();
        json!({
            "status": self.status,
            "percent_complete": round1(float(dec(&self.project, "percent_complete"))),
            "finished_on": finished_on,
            "planned_end": planned_end,
            "days_late": finished_on.zip(planned_end).map(|(f, p)| (f - p).num_days()),
            "total": self.tasks.len(),
            "completed": completed.len(),
            "cancelled": self.tasks.iter().filter(|t| t.status == "Cancelled").count(),
            "open": self.open_tasks().count(),
            "rated": rated.len(),
            "late": rated.iter().filter(|t| t.finished_late(self.today)).count(),
        })
    }

    /// Task terbuka yang bergantung pada task yang belum selesai (bukan anaknya sendiri).
    fn blocked_tasks(&self, ctx: &mut Ctx<'_>) -> Result<BTreeSet<String>> {
        let mut blocked = BTreeSet::new();
        for task in self.open_tasks() {
            let rows = find(
                ctx,
                "Task Depends On",
                &[
                    ("parent", Value::from(task.name.as_str())),
                    ("parenttype", Value::from("Task")),
                ],
            )?;
            for row in rows {
                let Some(other) = get_row(ctx, "Task", text(&row, "task"))? else {
                    continue;
                };
                if !CLOSED_STATUSES.contains(&text(&other, "status"))
                    && text(&other, "parent_task") != task.name
                {
                    blocked.insert(task.name.clone());
                }
            }
        }
        Ok(blocked)
    }

    fn attention_row(&self, reason: &str, task: &OverviewTask) -> Value {
        let days_late = task
            .due
            .filter(|_| task.is_overdue(self.today))
            .map_or(0, |d| (self.today - d).num_days());
        json!({"task": task.name, "subject": task.subject, "reason": reason,
            "assigned_to": task.assigned_to, "due_date": task.due, "days_late": days_late})
    }

    fn needs_attention(&self, ctx: &mut Ctx<'_>) -> Result<Value> {
        let blocked = self.blocked_tasks(ctx)?;
        let mut flagged: Vec<(usize, &OverviewTask)> = self
            .open_tasks()
            .filter_map(|task| {
                let reason = if task.is_overdue(self.today) {
                    0
                } else if blocked.contains(&task.name) {
                    1
                } else if task.assigned_to.is_empty() && !task.is_group {
                    2
                } else if task.is_due_soon(self.today) {
                    3
                } else {
                    return None;
                };
                Some((reason, task))
            })
            .collect();
        flagged.sort_by_key(|(reason, task)| {
            (
                *reason,
                task.priority_rank(),
                task.due.unwrap_or(NaiveDate::MAX),
                task.name.clone(),
            )
        });
        let rows: Vec<Value> = flagged
            .iter()
            .take(ATTENTION_LIMIT)
            .map(|(reason, task)| {
                let reason = ATTENTION_REASONS.get(*reason).copied().unwrap_or_default();
                self.attention_row(reason, task)
            })
            .collect();
        Ok(json!({"total": flagged.len(), "tasks": rows, "due_soon_days": DUE_SOON_DAYS}))
    }

    /// Task yang masih terbuka saat proyek ditutup.
    fn loose_ends(&self) -> Value {
        if !self.is_closed() {
            return Value::Null;
        }
        let mut open: Vec<&OverviewTask> = self.open_tasks().collect();
        open.sort_by_key(|t| (t.priority_rank(), t.due.unwrap_or(NaiveDate::MAX), t.name.clone()));
        let rows: Vec<Value> = open
            .iter()
            .take(ATTENTION_LIMIT)
            .map(|t| self.attention_row(t.workflow_status(), t))
            .collect();
        json!({"total": open.len(), "tasks": rows})
    }
}

/// Field Timesheet Detail terbaca pengguna (permlevel).
fn detail_readable(ctx: &mut Ctx<'_>, field: &str) -> Result<bool> {
    if ctx.user == ADMINISTRATOR {
        return Ok(true);
    }
    let meta = ctx.doctype("Timesheet")?;
    let mut probe = Row::new();
    let mut row = Row::new();
    row.insert(field.into(), Value::from(1));
    probe.insert("time_logs".into(), Value::Array(vec![Value::Object(row)]));
    permissions::apply_fieldlevel_read_permissions(ctx, meta, &mut probe)?;
    Ok(probe
        .get("time_logs")
        .and_then(|v| v.get(0))
        .is_some_and(|r| r.get(field).is_some()))
}

/// `get_unbilled_time`: waktu billable tersubmit yang belum ditagihkan.
pub fn get_unbilled_time(ctx: &mut Ctx<'_>, project: &str) -> Result<Value> {
    if !can(ctx, "Timesheet", Perm::Read)? || !detail_readable(ctx, "base_billing_amount")? {
        return Ok(Value::Null);
    }
    let allowed = readable_names(ctx, "Timesheet")?;
    let (mut amount, mut hours) = (0.0, 0.0);
    for log in find(
        ctx,
        "Timesheet Detail",
        &[
            ("project", Value::from(project)),
            ("parenttype", Value::from("Timesheet")),
            ("docstatus", Value::from(1)),
        ],
    )? {
        if allowed.contains(text(&log, "parent"))
            && int(&log, "is_billable") == 1
            && text(&log, "sales_invoice").is_empty()
        {
            amount += float(dec(&log, "base_billing_amount"));
            hours += float(dec(&log, "billing_hours"));
        }
    }
    let currency = defaults::get_default(ctx, "currency", "__default")?.unwrap_or_default();
    let hours = detail_readable(ctx, "billing_hours")?.then_some(hours);
    Ok(json!({"currency": currency, "amount": amount, "hours": hours}))
}

/// `get_project_overview`.
pub fn get_project_overview(ctx: &mut Ctx<'_>, name: &str) -> Result<Value> {
    let project = check_access(ctx, name)?;
    let hidden: Vec<String> = if ctx.user == ADMINISTRATOR {
        Vec::new()
    } else {
        let meta = ctx.doctype("Project")?;
        permissions::unreadable_fields(ctx, meta)?
    };
    let mut project = project;
    project.retain(|key, _| !hidden.iter().any(|h| h == key));
    let overview = Overview {
        today: ctx.now().date(),
        status: text(&project, "status").to_string(),
        tasks: tasks(ctx, name)?,
        project,
    };
    let closed = overview.is_closed();
    let profitability = if MARGIN_FIELDS.iter().any(|f| hidden.iter().any(|h| h == f)) {
        Value::Null
    } else {
        let billed = float(dec(&overview.project, "total_billed_amount"));
        let margin = float(dec(&overview.project, "gross_margin"));
        let percent = (billed != 0.0).then(|| round1(float(dec(&overview.project, "per_gross_margin"))));
        let company = text(&overview.project, "company").to_string();
        json!({"currency": company_currency(ctx, &company)?, "billed": billed, "cost": billed - margin,
            "margin": margin, "margin_percent": percent})
    };
    let by_delivery = closed.then(|| breakdown::by_delivery(&overview.tasks, overview.today));
    let by_completer = if closed {
        breakdown::by_completer(ctx, &overview.tasks, overview.today)?
    } else {
        Value::Null
    };
    Ok(json!({
        "project": name,
        "as_of": overview.today,
        "errors": {},
        "summary": overview.summary(),
        "milestone": overview.milestone(),
        "stats": overview.stats(hidden.iter().any(|h| h == "actual_time")),
        "delivery": overview.delivery(),
        "needs_attention": overview.needs_attention(ctx)?,
        "loose_ends": overview.loose_ends(),
        "planned_vs_completed": progress::build(&overview.project, &overview.tasks, overview.today),
        "tasks_by_status": breakdown::by_status(&overview.tasks, overview.today),
        "workload": breakdown::by_assignee(&overview.tasks, overview.today),
        "tasks_by_delivery": by_delivery,
        "completed_by_assignee": by_completer,
        "unbilled": get_unbilled_time(ctx, name)?,
        "profitability": profitability,
    }))
}
