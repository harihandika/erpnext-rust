//! Timesheet (PRJ-02-009) dan Timesheet Detail, port `projects/doctype/timesheet/timesheet.py` dan
//! `timesheet_detail.py`: status, jam dari rentang waktu, jam tagih, tumpang tindih per pengguna/karyawan
//! (Projects Settings), proyek dari tugas, tarif dari Activity Cost / Activity Type, kurs, total, persentase
//! tertagih, serta pembaruan Task dan Project saat submit/cancel.
//!
//! `make_sales_invoice` dan data penagihan per proyek ada di [`crate::api`].

use std::collections::{BTreeMap, BTreeSet};

use frappe_core::document::{self, Controller};
use frappe_core::meta::chrono::{Duration, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::{Ctx, Error, Perm, Result, permissions, single};

use crate::util::{
    bold, company_currency, dec, find, get_exchange_rate, get_row, int, parse, s, text, throw,
};
use crate::{ActivityType, Project, Task, Timesheet, TimesheetDetail};

fn hours_between(from: NaiveDateTime, to: NaiveDateTime) -> Decimal {
    // `time_diff_in_hours`: dibulatkan 6 desimal.
    (Decimal::from((to - from).num_seconds()) / Decimal::from(3600))
        .round_dp(6)
        .normalize()
}

fn add_hours(from: NaiveDateTime, hours: Decimal) -> NaiveDateTime {
    let seconds = (hours * Decimal::from(3600)).round();
    let seconds = i64::try_from(seconds.mantissa()).unwrap_or(0) / 10i64.pow(seconds.scale());
    from + Duration::seconds(seconds)
}

impl TimesheetDetail {
    /// `update_billing_hours`.
    fn update_billing_hours(&mut self, previous: Option<&TimesheetDetail>) {
        if !self.is_billable {
            self.billing_hours = Decimal::ZERO;
            return;
        }
        if self.billing_hours.is_zero() || self.is_hours_changed(previous) {
            self.billing_hours = self.hours;
        }
    }

    /// Jam berubah tetapi jam tagih tidak (mis. lewat API).
    fn is_hours_changed(&self, previous: Option<&TimesheetDetail>) -> bool {
        let Some(previous) = previous else {
            return false;
        };
        previous.billing_hours == self.billing_hours && previous.get_hours() != self.get_hours()
    }

    fn get_hours(&self) -> Decimal {
        match (self.from_time, self.to_time) {
            (Some(from), Some(to)) => hours_between(from, to),
            _ => self.hours,
        }
    }

    /// `set_to_time`: `to_time` dari `from_time` + jam.
    fn set_to_time(&mut self) {
        let Some(from) = self.from_time else {
            return;
        };
        if self.hours.is_zero() {
            return;
        }
        let to = add_hours(from, self.hours);
        let differs = self.to_time.is_none_or(|t| (to - t).num_seconds().abs() >= 1);
        if differs {
            self.to_time = Some(to);
        }
    }

    /// `update_cost`: tarif yang kosong dari Activity Cost, lalu jumlah dari tarif.
    fn update_cost(
        &mut self,
        ctx: &mut Ctx<'_>,
        sheet: &CostContext,
        previous: Option<&TimesheetDetail>,
    ) -> Result<()> {
        self.update_billing_hours(previous);
        let needs_rate = self.costing_rate.is_zero() || (self.is_billable && self.billing_rate.is_zero());
        let rate = if self.activity_type.is_some() && needs_rate && !sheet.exchange_rate.is_zero() {
            get_activity_cost(
                ctx,
                &sheet.employee,
                s(&self.activity_type),
                &sheet.currency,
                &sheet.date,
            )?
        } else {
            None
        };
        if let Some((costing, billing)) = rate {
            if self.billing_rate.is_zero() {
                self.billing_rate = billing;
            }
            if self.costing_rate.is_zero() {
                self.costing_rate = costing;
            }
        }
        self.billing_amount = self.billing_rate * self.billing_hours;
        self.costing_amount = self.costing_rate * self.hours;
        let rate = sheet.exchange_rate;
        self.base_billing_rate = (self.billing_rate * rate).round_dp(2);
        self.base_costing_rate = (self.costing_rate * rate).round_dp(2);
        self.base_billing_amount = (self.billing_amount * rate).round_dp(2);
        self.base_costing_amount = (self.costing_amount * rate).round_dp(2);
        Ok(())
    }
}

/// Nilai Timesheet yang dipakai `update_cost` baris.
struct CostContext {
    employee: String,
    currency: String,
    exchange_rate: Decimal,
    date: String,
}

/// `_get_activity_cost`: tarif (costing, billing) karyawan untuk jenis aktivitas, tarif umum Activity Cost,
/// atau tarif Activity Type; dikonversi bila mata uang Timesheet bukan mata uang default.
pub fn get_activity_cost(
    ctx: &mut Ctx<'_>,
    employee: &str,
    activity_type: &str,
    currency: &str,
    date: &str,
) -> Result<Option<(Decimal, Decimal)>> {
    let costs = find(
        ctx,
        "Activity Cost",
        &[("activity_type", Value::from(activity_type))],
    )?;
    let mut rate = costs
        .iter()
        .find(|r| text(r, "employee") == employee)
        .or_else(|| {
            if employee.is_empty() {
                None
            } else {
                costs.iter().find(|r| text(r, "employee").is_empty())
            }
        })
        .map(|r| (dec(r, "costing_rate"), dec(r, "billing_rate")));
    if rate.is_none() {
        rate = find(
            ctx,
            ActivityType::DOCTYPE,
            &[("activity_type", Value::from(activity_type))],
        )?
        .first()
        .map(|r| (dec(r, "costing_rate"), dec(r, "billing_rate")));
    }
    let base = frappe_core::defaults::get_default(ctx, "currency", "__default")?.unwrap_or_default();
    if let Some((costing, billing)) = rate {
        if !currency.is_empty() && currency != base {
            let exchange = get_exchange_rate(ctx, &base, currency, date)?;
            if exchange.is_zero() {
                return throw(format!(
                    "Unable to find exchange rate for {base} to {currency} for key date {date}. Please create a \
                     Currency Exchange record manually."
                ));
            }
            return Ok(Some((costing * exchange, billing * exchange)));
        }
    }
    Ok(rate)
}

impl Controller for Timesheet {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let previous = document::previous(ctx, self)?;
        self.set_status();
        // set_user
        self.user = match self.employee.clone().filter(|e| !e.is_empty()) {
            Some(employee) => get_row(ctx, "Employee", &employee)?
                .map(|r| text(&r, "user_id").to_string())
                .filter(|u| !u.is_empty()),
            None => self.base.owner.clone().filter(|o| !o.is_empty()),
        };
        // set_missing_from_time
        for log in &mut self.time_logs {
            if let (None, Some(to)) = (log.from_time, log.to_time) {
                if log.hours > Decimal::ZERO {
                    log.from_time = Some(add_hours(to, -log.hours));
                }
            }
        }
        // validate_dates
        for (i, log) in self.time_logs.iter().enumerate() {
            if log.hours < Decimal::ZERO {
                return throw(format!("Row {}: Hours value must be greater than zero.", i + 1));
            }
            if let (Some(from), Some(to)) = (log.from_time, log.to_time) {
                if to < from {
                    return throw("To Time cannot be before From Time");
                }
            }
        }
        // calculate_hours
        let saved = |name: &str| -> Option<TimesheetDetail> {
            previous.as_ref().and_then(|p| {
                p.time_logs
                    .iter()
                    .find(|r| !name.is_empty() && r.base.name == name)
                    .cloned()
            })
        };
        for log in &mut self.time_logs {
            if let (Some(from), Some(to)) = (log.from_time, log.to_time) {
                log.hours = hours_between(from, to);
                let before = saved(&log.base.name);
                log.update_billing_hours(before.as_ref());
            }
        }
        self.validate_time_logs(ctx, previous.as_ref())?;
        check_task_and_project_access(ctx, &self.time_logs)?;
        self.validate_tasks_not_cancelled(ctx)?;
        // set_dates
        if self.base.docstatus != DocStatus::Cancelled && !self.time_logs.is_empty() {
            self.start_date = self
                .time_logs
                .iter()
                .filter_map(|l| l.from_time)
                .min()
                .map(|d| d.date());
            self.end_date = self
                .time_logs
                .iter()
                .filter_map(|l| l.to_time)
                .max()
                .map(|d| d.date());
        }
        self.set_exchange_rate(ctx, previous.as_ref())?;
        self.update_cost(ctx, previous.as_ref())?;
        self.calculate_total_amounts(previous.as_ref());
        self.calculate_percentage_billed();
        Ok(())
    }

    fn before_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.exchange_rate.is_zero() {
            let company = company_currency(ctx, s(&self.company))?;
            let date = self
                .start_date
                .map(|d| d.format("%d-%m-%Y").to_string())
                .unwrap_or_default();
            return throw(format!(
                "No exchange rate was found for {} to {company} on {date}. Please set the Exchange Rate, or create \
                 a Currency Exchange record for a rate of 1.",
                s(&self.currency)
            ));
        }
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.validate_mandatory_fields(true)?;
        self.update_task_and_project(ctx)
    }

    fn before_update_after_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let previous = document::previous(ctx, self)?;
        let changed = self.logs_that_change_totals(previous.as_ref());
        check_task_and_project_access(ctx, &changed)
    }

    fn before_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.set_status();
        // Cancel tidak menjalankan validate, tetapi tetap menyimpan baris yang dikirim.
        let previous = document::previous(ctx, self)?;
        if !self.logs_that_change_totals(previous.as_ref()).is_empty() {
            return throw("Time logs cannot be changed when a Timesheet is cancelled.");
        }
        check_task_and_project_access(ctx, &self.time_logs)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.update_task_and_project(ctx)
    }

    fn on_update_after_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.validate_mandatory_fields(false)?;
        self.update_task_and_project(ctx)
    }
}

/// Nilai baris waktu yang dipakai total Task dan Project.
fn values_used_in_totals(log: &TimesheetDetail) -> impl PartialEq + '_ {
    (
        (s(&log.task), s(&log.project), log.from_time, log.to_time),
        (
            log.hours,
            log.costing_amount,
            log.billing_amount,
            log.base_costing_amount,
            log.base_billing_amount,
        ),
        log.completed,
    )
}

/// `check_task_and_project_access`: Task dan Project baris disimpan tanpa izin saat submit/cancel, jadi
/// pengguna harus boleh memilihnya.
fn check_task_and_project_access(ctx: &mut Ctx<'_>, logs: &[TimesheetDetail]) -> Result<()> {
    if ctx.flags.ignore_permissions {
        return Ok(());
    }
    let mut tasks = BTreeSet::new();
    let mut projects = BTreeSet::new();
    for log in logs {
        if !s(&log.task).is_empty() {
            tasks.insert(s(&log.task).to_string());
        }
        if !s(&log.project).is_empty() {
            projects.insert(s(&log.project).to_string());
        }
    }
    for task in &tasks {
        if let Some(row) = get_row(ctx, Task::DOCTYPE, task)? {
            if !text(&row, "project").is_empty() {
                projects.insert(text(&row, "project").to_string());
            }
        }
    }
    let wanted = [(Task::DOCTYPE, tasks), (Project::DOCTYPE, projects)];
    for (doctype, names) in wanted {
        for name in names {
            let allowed = match get_row(ctx, doctype, &name)? {
                Some(row) => permissions::has_permission(ctx, doctype, Perm::Select, Some(&row))?,
                None => false,
            };
            if !allowed {
                return Err(Error::PermissionDenied(format!(
                    "No permission for {doctype} {name}"
                )));
            }
        }
    }
    Ok(())
}

impl Timesheet {
    /// `get_time_logs_that_change_totals`: versi baru dan tersimpan baris yang nilai totalnya berubah, serta
    /// baris yang dihapus.
    fn logs_that_change_totals(&self, previous: Option<&Timesheet>) -> Vec<TimesheetDetail> {
        let mut saved: BTreeMap<&str, &TimesheetDetail> = previous
            .map(|p| p.time_logs.iter().map(|r| (r.base.name.as_str(), r)).collect())
            .unwrap_or_default();
        let mut changed = Vec::new();
        for log in &self.time_logs {
            let before = saved.remove(log.base.name.as_str());
            if before.is_none_or(|b| values_used_in_totals(b) != values_used_in_totals(log)) {
                changed.push(log.clone());
                changed.extend(before.cloned());
            }
        }
        changed.extend(saved.into_values().cloned());
        changed
    }

    fn set_status(&mut self) {
        let status = match self.base.docstatus {
            DocStatus::Draft => "Draft",
            DocStatus::Submitted => "Submitted",
            DocStatus::Cancelled => "Cancelled",
        };
        let per_billed = self.per_billed.round_dp(2);
        let status = if per_billed >= Decimal::from(100) {
            "Billed"
        } else if per_billed > Decimal::ZERO {
            "Partially Billed"
        } else {
            status
        };
        let status = if self.sales_invoice.is_some() {
            "Completed"
        } else {
            status
        };
        self.status = Some(status.into());
    }

    fn validate_time_logs(&mut self, ctx: &mut Ctx<'_>, previous: Option<&Timesheet>) -> Result<()> {
        let saved_activity: Vec<(String, Option<String>)> = previous
            .filter(|p| p.base.docstatus == DocStatus::Submitted)
            .map(|p| {
                p.time_logs
                    .iter()
                    .map(|r| (r.base.name.clone(), r.activity_type.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let ignore_user = single::get_value(ctx, "Projects Settings", "ignore_user_time_overlap")?;
        let ignore_employee = single::get_value(ctx, "Projects Settings", "ignore_employee_time_overlap")?;
        let truthy = |v: &Value| frappe_core::num::cint(v, 0) != 0;
        let (ignore_user, ignore_employee) = (truthy(&ignore_user), truthy(&ignore_employee));
        for i in 0..self.time_logs.len() {
            self.time_logs[i].set_to_time();
            let user = s(&self.user).to_string();
            let employee = s(&self.employee).to_string();
            self.validate_overlap_for(ctx, "user", i, &user, ignore_user)?;
            self.validate_overlap_for(ctx, "employee", i, &employee, ignore_employee)?;
            let parent_project = self.parent_project.clone();
            let log = &mut self.time_logs[i];
            // set_project
            let task = get_row(ctx, Task::DOCTYPE, s(&log.task))?;
            if log.project.is_none() {
                log.project = task
                    .as_ref()
                    .map(|t| text(t, "project").to_string())
                    .filter(|p| !p.is_empty());
            }
            // validate_parent_project
            if parent_project.is_some() && parent_project != log.project {
                return throw(format!(
                    "Row {}: Project must be same as the one set in the Timesheet: {}.",
                    i + 1,
                    s(&parent_project)
                ));
            }
            // validate_task_project
            if let (Some(task), Some(project)) = (&task, &log.project) {
                let task_project = text(task, "project");
                if !task_project.is_empty() && task_project != project {
                    return throw(format!(
                        "Row {}: Task {} does not belong to Project {}",
                        i + 1,
                        bold(s(&log.task)),
                        bold(project)
                    ));
                }
            }
            // validate_activity_type
            let unchanged = saved_activity
                .iter()
                .any(|(n, a)| *n == log.base.name && *a == log.activity_type);
            if !unchanged && log.activity_type.is_some() {
                let disabled = get_row(ctx, ActivityType::DOCTYPE, s(&log.activity_type))?
                    .is_some_and(|r| int(&r, "disabled") != 0);
                if disabled {
                    return throw(format!(
                        "Row {}: Activity Type {} is disabled",
                        i + 1,
                        bold(s(&log.activity_type))
                    ));
                }
            }
        }
        Ok(())
    }

    /// `validate_overlap_for`: rentang waktu baris `index` tidak boleh menimpa baris lain milik pengguna/karyawan
    /// yang sama, di Timesheet ini atau Timesheet lain yang belum dibatalkan.
    fn validate_overlap_for(
        &self,
        ctx: &mut Ctx<'_>,
        fieldname: &str,
        index: usize,
        value: &str,
        ignore: bool,
    ) -> Result<()> {
        if value.is_empty() || ignore {
            return Ok(());
        }
        let log = &self.time_logs[index];
        let (Some(from), Some(to)) = (log.from_time, log.to_time) else {
            return Ok(());
        };
        let overlaps = |f: NaiveDateTime, t: NaiveDateTime| {
            (from > f && from < t) || (to > f && to < t) || (from <= f && to >= t)
        };
        // check_internal_overlap
        let internal = self.time_logs.iter().enumerate().any(|(j, other)| {
            j != index
                && match (other.from_time, other.to_time) {
                    (Some(f), Some(t)) => overlaps(f, t),
                    _ => false,
                }
        });
        let existing = if internal {
            Some(self.base.name.clone())
        } else {
            let mut found = None;
            for sheet in ctx
                .store
                .find(Self::DOCTYPE, &[(fieldname, Value::from(value))])?
            {
                let name = text(&sheet, "name");
                if name == self.base.name || int(&sheet, "docstatus") >= 2 {
                    continue;
                }
                let rows = ctx.store.find(
                    TimesheetDetail::DOCTYPE,
                    &[
                        ("parent", Value::from(name)),
                        ("parenttype", Value::from(Self::DOCTYPE)),
                    ],
                )?;
                for row in rows {
                    let other: TimesheetDetail = parse(row)?;
                    if let (Some(f), Some(t)) = (other.from_time, other.to_time) {
                        if other.base.name != log.base.name && overlaps(f, t) {
                            found = Some(name.to_string());
                            break;
                        }
                    }
                }
                if found.is_some() {
                    break;
                }
            }
            found
        };
        match existing {
            Some(existing) => Err(Error::validation_kind(
                "OverlapError",
                format!(
                    "Row {}: From Time and To Time of {} is overlapping with {existing}",
                    index + 1,
                    self.base.name
                ),
            )),
            None => Ok(()),
        }
    }

    fn validate_tasks_not_cancelled(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut cancelled = Vec::new();
        for log in &self.time_logs {
            let Some(task) = get_row(ctx, Task::DOCTYPE, s(&log.task))? else {
                continue;
            };
            if text(&task, "status") == "Cancelled" && !cancelled.contains(&s(&log.task)) {
                cancelled.push(s(&log.task));
            }
        }
        if !cancelled.is_empty() {
            return throw(format!(
                "Cannot log time against cancelled Tasks: {}",
                cancelled.join(", ")
            ));
        }
        Ok(())
    }

    /// `set_exchange_rate`: Timesheet bermata uang perusahaan selalu 1; mata uang asing tanpa kurs mengambil kurs
    /// pada tanggal mulai.
    fn set_exchange_rate(&mut self, ctx: &mut Ctx<'_>, previous: Option<&Timesheet>) -> Result<()> {
        let company = company_currency(ctx, s(&self.company))?;
        let date = self.start_date.map(|d| d.to_string()).unwrap_or_default();
        if self
            .currency
            .as_deref()
            .is_none_or(|c| c.is_empty() || c == company)
        {
            self.exchange_rate = Decimal::ONE;
            return Ok(());
        }
        let currency_changed =
            previous.is_some_and(|p| p.currency != self.currency && p.exchange_rate == self.exchange_rate);
        if currency_changed {
            self.exchange_rate = get_exchange_rate(ctx, s(&self.currency), &company, &date)?;
        } else if self.exchange_rate.is_zero() || self.exchange_rate == Decimal::ONE {
            let rate = get_exchange_rate(ctx, s(&self.currency), &company, &date)?;
            if rate.is_zero() || self.exchange_rate.is_zero() {
                self.exchange_rate = rate;
            }
        }
        Ok(())
    }

    fn update_cost(&mut self, ctx: &mut Ctx<'_>, previous: Option<&Timesheet>) -> Result<()> {
        let employee_changed =
            self.employee.is_some() && previous.is_some_and(|p| p.employee != self.employee);
        let sheet = CostContext {
            employee: s(&self.employee).to_string(),
            currency: s(&self.currency).to_string(),
            exchange_rate: self.exchange_rate,
            date: self.start_date.map(|d| d.to_string()).unwrap_or_default(),
        };
        for log in &mut self.time_logs {
            let before = previous.and_then(|p| {
                p.time_logs
                    .iter()
                    .find(|r| !log.base.name.is_empty() && r.base.name == log.base.name)
            });
            // clear_unchanged_rates: tarif karyawan lama diambil ulang untuk karyawan baru.
            if let (true, Some(before)) = (employee_changed && log.activity_type.is_some(), before) {
                if before.billing_rate == log.billing_rate {
                    log.billing_rate = Decimal::ZERO;
                }
                if before.costing_rate == log.costing_rate {
                    log.costing_rate = Decimal::ZERO;
                }
            }
            log.update_cost(ctx, &sheet, before)?;
        }
        Ok(())
    }

    fn calculate_total_amounts(&mut self, previous: Option<&Timesheet>) {
        let zero = Decimal::ZERO;
        let (mut hours, mut billable_hours, mut billed_hours) = (zero, zero, zero);
        let (mut billable, mut base_billable) = (zero, zero);
        let (mut costing, mut base_costing) = (zero, zero);
        let (mut billed, mut base_billed) = (zero, zero);
        for log in &mut self.time_logs {
            let before = previous.and_then(|p| {
                p.time_logs
                    .iter()
                    .find(|r| !log.base.name.is_empty() && r.base.name == log.base.name)
            });
            log.update_billing_hours(before);
            if !log.is_billable {
                log.billing_rate = zero;
            }
            hours += log.hours;
            costing += log.costing_amount;
            base_costing += log.base_costing_amount;
            if log.is_billable {
                billable_hours += log.billing_hours;
                billable += log.billing_amount;
                base_billable += log.base_billing_amount;
                if log.sales_invoice.is_some() {
                    billed += log.billing_amount;
                    base_billed += log.base_billing_amount;
                    billed_hours += log.billing_hours;
                }
            }
        }
        self.total_hours = hours;
        self.total_billable_hours = billable_hours;
        self.total_billed_hours = billed_hours;
        self.total_billable_amount = billable;
        self.base_total_billable_amount = base_billable;
        self.total_costing_amount = costing;
        self.base_total_costing_amount = base_costing;
        self.total_billed_amount = billed;
        self.base_total_billed_amount = base_billed;
    }

    fn calculate_percentage_billed(&mut self) {
        self.per_billed =
            if self.total_billed_amount > Decimal::ZERO && self.total_billable_amount > Decimal::ZERO {
                self.total_billed_amount * Decimal::from(100) / self.total_billable_amount
            } else if self.total_billed_hours > Decimal::ZERO && self.total_billable_hours > Decimal::ZERO {
                self.total_billed_hours * Decimal::from(100) / self.total_billable_hours
            } else {
                Decimal::ZERO
            };
    }

    fn validate_mandatory_fields(&self, require_from_time: bool) -> Result<()> {
        for (i, log) in self.time_logs.iter().enumerate() {
            if log.from_time.is_none() && (require_from_time || log.to_time.is_none()) {
                return throw(format!("Row {}: From Time and To Time is mandatory.", i + 1));
            }
            if log.activity_type.is_none() && self.employee.is_some() {
                return throw(format!("Row {}: Activity Type is mandatory.", i + 1));
            }
            if log.hours.is_zero() {
                return throw(format!("Row {}: Hours value must be greater than zero.", i + 1));
            }
        }
        Ok(())
    }

    /// `update_task_and_project`: waktu dan biaya Task dari baris yang di-submit, status Task, lalu Project.
    fn update_task_and_project(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut tasks: Vec<String> = Vec::new();
        let mut projects: Vec<String> = Vec::new();
        for log in &self.time_logs {
            let task_name = s(&log.task).to_string();
            if !task_name.is_empty() && !tasks.contains(&task_name) {
                let mut task: Task = document::get(ctx, &task_name)?;
                let logs = submitted_logs(ctx, &task_name)?;
                update_time_and_costing(&mut task, &logs);
                let status = get_task_status(&task, &logs);
                if status == "Completed" && s(&task.status) != "Completed" && task.completed_on.is_none() {
                    let last = logs
                        .iter()
                        .filter(|l| l.completed)
                        .filter_map(|l| l.to_time)
                        .max();
                    let today = ctx.now().date();
                    task.completed_on = Some(last.map_or(today, |d| d.date().min(today)));
                }
                task.status = Some(status);
                ctx.with_flags(
                    |f| f.ignore_permissions = true,
                    |ctx| document::save(ctx, &mut task),
                )?;
                tasks.push(task_name);
            }
            let project = s(&log.project).to_string();
            if !project.is_empty() && !projects.contains(&project) {
                projects.push(project);
            }
        }
        for name in projects {
            let mut project: Project = document::get(ctx, &name)?;
            ctx.with_flags(
                |f| f.ignore_permissions = true,
                |ctx| document::save(ctx, &mut project),
            )?;
        }
        Ok(())
    }
}

/// Baris Timesheet yang di-submit untuk tugas `task`.
fn submitted_logs(ctx: &mut Ctx<'_>, task: &str) -> Result<Vec<TimesheetDetail>> {
    find(
        ctx,
        TimesheetDetail::DOCTYPE,
        &[
            ("task", Value::from(task)),
            ("docstatus", Value::from(1)),
            ("parenttype", Value::from(Timesheet::DOCTYPE)),
        ],
    )?
    .into_iter()
    .map(parse)
    .collect()
}

/// `Task.update_time_and_costing`.
fn update_time_and_costing(task: &mut Task, logs: &[TimesheetDetail]) {
    task.total_costing_amount = logs.iter().map(|l| l.base_costing_amount).sum();
    task.total_billing_amount = logs.iter().map(|l| l.base_billing_amount).sum();
    task.actual_time = logs.iter().map(|l| l.hours).sum();
    task.act_start_date = logs.iter().filter_map(|l| l.from_time).min().map(|d| d.date());
    task.act_end_date = logs.iter().filter_map(|l| l.to_time).max().map(|d| d.date());
}

/// `get_task_status`: status dari baris yang di-submit; tugas Completed atau Cancelled tidak dibuka lagi.
fn get_task_status(task: &Task, logs: &[TimesheetDetail]) -> String {
    let status = s(&task.status);
    if matches!(status, "Completed" | "Cancelled") {
        return status.to_string();
    }
    if logs.is_empty() {
        return "Open".into();
    }
    if logs.iter().any(|l| l.completed) {
        "Completed".into()
    } else {
        "Working".into()
    }
}
