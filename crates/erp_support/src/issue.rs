//! Issue (SUP-02-001), port `support/doctype/issue/issue.py`: pelapor dari pengguna, Lead/Contact/Customer dari
//! email pelapor, jam pembukaan, SLA ([`crate::sla::apply`]), metrik penyelesaian tanpa SLA, penutupan tugas saat
//! selesai, waktu respons pertama dalam jam layanan, serta job `auto_close_tickets` (SUP-08-002) dan event
//! `Contact.on_trash` (SUP-08-008).
//!
//! Belum: Communication dari portal pelanggan, pemulihan field staf untuk pengguna website, `split_issue`,
//! `make_issue_from_communication`, daftar portal, dan event Communication SLA/buka kembali (SUP-08-005/007). `make_task`
//! (SUP-06-001) ada di [`crate::api`].

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::{Datelike, Duration, NaiveDateTime, NaiveTime, Timelike};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Result, defaults, permissions, single, store};

use crate::sla::{self, WEEKDAYS};
use crate::util::{close_all_assignments, find, get_row, s, seconds, text};
use crate::{Issue, ServiceLevelAgreement};

/// Status yang menandai Issue selesai.
pub const RESOLVED_STATUSES: [&str; 2] = ["Resolved", "Closed"];

/// Alamat email dari `"Nama <email>"` (`email.utils.parseaddr`).
fn email_of(value: &str) -> String {
    let value = value.trim();
    match (value.find('<'), value.rfind('>')) {
        (Some(open), Some(close)) if open < close => value[open + 1..close].trim().to_string(),
        _ if value.contains('@') => value.to_string(),
        _ => String::new(),
    }
}

impl Controller for Issue {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if ctx.user != "Guest" && self.raised_by.as_deref().is_none_or(str::is_empty) {
            // get_email_address: email pengguna, atau id pengguna.
            let user = ctx.user.clone();
            let email = get_row(ctx, "User", &user)?
                .map(|r| text(&r, "email").to_string())
                .filter(|e| !e.is_empty())
                .unwrap_or(user);
            self.raised_by = Some(email);
        }
        let raised_by = s(&self.raised_by).to_string();
        self.set_lead_contact(ctx, &raised_by)?;
        if self.opening_time.is_none() {
            self.opening_time = self.base.creation.map(|c| c.time());
        }
        sla::apply(ctx, self)
    }

    fn before_save(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.service_level_agreement.is_none() {
            // record_resolution_metrics
            let resolved: Vec<String> = RESOLVED_STATUSES.iter().map(|s| s.to_string()).collect();
            sla::handle_status_change(ctx, self, true, &[], &resolved, false)?;
        }
        Ok(())
    }

    fn on_change(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if RESOLVED_STATUSES.contains(&s(&self.status)) && document::has_value_changed(ctx, self, "status")? {
            close_all_assignments(ctx, Self::DOCTYPE, &self.base.name)?;
        }
        Ok(())
    }
}

impl Issue {
    fn set_lead_contact(&mut self, ctx: &mut Ctx<'_>, raised_by: &str) -> Result<()> {
        let email = email_of(raised_by);
        if email.is_empty() {
            return Ok(());
        }
        if self.lead.is_none() {
            self.lead = find(ctx, "Lead", &[("email_id", Value::from(email.as_str()))])?
                .first()
                .map(|r| text(r, "name").to_string());
        }
        if self.contact.is_none() && self.customer.is_none() {
            self.contact = find(
                ctx,
                "Contact Email",
                &[
                    ("email_id", Value::from(email.as_str())),
                    ("parenttype", Value::from("Contact")),
                ],
            )?
            .first()
            .map(|r| text(r, "parent").to_string())
            .filter(|c| !c.is_empty());
            if let Some(contact) = self.contact.clone() {
                // contact.get_link_for("Customer")
                self.customer = find(
                    ctx,
                    "Dynamic Link",
                    &[
                        ("parent", Value::from(contact.as_str())),
                        ("parenttype", Value::from("Contact")),
                        ("link_doctype", Value::from("Customer")),
                    ],
                )?
                .first()
                .map(|r| text(r, "link_name").to_string())
                .filter(|c| !c.is_empty());
            }
        }
        if self.company.is_none() {
            let lead_company = match self.lead.clone() {
                Some(lead) => get_row(ctx, "Lead", &lead)?
                    .map(|r| text(&r, "company").to_string())
                    .unwrap_or_default(),
                None => String::new(),
            };
            self.company = if lead_company.is_empty() {
                match defaults::get_default(ctx, "Company", "__default")? {
                    Some(c) => Some(c),
                    None => defaults::get_default(ctx, "company", "__default")?,
                }
            } else {
                Some(lead_company)
            };
        }
        Ok(())
    }
}

/// Jam layanan (detik sejak tengah malam) pada tanggal `at` (`get_working_hours`).
fn working_hours(days: &[(String, i64, i64)], at: NaiveDateTime) -> Option<(i64, i64)> {
    let weekday = WEEKDAYS[at.date().weekday().num_days_from_monday() as usize];
    days.iter()
        .find(|(d, _, _)| d == weekday)
        .map(|(_, start, end)| (*start, *end))
}

fn time_of(at: NaiveDateTime) -> i64 {
    secs(at.time())
}

fn secs(t: NaiveTime) -> i64 {
    i64::from(t.num_seconds_from_midnight())
}

fn during(days: &[(String, i64, i64)], at: NaiveDateTime) -> bool {
    working_hours(days, at).is_some_and(|(start, end)| (start..=end).contains(&time_of(at)))
}

fn before_hours(days: &[(String, i64, i64)], at: NaiveDateTime) -> bool {
    working_hours(days, at).is_some_and(|(start, _)| time_of(at) < start)
}

fn elapsed(start: i64, end: i64) -> Decimal {
    Decimal::from(end - start)
}

/// `calculate_first_response_time`: detik dalam jam layanan antara pembuatan Issue (atau SLA) dan respons pertama.
/// Nilai 1 dipakai alih-alih 0 seperti di ERPNext.
pub fn calculate_first_response_time(
    ctx: &mut Ctx<'_>,
    issue: &Issue,
    responded_on: NaiveDateTime,
) -> Result<Decimal> {
    let created = issue
        .service_level_agreement_creation
        .or(issue.base.creation)
        .unwrap_or(responded_on);
    let sla: ServiceLevelAgreement = document::get(ctx, s(&issue.service_level_agreement))?;
    let days: Vec<(String, i64, i64)> = sla
        .support_and_resolution
        .iter()
        .filter_map(|d| {
            let (start, end) = (d.start_time?, d.end_time?);
            Some((s(&d.workday).to_string(), secs(start), secs(end)))
        })
        .collect();
    let one = Decimal::ONE;
    if created.date() == responded_on.date() {
        let Some((start, end)) = working_hours(&days, created) else {
            return Ok(one);
        };
        return Ok(match (during(&days, created), during(&days, responded_on)) {
            (true, true) => seconds(responded_on - created),
            (true, false) => elapsed(time_of(created), end),
            (false, true) => elapsed(start, time_of(responded_on)),
            (false, false) => one,
        });
    }
    let gap = (responded_on.date() - created.date()).num_days();
    let mut total = Decimal::ZERO;
    for i in 0..(gap - 1).max(0) {
        let day = created + Duration::days(i + 1);
        if let Some((start, end)) = working_hours(&days, day) {
            total += elapsed(start, end);
        }
    }
    if let Some((start, end)) = working_hours(&days, created) {
        if during(&days, created) {
            total += elapsed(time_of(created), end);
        } else if before_hours(&days, created) {
            total += elapsed(start, end);
        }
    }
    if let Some((start, end)) = working_hours(&days, responded_on) {
        if during(&days, responded_on) {
            total += elapsed(start, time_of(responded_on));
        } else if !before_hours(&days, responded_on) {
            total += elapsed(start, end);
        }
    }
    Ok(if total.is_zero() { one } else { total })
}

/// `set_status`: ubah status satu Issue (perlu izin tulis).
pub fn set_status(ctx: &mut Ctx<'_>, name: &str, status: &str) -> Result<()> {
    let row = store::get(ctx.store, Issue::DOCTYPE, name)?;
    permissions::check(ctx, Issue::DOCTYPE, Perm::Write, row.as_ref())?;
    let mut issue: Issue = document::get(ctx, name)?;
    issue.status = Some(status.to_string());
    document::save(ctx, &mut issue)
}

/// `set_multiple_status`.
pub fn set_multiple_status(ctx: &mut Ctx<'_>, names: &[&str], status: &str) -> Result<()> {
    for name in names {
        set_status(ctx, name, status)?;
    }
    Ok(())
}

/// Method Python yang digantikan [`auto_close_tickets`].
pub const AUTO_CLOSE_JOB: &str = "erpnext.support.doctype.issue.issue.auto_close_tickets";

/// `auto_close_tickets`: Issue berstatus Replied yang tidak berubah selama `close_issue_after_days` hari ditutup;
/// 0 mematikan fitur ini.
pub fn auto_close_tickets(ctx: &mut Ctx<'_>) -> Result<()> {
    let days = frappe_core::num::cint(
        &single::get_value(ctx, "Support Settings", "close_issue_after_days")?,
        0,
    );
    if days == 0 {
        return Ok(());
    }
    let limit = ctx.now() - Duration::days(days);
    for row in ctx
        .store
        .find(Issue::DOCTYPE, &[("status", Value::from("Replied"))])?
    {
        let modified = NaiveDateTime::parse_from_str(text(&row, "modified"), "%Y-%m-%d %H:%M:%S%.f").ok();
        if !modified.is_some_and(|m| m < limit) {
            continue;
        }
        let mut issue: Issue = document::get(ctx, text(&row, "name"))?;
        issue.status = Some("Closed".into());
        ctx.with_flags(
            |f| {
                f.ignore_permissions = true;
                f.ignore_mandatory = true;
            },
            |ctx| document::save(ctx, &mut issue),
        )?;
    }
    Ok(())
}

/// `Communication.on_update` (SUP-08-006): waktu respons pertama dihitung saat balasan pertama terkirim.
/// Communication belum ada di inti: event ini baru berjalan setelah DocType itu terdaftar.
pub fn set_first_response_time(ctx: &mut Ctx<'_>, _doctype: &str, communication: &mut Row) -> Result<()> {
    if text(communication, "reference_doctype") != Issue::DOCTYPE {
        return Ok(());
    }
    let name = text(communication, "reference_name").to_string();
    let Some(row) = get_row(ctx, Issue::DOCTYPE, &name)? else {
        return Ok(());
    };
    let sent = find(
        ctx,
        "Communication",
        &[
            ("reference_name", Value::from(name.as_str())),
            ("sent_or_received", Value::from("Sent")),
        ],
    )?;
    if sent.len() != 1 || text(&row, "service_level_agreement").is_empty() {
        return Ok(());
    }
    let issue: Issue = document::get(ctx, &name)?;
    let responded = issue.first_responded_on.unwrap_or_else(|| ctx.now());
    let time = calculate_first_response_time(ctx, &issue, responded)?;
    store::set_value(
        ctx.store,
        Issue::DOCTYPE,
        &name,
        &[("first_response_time", Value::from(time.to_string()))],
    )
}

/// `update_issue` (`Contact.on_trash`): Issue yang merujuk kontak yang dihapus dilepas dari kontak itu.
pub fn update_issue(ctx: &mut Ctx<'_>, _doctype: &str, contact: &mut Row) -> Result<()> {
    let name = text(contact, "name").to_string();
    for row in ctx
        .store
        .find(Issue::DOCTYPE, &[("contact", Value::from(name.as_str()))])?
    {
        store::set_value(
            ctx.store,
            Issue::DOCTYPE,
            text(&row, "name"),
            &[("contact", Value::from(""))],
        )?;
    }
    Ok(())
}
