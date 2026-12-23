//! Appointment (CRM-02-001) dan job `handle_expired_unverified_appointments` (CRM-08-001), port
//! `crm/doctype/appointment/appointment.py`: validasi jadwal dan kapasitas, Lead/Customer otomatis, pembagian
//! agen, Event kalender, serta penutupan janji portal yang tidak diverifikasi.
//!
//! Belum: email konfirmasi dan token verifikasi portal (`/book_appointment/verify`).

use frappe_core::collab::{self, Assignment};
use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::{Datelike, Duration, NaiveDateTime, NaiveTime, Timelike};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::permissions::Perm;
use frappe_core::store;
use frappe_core::{Ctx, Result, doctypes::Event};

use crate::util::{can, find, get_row, s, text, throw};
use crate::{Appointment, AppointmentBookingSettings, Lead};

/// Method Python yang digantikan [`handle_expired_unverified_appointments`].
pub const EXPIRE_JOB: &str =
    "erpnext.crm.doctype.appointment.appointment.handle_expired_unverified_appointments";

const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

fn settings(ctx: &mut Ctx<'_>) -> Result<AppointmentBookingSettings> {
    document::get(ctx, AppointmentBookingSettings::DOCTYPE)
}

impl Controller for Appointment {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !matches!(s(&self.appointment_with), "" | "Customer" | "Lead") {
            return throw("Appointment With must be a Customer or a Lead");
        }
        self.validate_calendar_event(ctx)?;
        self.validate_status_update(ctx)?;
        let time_changed = document::has_value_changed(ctx, self, "scheduled_time")?;
        if time_changed {
            self.validate_schedule(ctx)?;
        }
        if time_changed || (s(&self.status) == "Open" && document::has_value_changed(ctx, self, "status")?) {
            self.validate_available_time_slot(ctx)?;
        }
        Ok(())
    }

    fn before_insert(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.created_through_portal {
            self.status = Some("Unverified".into());
            return Ok(());
        }
        self.link_customer_lead(ctx)
    }

    fn after_insert(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !self.created_through_portal && !s(&self.party).is_empty() {
            self.auto_assign(ctx)?;
            self.create_calendar_event(ctx)?;
        }
        Ok(())
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let status_changed = document::has_value_changed(ctx, self, "status")?;
        self.link_auto_assign_and_create_calendar_event(ctx)?;
        if status_changed {
            self.update_event_and_assignments_status(ctx)?;
        }
        Ok(())
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(event) = self.calendar_event.take() else {
            return Ok(());
        };
        store::set_value(
            ctx.store,
            Self::DOCTYPE,
            &self.base.name,
            &[("calendar_event", Value::Null)],
        )?;
        if store::get(ctx.store, Event::DOCTYPE, &event)?.is_some() {
            ctx.with_flags(
                |f| f.ignore_permissions = true,
                |ctx| document::force_delete::<Event>(ctx, &event),
            )?;
        }
        Ok(())
    }
}

impl Appointment {
    fn validate_calendar_event(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let linked = document::previous::<Self>(ctx, self)?.and_then(|p| p.calendar_event);
        if !s(&self.calendar_event).is_empty() && self.calendar_event != linked {
            return throw("Calendar Event is set by the appointment and cannot be set by hand.");
        }
        Ok(())
    }

    fn validate_status_update(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !document::has_value_changed(ctx, self, "status")? {
            return Ok(());
        }
        let status = s(&self.status);
        if !self.created_through_portal {
            if status == "Unverified" {
                return throw("Appointments created manually cannot have 'Unverified' status.");
            }
            return Ok(());
        }
        if status == "Unverified" && self.email_verified {
            return throw("A verified appointment cannot be moved back to 'Unverified' status.");
        }
        if status == "Open" && !self.email_verified {
            return throw(
                "An appointment booked through the portal can only be opened via email verification.",
            );
        }
        Ok(())
    }

    fn validate_schedule(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(scheduled) = self.scheduled_time else {
            return Ok(());
        };
        if scheduled < ctx.now() {
            return throw("Appointment cannot be scheduled for a past time.");
        }
        let settings = settings(ctx)?;
        if !settings.enable_scheduling {
            return Ok(());
        }
        let advance = settings.advance_booking_days;
        if advance != 0 && (scheduled.date() - ctx.now().date()).num_days() > advance {
            return throw(format!(
                "Appointment can only be scheduled up to {advance} day(s) in advance."
            ));
        }
        let holiday_list = s(&settings.holiday_list);
        if holiday_list.is_empty() {
            return throw("Please add a valid Holiday List on Appointment Booking Settings.");
        }
        let day = scheduled.date().format("%Y-%m-%d").to_string();
        let holiday = find(
            ctx,
            "Holiday",
            &[
                ("parent", Value::from(holiday_list)),
                ("holiday_date", Value::from(day)),
            ],
        )?;
        if !holiday.is_empty() {
            return throw("Appointment cannot be scheduled on a holiday.");
        }
        self.validate_slot_timing(&settings, scheduled)
    }

    fn validate_slot_timing(
        &self,
        settings: &AppointmentBookingSettings,
        scheduled: NaiveDateTime,
    ) -> Result<()> {
        if settings.availability_of_slots.is_empty() {
            return throw("No availability of slots are found. Please add on Appointment Booking Settings.");
        }
        let seconds = |t: NaiveTime| i64::from(t.num_seconds_from_midnight());
        let weekday = WEEKDAYS[scheduled.date().weekday().num_days_from_monday() as usize];
        let start = seconds(scheduled.time());
        let duration = settings.appointment_duration * 60;
        let offsets: Vec<i64> = settings
            .availability_of_slots
            .iter()
            .filter(|slot| s(&slot.day_of_week) == weekday)
            .filter_map(|slot| Some((seconds(slot.from_time?), seconds(slot.to_time?))))
            .filter(|(from, to)| *from <= start && start + duration <= *to)
            .map(|(from, _)| start - from)
            .collect();
        if offsets.is_empty() {
            return throw("Appointment must be scheduled within the available slot timings.");
        }
        // Janji dari portal harus mulai di awal slot yang ditawarkan.
        if self.created_through_portal && duration != 0 && offsets.iter().all(|o| o % duration != 0) {
            return throw("Appointment must start at the beginning of an available slot.");
        }
        Ok(())
    }

    fn validate_available_time_slot(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let settings = settings(ctx)?;
        let agents = settings.number_of_agents;
        let Some(scheduled) = self.scheduled_time else {
            return Ok(());
        };
        if agents == 0 {
            return Ok(());
        }
        let booked = overlapping(ctx, scheduled, settings.appointment_duration, &self.base.name)?
            .into_iter()
            .filter(|(_, status)| status != "Closed" && status != "Unverified")
            .count();
        if booked as i64 >= agents {
            return throw("Time slot is not available");
        }
        Ok(())
    }

    fn link_customer_lead(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if s(&self.party).is_empty() {
            let customer = self.find_party_by_email(ctx, "Customer")?;
            match customer {
                Some(customer) => {
                    self.appointment_with = Some("Customer".into());
                    self.party = Some(customer);
                }
                None => {
                    self.appointment_with = Some("Lead".into());
                    self.party = self.find_party_by_email(ctx, "Lead")?;
                }
            }
        }
        self.create_lead_and_link(ctx)
    }

    fn find_party_by_email(&self, ctx: &mut Ctx<'_>, doctype: &str) -> Result<Option<String>> {
        let email = s(&self.customer_email);
        if email.is_empty() {
            return Ok(None);
        }
        if let Some(row) = find(ctx, doctype, &[("email_id", Value::from(email))])?.first() {
            return Ok(Some(text(row, "name").to_string()));
        }
        for contact in find(
            ctx,
            "Contact Email",
            &[
                ("email_id", Value::from(email)),
                ("parenttype", Value::from("Contact")),
            ],
        )? {
            let links = find(
                ctx,
                "Dynamic Link",
                &[
                    ("parenttype", Value::from("Contact")),
                    ("parent", Value::from(text(&contact, "parent"))),
                    ("link_doctype", Value::from(doctype)),
                ],
            )?;
            if let Some(link) = links.first() {
                return Ok(Some(text(link, "link_name").to_string()));
            }
        }
        Ok(None)
    }

    fn create_lead_and_link(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !s(&self.party).is_empty() {
            return Ok(());
        }
        let mut doc = json!({
            "lead_name": self.customer_name,
            "email_id": self.customer_email,
            "phone": self.customer_phone_number,
        });
        let details = s(&self.customer_details);
        if !details.is_empty() {
            let note = details
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            doc["notes"] = json!([{"note": note, "added_by": ctx.user, "added_on": ctx.now().to_string()}]);
        }
        let mut lead: Lead = serde_json::from_value(doc)?;
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| document::insert(ctx, &mut lead),
        )?;
        self.party = Some(lead.base.name.clone());
        Ok(())
    }

    fn assigned_agents(&self, ctx: &mut Ctx<'_>) -> Result<Vec<String>> {
        collab::assignees(ctx, Self::DOCTYPE, &self.base.name)
    }

    fn auto_assign(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !self.assigned_agents(ctx)?.is_empty() {
            return Ok(());
        }
        let Some(scheduled) = self.scheduled_time else {
            return Ok(());
        };
        let busy = busy_agents(ctx, scheduled, &self.base.name)?;
        if let Some(agent) = self.free_agent(ctx, &busy)? {
            self.assign_agent(ctx, &agent)?;
        }
        Ok(())
    }

    /// Penangan Opportunity terbaru pihak ini, kalau tidak agen dengan beban paling ringan, asal tidak sibuk.
    fn free_agent(&self, ctx: &mut Ctx<'_>, busy: &[String]) -> Result<Option<String>> {
        if let Some(agent) = self.assignee_from_latest_opportunity(ctx)? {
            if !busy.contains(&agent) {
                return Ok(Some(agent));
            }
        }
        let date = self.scheduled_time.unwrap_or_else(|| ctx.now()).date();
        let agents = agents_by_workload(ctx, date)?;
        Ok(agents.into_iter().find(|a| !busy.contains(a)))
    }

    fn assignee_from_latest_opportunity(&self, ctx: &mut Ctx<'_>) -> Result<Option<String>> {
        let party = s(&self.party);
        if get_row(ctx, "Lead", party)?.is_none() {
            return Ok(None);
        }
        let mut rows = find(ctx, "Opportunity", &[("party_name", Value::from(party))])?;
        rows.sort_by(|a, b| text(b, "creation").cmp(text(a, "creation")));
        let Some(latest) = rows.first() else {
            return Ok(None);
        };
        let name = text(latest, "name").to_string();
        if !can(ctx, "Opportunity", Perm::Read, &name)? {
            return Ok(None);
        }
        Ok(collab::assignees(ctx, "Opportunity", &name)?.into_iter().next())
    }

    fn assign_agent(&self, ctx: &mut Ctx<'_>, agent: &str) -> Result<()> {
        let name = self.base.name.clone();
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| collab::assign(ctx, Self::DOCTYPE, &name, &[agent], &Assignment::default()),
        )?;
        Ok(())
    }

    fn create_calendar_event(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !s(&self.calendar_event).is_empty() {
            return Ok(());
        }
        let mut participants =
            vec![json!({"reference_doctype": self.appointment_with, "reference_docname": self.party})];
        for agent in self.assigned_agents(ctx)? {
            if let Some(employee) = find(ctx, "Employee", &[("user_id", Value::from(agent))])?.first() {
                participants.push(
                    json!({"reference_doctype": "Employee", "reference_docname": text(employee, "name")}),
                );
            }
        }
        let reminders = settings(ctx)?.email_reminders;
        let mut event: Event = serde_json::from_value(json!({
            "subject": format!("Appointment with {}", s(&self.customer_name)),
            "starts_on": self.scheduled_time.map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string()),
            "status": "Open",
            "event_type": "Public",
            "send_reminder": i64::from(reminders),
            "event_participants": participants,
        }))?;
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| document::insert(ctx, &mut event),
        )?;
        self.calendar_event = Some(event.base.name.clone());
        store::set_value(
            ctx.store,
            Self::DOCTYPE,
            &self.base.name,
            &[
                ("calendar_event", Value::from(event.base.name.as_str())),
                ("appointment_with", json!(self.appointment_with)),
                ("party", json!(self.party)),
            ],
        )
    }

    fn link_auto_assign_and_create_calendar_event(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.created_through_portal && !self.email_verified {
            return Ok(());
        }
        if s(&self.calendar_event).is_empty() {
            self.link_customer_lead(ctx)?;
            self.auto_assign(ctx)?;
            self.create_calendar_event(ctx)?;
        }
        if !document::has_value_changed(ctx, self, "scheduled_time")? {
            return Ok(());
        }
        self.sync_calendar_event(ctx)?;
        self.reassign_if_agent_busy(ctx)
    }

    fn sync_calendar_event(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let name = s(&self.calendar_event);
        if name.is_empty() || store::get(ctx.store, Event::DOCTYPE, name)?.is_none() {
            return Ok(());
        }
        let mut event: Event = document::get(ctx, name)?;
        event.starts_on = self.scheduled_time;
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| document::save(ctx, &mut event),
        )
    }

    /// Saat jadwal berubah, pindahkan janji ke agen kosong bila agennya sibuk pada waktu baru.
    fn reassign_if_agent_busy(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let current = self.assigned_agents(ctx)?;
        let (false, Some(scheduled)) = (current.is_empty(), self.scheduled_time) else {
            return Ok(());
        };
        let busy = busy_agents(ctx, scheduled, &self.base.name)?;
        if !current.iter().any(|a| busy.contains(a)) {
            return Ok(());
        }
        if let Some(agent) = self.free_agent(ctx, &busy)? {
            let name = self.base.name.clone();
            for user in &current {
                ctx.with_flags(
                    |f| f.ignore_permissions = true,
                    |ctx| collab::set_assignment_status(ctx, Self::DOCTYPE, &name, user, "Cancelled"),
                )?;
            }
            self.assign_agent(ctx, &agent)?;
        }
        Ok(())
    }

    /// Menutup atau membuka lagi Event kalender dan tugas bersama janji.
    fn update_event_and_assignments_status(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if s(&self.status) == "Unverified" {
            return Ok(());
        }
        let (old, new) = if s(&self.status) == "Closed" {
            ("Open", "Closed")
        } else {
            ("Closed", "Open")
        };
        let event = s(&self.calendar_event);
        if !event.is_empty() && store::get(ctx.store, Event::DOCTYPE, event)?.is_some() {
            store::set_value(ctx.store, Event::DOCTYPE, event, &[("status", Value::from(new))])?;
        }
        let todos = find(
            ctx,
            "ToDo",
            &[
                ("reference_type", Value::from(Self::DOCTYPE)),
                ("reference_name", Value::from(self.base.name.as_str())),
                ("status", Value::from(old)),
            ],
        )?;
        for todo in todos {
            store::set_value(
                ctx.store,
                "ToDo",
                text(&todo, "name"),
                &[("status", Value::from(new))],
            )?;
        }
        Ok(())
    }
}

fn scheduled_of(raw: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(raw.get(..19).unwrap_or(raw), "%Y-%m-%d %H:%M:%S").ok()
}

/// (nama, status) janji lain yang jendela waktunya beririsan dengan `scheduled`.
fn overlapping(
    ctx: &mut Ctx<'_>,
    scheduled: NaiveDateTime,
    duration_minutes: i64,
    exclude: &str,
) -> Result<Vec<(String, String)>> {
    let window = Duration::minutes(duration_minutes);
    Ok(find(ctx, Appointment::DOCTYPE, &[])?
        .iter()
        .filter(|r| text(r, "name") != exclude)
        .filter(|r| {
            scheduled_of(text(r, "scheduled_time"))
                .is_some_and(|t| t > scheduled - window && t < scheduled + window)
        })
        .map(|r| (text(r, "name").to_string(), text(r, "status").to_string()))
        .collect())
}

/// Agen yang sudah memegang janji belum `Closed` pada waktu yang beririsan.
fn busy_agents(ctx: &mut Ctx<'_>, scheduled: NaiveDateTime, exclude: &str) -> Result<Vec<String>> {
    let duration = settings(ctx)?.appointment_duration;
    let mut busy = Vec::new();
    for (name, status) in overlapping(ctx, scheduled, duration, exclude)? {
        if status != "Closed" {
            busy.extend(collab::assignees(ctx, Appointment::DOCTYPE, &name)?);
        }
    }
    Ok(busy)
}

/// Agen dari yang bebannya paling ringan pada tanggal itu (`_get_agents_sorted_by_asc_workload`).
fn agents_by_workload(ctx: &mut Ctx<'_>, date: frappe_core::meta::chrono::NaiveDate) -> Result<Vec<String>> {
    let mut workload: Vec<(String, i64)> = Vec::new();
    for agent in settings(ctx)?.agent_list {
        // Tabel anak milik inti (Assignment Rule User), jadi berupa JSON.
        let user = agent
            .get("user")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        match workload.iter_mut().find(|(u, _)| *u == user) {
            Some((_, n)) => *n += 1,
            None => workload.push((user, 1)),
        }
    }
    for row in find(ctx, Appointment::DOCTYPE, &[])? {
        if scheduled_of(text(&row, "scheduled_time")).map(|t| t.date()) != Some(date) {
            continue;
        }
        let first = collab::assignees(ctx, Appointment::DOCTYPE, text(&row, "name"))?
            .into_iter()
            .next();
        if let Some((_, n)) = workload.iter_mut().find(|(u, _)| Some(u) == first.as_ref()) {
            *n += 1;
        }
    }
    // `reversed(Counter.most_common())`.
    workload.sort_by_key(|w| std::cmp::Reverse(w.1));
    Ok(workload.into_iter().rev().map(|(user, _)| user).collect())
}

/// Job `hourly_maintenance`: tutup atau hapus janji `Unverified` yang tautan verifikasinya kedaluwarsa.
pub fn handle_expired_unverified_appointments(ctx: &mut Ctx<'_>) -> Result<()> {
    let settings = settings(ctx)?;
    let expiry = settings.verification_link_expiry_duration;
    if expiry == 0 {
        return Ok(());
    }
    let cutoff = ctx.now() - Duration::minutes(expiry);
    let delete = s(&settings.action_for_expired_unverified_appointments) == "Delete Permanently";
    for row in find(
        ctx,
        Appointment::DOCTYPE,
        &[("status", Value::from("Unverified"))],
    )? {
        if scheduled_of(text(&row, "creation")).is_none_or(|t| t >= cutoff) {
            continue;
        }
        let name = text(&row, "name").to_string();
        if delete {
            ctx.with_flags(
                |f| f.ignore_permissions = true,
                |ctx| document::delete::<Appointment>(ctx, &name),
            )?;
        } else {
            store::set_value(
                ctx.store,
                Appointment::DOCTYPE,
                &name,
                &[("status", Value::from("Closed"))],
            )?;
        }
    }
    Ok(())
}
