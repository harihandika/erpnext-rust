//! Service Level Agreement (SUP-02-004), port `support/doctype/service_level_agreement/service_level_agreement.py`:
//! validasi perjanjian, pemilihan SLA aktif untuk Issue, tenggat respons/penyelesaian dalam jam kerja (hari libur,
//! waktu tahan), status perjanjian, serta job `fail_overdue_agreements` (SUP-08-001) dan `check_agreement_status`
//! (SUP-08-003). Hook `apply` (SUP-08-004) dijalankan oleh validasi Issue.
//!
//! Belum: `condition` (butuh `safe_eval`; SLA bersyarat tidak dipilih), custom field SLA untuk DocType selain Issue,
//! zona waktu pengguna, dan event Communication (SUP-08-005).

use std::collections::BTreeMap;

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Weekday};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::ToPrimitive;
use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Result, collab, nestedset, single, store};

use crate::util::{bold, find, get_row, int, s, seconds, text, throw};
use crate::{Issue, ServiceLevelAgreement};

/// Urutan `get_weekdays`.
pub const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

fn weekday_name(date: NaiveDate) -> &'static str {
    let index = match date.weekday() {
        Weekday::Mon => 0,
        Weekday::Tue => 1,
        Weekday::Wed => 2,
        Weekday::Thu => 3,
        Weekday::Fri => 4,
        Weekday::Sat => 5,
        Weekday::Sun => 6,
    };
    WEEKDAYS[index]
}

fn secs(t: NaiveTime) -> i64 {
    i64::from(t.num_seconds_from_midnight())
}

fn at(date: NaiveDate, seconds: i64) -> NaiveDateTime {
    date.and_time(NaiveTime::MIN) + Duration::seconds(seconds)
}

fn whole(value: Decimal) -> i64 {
    value.trunc().to_i64().unwrap_or(0)
}

pub(crate) fn tracking(ctx: &mut Ctx<'_>) -> Result<bool> {
    let value = single::get_value(ctx, "Support Settings", "track_service_level_agreement")?;
    Ok(frappe_core::num::cint(&value, 0) != 0)
}

/// Jam layanan per hari kerja (detik sejak tengah malam) dan hari libur.
#[derive(Debug, Clone, Default)]
pub struct Calendar {
    days: BTreeMap<String, (i64, i64)>,
    holidays: Vec<NaiveDate>,
}

impl Calendar {
    /// Kalender dari `support_and_resolution` dan `holiday_list` perjanjian.
    pub fn of(ctx: &mut Ctx<'_>, sla: &ServiceLevelAgreement) -> Result<Calendar> {
        let mut days = BTreeMap::new();
        for day in &sla.support_and_resolution {
            let (Some(start), Some(end)) = (day.start_time, day.end_time) else {
                continue;
            };
            days.insert(s(&day.workday).to_string(), (secs(start), secs(end)));
        }
        let holidays = find(ctx, "Holiday", &[("parent", Value::from(s(&sla.holiday_list)))])?
            .iter()
            .filter_map(|r| {
                text(r, "holiday_date")
                    .get(..10)
                    .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
            })
            .collect();
        Ok(Calendar { days, holidays })
    }

    fn hours(&self, date: NaiveDate) -> Option<(i64, i64)> {
        self.days.get(weekday_name(date)).copied()
    }

    fn working(&self, date: NaiveDate) -> Option<(i64, i64)> {
        if self.holidays.contains(&date) {
            return None;
        }
        self.hours(date)
    }
}

/// `add_working_seconds`: waktu setelah `allotted` detik kerja sejak `start`.
pub fn add_working_seconds(start: NaiveDateTime, allotted: i64, calendar: &Calendar) -> NaiveDateTime {
    if allotted <= 0 {
        return start;
    }
    let mut remaining = allotted;
    let mut current = start;
    let mut expected = current;
    let mut end_time = None;
    let mut done = false;
    let mut guard = 0;
    while !done && guard < 3660 {
        guard += 1;
        if let Some((open, close)) = calendar.working(current.date()) {
            let now = secs(current.time());
            let start_time = if current.date() == start.date() && now > open {
                now
            } else {
                open
            };
            end_time = Some(close);
            let left = close - start_time;
            if left > 0 {
                if left >= remaining {
                    expected = at(current.date(), start_time + remaining);
                    done = true;
                } else {
                    remaining -= left;
                }
            }
        }
        if !done {
            current += Duration::days(1);
        }
    }
    match end_time {
        Some(close) if remaining >= 86400 => at(current.date(), close),
        _ => expected,
    }
}

/// `get_working_seconds_between`.
pub fn get_working_seconds_between(start: NaiveDateTime, end: NaiveDateTime, calendar: &Calendar) -> i64 {
    let mut total = 0;
    let mut day = start.date();
    while day <= end.date() {
        if let Some((open, close)) = calendar.working(day) {
            let opens = at(day, open).max(start);
            let closes = at(day, close).min(end);
            total += (closes - opens).num_seconds().max(0);
        }
        day += Duration::days(1);
    }
    total
}

/// `get_repeated`.
fn get_repeated(values: &[String]) -> String {
    let mut seen: Vec<&str> = Vec::new();
    let mut repeated: Vec<&str> = Vec::new();
    for value in values {
        if !seen.contains(&value.as_str()) {
            seen.push(value);
        } else if !repeated.contains(&value.as_str()) {
            repeated.push(value);
        }
    }
    repeated.join(" ")
}

/// Modul yang DocType-nya tidak boleh diberi SLA (`validate_selected_doctype`).
const EXCLUDED_MODULES: &[&str] = &[
    "Email",
    "Core",
    "Custom",
    "Event Streaming",
    "Social",
    "Data Migration",
    "Geo",
    "Desk",
];

impl Controller for ServiceLevelAgreement {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // validate_selected_doctype
        let document_type = s(&self.document_type).to_string();
        let valid = ctx.registry.get(&document_type).ok().is_some_and(|meta| {
            !meta.issingle
                && !meta.istable
                && !meta.is_submittable
                && !matches!(document_type.as_str(), "Cost Center" | "Company")
                && !EXCLUDED_MODULES.contains(&meta.module.as_str())
        });
        if !valid {
            return throw("Please select a valid document type.");
        }
        // validate_doc
        if self.enabled && !tracking(ctx)? {
            return throw(format!(
                "{} is not enabled in Support Settings",
                bold("Track Service Level Agreement")
            ));
        }
        let others: Vec<_> = ctx
            .store
            .find(
                Self::DOCTYPE,
                &[("document_type", Value::from(document_type.as_str()))],
            )?
            .into_iter()
            .filter(|r| text(r, "name") != self.base.name)
            .collect();
        if self.default_service_level_agreement
            && others
                .iter()
                .any(|r| int(r, "default_service_level_agreement") != 0)
        {
            return throw(format!(
                "Default Service Level Agreement for {document_type} already exists."
            ));
        }
        if let (Some(entity_type), Some(entity)) = (&self.entity_type, &self.entity) {
            let all = ctx.store.find(
                Self::DOCTYPE,
                &[
                    ("entity_type", Value::from(entity_type.as_str())),
                    ("entity", Value::from(entity.as_str())),
                ],
            )?;
            if !entity_type.is_empty() && all.iter().any(|r| text(r, "name") != self.base.name) {
                return throw(format!(
                    "Service Level Agreement for {} {} already exists.",
                    bold(entity_type),
                    bold(entity)
                ));
            }
        }
        // validate_status_field
        let has_status = ctx
            .registry
            .get(&document_type)
            .ok()
            .is_some_and(|meta| meta.fields.iter().any(|f| f.fieldname == "status"));
        if !has_status {
            return throw(format!(
                "The Document Type {} must have a Status field to configure Service Level Agreement",
                bold(&document_type)
            ));
        }
        self.check_priorities()?;
        self.check_support_and_resolution()
    }
}

impl ServiceLevelAgreement {
    fn check_priorities(&mut self) -> Result<()> {
        let mut priorities = Vec::new();
        for (i, priority) in self.priorities.iter().enumerate() {
            let name = s(&priority.priority);
            if priority.response_time.is_zero() {
                return throw(format!("Set Response Time for Priority {name} in row {}.", i + 1));
            }
            if self.apply_sla_for_resolution {
                if priority.resolution_time.is_zero() {
                    return throw(format!("Set Response Time for Priority {name} in row {}.", i + 1));
                }
                if priority.response_time > priority.resolution_time {
                    return throw(format!(
                        "Response Time for {name} priority in row {} can't be greater than Resolution Time.",
                        i + 1
                    ));
                }
            }
            priorities.push(name.to_string());
        }
        let repeated = get_repeated(&priorities);
        if !repeated.is_empty() {
            return throw(format!("Priority {repeated} has been repeated."));
        }
        match self.priorities.iter().find(|p| p.default_priority) {
            Some(p) => self.default_priority = p.priority.clone(),
            None => return throw("Select a Default Priority."),
        }
        Ok(())
    }

    fn check_support_and_resolution(&mut self) -> Result<()> {
        let mut days = Vec::new();
        for day in &self.support_and_resolution {
            let workday = s(&day.workday).to_string();
            if let (Some(start), Some(end)) = (day.start_time, day.end_time) {
                if start >= end {
                    return throw(format!(
                        "Start Time can't be greater than or equal to End Time for {workday}."
                    ));
                }
            }
            days.push(workday);
        }
        let repeated = get_repeated(&days);
        if !repeated.is_empty() {
            return throw(format!("Workday {repeated} has been repeated."));
        }
        // `idx` mengikuti urutan hari dalam seminggu.
        self.support_and_resolution
            .sort_by_key(|d| WEEKDAYS.iter().position(|w| *w == s(&d.workday)).unwrap_or(7));
        Ok(())
    }

    /// Detik respons dan penyelesaian untuk prioritas `priority` (`get_service_level_agreement_priority`).
    fn allotted(&self, priority: &str) -> (i64, i64) {
        self.priorities
            .iter()
            .find(|p| s(&p.priority) == priority)
            .map_or((0, 0), |p| (whole(p.response_time), whole(p.resolution_time)))
    }

    fn statuses(&self) -> (Vec<String>, Vec<String>) {
        let hold = self
            .pause_sla_on
            .iter()
            .map(|r| s(&r.status).to_string())
            .collect();
        let fulfilled = self
            .sla_fulfilled_on
            .iter()
            .map(|r| s(&r.status).to_string())
            .collect();
        (hold, fulfilled)
    }
}

/// `check_agreement_status` (harian): perjanjian yang lewat tanggal akhirnya dinonaktifkan.
pub fn check_agreement_status(ctx: &mut Ctx<'_>) -> Result<()> {
    let today = ctx.now().date().to_string();
    for row in ctx
        .store
        .find(ServiceLevelAgreement::DOCTYPE, &[("enabled", Value::from(1))])?
    {
        let end = text(&row, "end_date").get(..10).unwrap_or("").to_string();
        if !end.is_empty() && end < today {
            store::set_value(
                ctx.store,
                ServiceLevelAgreement::DOCTYPE,
                text(&row, "name"),
                &[("enabled", Value::from(0))],
            )?;
        }
    }
    Ok(())
}

/// Method Python yang digantikan [`check_agreement_status`].
pub const CHECK_STATUS_JOB: &str =
    "erpnext.support.doctype.service_level_agreement.service_level_agreement.check_agreement_status";
/// Method Python yang digantikan [`fail_overdue_agreements`].
pub const FAIL_OVERDUE_JOB: &str =
    "erpnext.support.doctype.service_level_agreement.service_level_agreement.fail_overdue_agreements";

fn is_valid_today(sla: &ServiceLevelAgreement, today: NaiveDate) -> bool {
    sla.start_date.is_none_or(|d| d <= today) && sla.end_date.is_none_or(|d| d >= today)
}

/// Pelanggan, grup pelanggan, dan wilayah beserta leluhurnya (`get_sla_entities`).
pub(crate) fn sla_entities(ctx: &mut Ctx<'_>, customer: &str) -> Result<Vec<String>> {
    let Some(row) = get_row(ctx, "Customer", customer)? else {
        return Ok(if customer.is_empty() {
            Vec::new()
        } else {
            vec![customer.to_string()]
        });
    };
    let mut entities = vec![customer.to_string()];
    for (doctype, field) in [("Customer Group", "customer_group"), ("Territory", "territory")] {
        let value = text(&row, field).to_string();
        if value.is_empty() {
            continue;
        }
        entities.push(value.clone());
        if ctx.registry.has(doctype) {
            entities.extend(nestedset::ancestors_of(ctx, doctype, &value)?);
        }
    }
    Ok(entities)
}

/// `get_active_service_level_agreement_for` untuk Issue.
pub fn get_active_sla_for(ctx: &mut Ctx<'_>, issue: &Issue) -> Result<Option<ServiceLevelAgreement>> {
    if !tracking(ctx)? {
        return Ok(None);
    }
    let today = ctx.now().date();
    let entities = sla_entities(ctx, s(&issue.customer))?;
    let mut defaults = Vec::new();
    let mut matches = Vec::new();
    for row in ctx.store.find(
        ServiceLevelAgreement::DOCTYPE,
        &[
            ("document_type", Value::from(Issue::DOCTYPE)),
            ("enabled", Value::from(1)),
        ],
    )? {
        let sla: ServiceLevelAgreement = document::get(ctx, text(&row, "name"))?;
        if issue.priority.is_some() && !sla.priorities.iter().any(|p| p.priority == issue.priority) {
            continue;
        }
        if !is_valid_today(&sla, today) {
            continue;
        }
        if sla.default_service_level_agreement {
            defaults.push(sla);
            continue;
        }
        let entity_ok =
            s(&sla.entity_type).is_empty() || entities.iter().any(|e| Some(e) == sla.entity.as_ref());
        // `condition` belum bisa dievaluasi: perjanjian bersyarat tidak dipilih.
        if entity_ok && s(&sla.condition).trim().is_empty() {
            matches.push(sla);
        }
    }
    let rank = |sla: &ServiceLevelAgreement| {
        entities
            .iter()
            .position(|e| Some(e) == sla.entity.as_ref())
            .unwrap_or(entities.len())
    };
    matches.sort_by_key(rank);
    matches.extend(defaults);
    let selected = matches
        .iter()
        .position(|sla| Some(&sla.base.name) == issue.service_level_agreement.as_ref())
        .unwrap_or(0);
    Ok(if matches.is_empty() {
        None
    } else {
        Some(matches.swap_remove(selected))
    })
}

/// `apply` (validasi Issue): SLA aktif dipasang dan metriknya dihitung, atau SLA dilepas bila tidak ada yang cocok.
pub fn apply(ctx: &mut Ctx<'_>, issue: &mut Issue) -> Result<()> {
    let any = !ctx
        .store
        .find(
            ServiceLevelAgreement::DOCTYPE,
            &[("document_type", Value::from(Issue::DOCTYPE))],
        )?
        .is_empty();
    if !any || stays_resolved(ctx, issue)? {
        return Ok(());
    }
    let Some(sla) = get_active_sla_for(ctx, issue)? else {
        issue.service_level_agreement = None;
        issue.response_by = None;
        issue.sla_resolution_by = None;
        issue.agreement_status = None;
        return Ok(());
    };
    // process_sla
    if issue.base.creation.is_none() {
        issue.base.creation = Some(ctx.now());
        issue.service_level_agreement_creation = Some(ctx.now());
    }
    issue.service_level_agreement = Some(sla.base.name.clone());
    if issue.priority.is_none() {
        issue.priority = sla.default_priority.clone();
    }
    let (hold, fulfilled) = sla.statuses();
    handle_status_change(ctx, issue, sla.apply_sla_for_resolution, &hold, &fulfilled, false)?;
    update_response_and_resolution_metrics(ctx, issue, &sla)?;
    update_agreement_status(ctx, issue, sla.apply_sla_for_resolution);
    Ok(())
}

/// `stays_resolved`: dokumen yang tetap selesai mempertahankan hasil SLA saat ia diselesaikan.
fn stays_resolved(ctx: &mut Ctx<'_>, issue: &Issue) -> Result<bool> {
    let Some(previous) = document::previous(ctx, issue)? else {
        return Ok(false);
    };
    let Some(sla_name) = issue.service_level_agreement.clone() else {
        return Ok(false);
    };
    if previous.service_level_agreement != issue.service_level_agreement
        || previous.priority != issue.priority
        || previous.service_level_agreement_creation != issue.service_level_agreement_creation
    {
        return Ok(false);
    }
    let fulfilled: Vec<String> = find(
        ctx,
        "SLA Fulfilled On Status",
        &[("parent", Value::from(sla_name.as_str()))],
    )?
    .iter()
    .map(|r| text(r, "status").to_string())
    .collect();
    Ok(fulfilled.iter().any(|f| Some(f) == issue.status.as_ref())
        && fulfilled.iter().any(|f| Some(f) == previous.status.as_ref()))
}

fn start_of(issue: &Issue) -> NaiveDateTime {
    issue
        .service_level_agreement_creation
        .or(issue.base.creation)
        .unwrap_or_default()
}

/// `handle_status_change`: metrik tahan dan penyelesaian pada perubahan status; respons pertama hanya dengan SLA.
pub fn handle_status_change(
    ctx: &mut Ctx<'_>,
    issue: &mut Issue,
    apply_sla_for_resolution: bool,
    hold: &[String],
    fulfilled: &[String],
    on_first_reply: bool,
) -> Result<()> {
    let now = ctx.now();
    let prev_status = if issue.base.name.is_empty() {
        String::new()
    } else {
        get_row(ctx, Issue::DOCTYPE, &issue.base.name)?
            .map(|r| text(&r, "status").to_string())
            .unwrap_or_default()
    };
    let status = s(&issue.status).to_string();
    let is_hold = |st: &str| hold.iter().any(|h| h == st);
    let is_fulfilled = |st: &str| fulfilled.iter().any(|f| f == st);
    let is_open = |st: &str| !is_hold(st) && !is_fulfilled(st);
    let hold_hours = |issue: &mut Issue| {
        if let Some(since) = issue.sla_resolution_date.or(issue.on_hold_since) {
            issue.total_hold_time += seconds(now - since);
        }
        issue.on_hold_since = None;
    };
    if (is_open(&prev_status) && !is_open(&status)) || on_first_reply {
        set_first_response(ctx, issue, now)?;
    }
    if is_open(&prev_status) && is_hold(&status) {
        issue.on_hold_since = Some(now);
    }
    if is_hold(&prev_status) && is_open(&status) {
        hold_hours(issue);
        reset_resolution_metrics(issue);
    }
    if is_open(&prev_status) && is_fulfilled(&status) {
        issue.sla_resolution_date = Some(now);
        set_resolution_time(ctx, issue)?;
    }
    if is_fulfilled(&prev_status) && is_open(&status) {
        hold_hours(issue);
        reset_resolution_metrics(issue);
    }
    if is_fulfilled(&prev_status) && is_hold(&status) {
        hold_hours(issue);
        reset_resolution_metrics(issue);
        issue.on_hold_since = Some(now);
    }
    if is_hold(&prev_status) && is_fulfilled(&status) {
        hold_hours(issue);
        if apply_sla_for_resolution {
            issue.sla_resolution_date = Some(now);
            set_resolution_time(ctx, issue)?;
        }
    }
    Ok(())
}

fn set_first_response(ctx: &mut Ctx<'_>, issue: &mut Issue, now: NaiveDateTime) -> Result<()> {
    if issue.service_level_agreement.is_none() || issue.first_responded_on.is_some() {
        return Ok(());
    }
    issue.first_responded_on = Some(now);
    issue.first_response_time = crate::issue::calculate_first_response_time(ctx, issue, now)?;
    if issue.response_by.is_some_and(|by| now > by) {
        // record_assigned_users_on_failure
        let users = collab::assignees(ctx, Issue::DOCTYPE, &issue.base.name)?;
        if !users.is_empty() {
            let mut names = Vec::new();
            for user in &users {
                names.push(collab::fullname(ctx, user)?);
            }
            let message = format!("First Response SLA Failed by {}", names.join(", "));
            collab::add_comment(ctx, Issue::DOCTYPE, &issue.base.name, "Assigned", &message)?;
        }
    }
    Ok(())
}

fn reset_resolution_metrics(issue: &mut Issue) {
    issue.sla_resolution_date = None;
    issue.resolution_time = Decimal::ZERO;
    issue.user_resolution_time = Decimal::ZERO;
}

/// `set_resolution_time`: lama penyelesaian, dan versi pengguna tanpa waktu menunggu balasan pelanggan.
fn set_resolution_time(ctx: &mut Ctx<'_>, issue: &mut Issue) -> Result<()> {
    let Some(resolved) = issue.sla_resolution_date else {
        return Ok(());
    };
    let total = seconds(resolved - start_of(issue));
    issue.resolution_time = total;
    let mut communications = find(
        ctx,
        "Communication",
        &[
            ("reference_doctype", Value::from(Issue::DOCTYPE)),
            ("reference_name", Value::from(issue.base.name.as_str())),
        ],
    )?;
    communications.sort_by(|a, b| text(a, "creation").cmp(text(b, "creation")));
    let parse = |r: &frappe_core::Row| {
        NaiveDateTime::parse_from_str(text(r, "creation"), "%Y-%m-%d %H:%M:%S%.f").ok()
    };
    let mut pending = Decimal::ZERO;
    for pair in communications.windows(2) {
        if text(&pair[1], "sent_or_received") == "Received" && text(&pair[0], "sent_or_received") == "Sent" {
            if let (Some(sent), Some(received)) = (parse(&pair[0]), parse(&pair[1])) {
                let wait = seconds(received - sent);
                if wait > Decimal::ZERO {
                    pending += wait;
                }
            }
        }
    }
    issue.user_resolution_time = total - pending;
    Ok(())
}

/// Tenggat respons atau penyelesaian, digeser oleh waktu kerja selama dokumen ditahan (`SLADeadline`).
struct Deadline<'a> {
    previous: Option<&'a Issue>,
    current_sla: Option<&'a str>,
    resolution: bool,
    allotted: i64,
    calendar: &'a Calendar,
    start: NaiveDateTime,
}

fn hold_start(issue: &Issue) -> Option<NaiveDateTime> {
    issue.sla_resolution_date.or(issue.on_hold_since)
}

impl Deadline<'_> {
    fn field(&self, issue: &Issue) -> Option<NaiveDateTime> {
        if self.resolution {
            issue.sla_resolution_by
        } else {
            issue.response_by
        }
    }

    fn get(&self, ctx: &mut Ctx<'_>, current: &Issue, moves_on_resume: bool) -> Result<NaiveDateTime> {
        let mut hold = self.previous_hold_seconds(ctx)?;
        if moves_on_resume {
            hold += self.resumed_hold_seconds(ctx, current);
        }
        let deadline = add_working_seconds(self.start, self.allotted, self.calendar);
        Ok(add_working_seconds(deadline, hold, self.calendar))
    }

    fn previous_hold_seconds(&self, ctx: &mut Ctx<'_>) -> Result<i64> {
        let Some(previous) = self.previous else {
            return Ok(0);
        };
        let Some(previous_deadline) = self.field(previous) else {
            return Ok(0);
        };
        if previous.total_hold_time.is_zero() {
            return Ok(0);
        }
        let previous_sla = s(&previous.service_level_agreement);
        if previous_sla.is_empty() {
            return Ok(0);
        }
        let Ok(sla) = document::get::<ServiceLevelAgreement>(ctx, previous_sla) else {
            return Ok(0);
        };
        let (response, resolution) = sla.allotted(s(&previous.priority));
        let allotted = if self.resolution { resolution } else { response };
        if allotted == 0 {
            return Ok(0);
        }
        let own;
        let calendar = if Some(previous_sla) == self.current_sla {
            self.calendar
        } else {
            own = Calendar::of(ctx, &sla)?;
            &own
        };
        let without_hold = add_working_seconds(start_of(previous), allotted, calendar);
        Ok(get_working_seconds_between(
            without_hold,
            previous_deadline,
            calendar,
        ))
    }

    fn resumed_hold_seconds(&self, ctx: &mut Ctx<'_>, current: &Issue) -> i64 {
        let Some(since) = self.previous.and_then(hold_start) else {
            return 0;
        };
        if hold_start(current).is_some_and(|h| h <= since) {
            return 0;
        }
        if self
            .previous
            .and_then(|p| self.field(p))
            .is_some_and(|d| since >= d)
        {
            return 0;
        }
        get_working_seconds_between(since, ctx.now(), self.calendar)
    }
}

/// `update_response_and_resolution_metrics`.
fn update_response_and_resolution_metrics(
    ctx: &mut Ctx<'_>,
    issue: &mut Issue,
    sla: &ServiceLevelAgreement,
) -> Result<()> {
    let (response, resolution) = sla.allotted(s(&issue.priority));
    let calendar = Calendar::of(ctx, sla)?;
    let previous = document::previous(ctx, issue)?;
    let start = start_of(issue);
    let current_sla = issue.service_level_agreement.clone();
    let mut deadline = Deadline {
        previous: previous.as_ref(),
        current_sla: current_sla.as_deref(),
        resolution: false,
        allotted: response,
        calendar: &calendar,
        start,
    };
    issue.response_by = Some(deadline.get(ctx, issue, issue.first_responded_on.is_none())?);
    if sla.apply_sla_for_resolution {
        deadline.resolution = true;
        deadline.allotted = resolution;
        issue.sla_resolution_by = Some(deadline.get(ctx, issue, true)?);
    }
    Ok(())
}

/// `has_missed_deadline`: selesai setelah tenggat, atau belum selesai dan tenggat lewat sebelum sekarang/ditahan.
fn has_missed_deadline(
    done_on: Option<NaiveDateTime>,
    deadline: Option<NaiveDateTime>,
    on_hold_since: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> bool {
    let Some(deadline) = deadline else {
        return false;
    };
    done_on.or(on_hold_since).unwrap_or(now) > deadline
}

/// `update_agreement_status`.
pub fn update_agreement_status(ctx: &Ctx<'_>, issue: &mut Issue, apply_sla_for_resolution: bool) {
    let now = ctx.now();
    let failed = has_missed_deadline(
        issue.first_responded_on,
        issue.response_by,
        issue.on_hold_since,
        now,
    ) || (apply_sla_for_resolution
        && has_missed_deadline(
            issue.sla_resolution_date,
            issue.sla_resolution_by,
            issue.on_hold_since,
            now,
        ));
    let status = if failed {
        "Failed"
    } else if issue.first_responded_on.is_none() {
        "First Response Due"
    } else if apply_sla_for_resolution && issue.sla_resolution_date.is_none() {
        "Resolution Due"
    } else {
        "Fulfilled"
    };
    issue.agreement_status = Some(status.into());
}

fn is_overdue(issue: &Issue, now: NaiveDateTime) -> bool {
    match s(&issue.agreement_status) {
        "First Response Due" => has_missed_deadline(
            issue.first_responded_on,
            issue.response_by,
            issue.on_hold_since,
            now,
        ),
        "Resolution Due" => has_missed_deadline(
            issue.sla_resolution_date,
            issue.sla_resolution_by,
            issue.on_hold_since,
            now,
        ),
        _ => false,
    }
}

/// `fail_overdue_agreements` (per jam): Issue terbuka gagal SLA begitu tenggatnya lewat, kecuali sedang ditahan.
pub fn fail_overdue_agreements(ctx: &mut Ctx<'_>) -> Result<()> {
    if !tracking(ctx)? {
        return Ok(());
    }
    let now = ctx.now();
    for row in ctx.store.find(Issue::DOCTYPE, &[])? {
        if text(&row, "service_level_agreement").is_empty()
            || !matches!(
                text(&row, "agreement_status"),
                "First Response Due" | "Resolution Due"
            )
        {
            continue;
        }
        let issue: Issue = document::get(ctx, text(&row, "name"))?;
        if is_overdue(&issue, now) {
            store::set_value(
                ctx.store,
                Issue::DOCTYPE,
                &issue.base.name,
                &[("agreement_status", Value::from("Failed"))],
            )?;
        }
    }
    Ok(())
}
