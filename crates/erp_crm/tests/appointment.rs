//! Appointment: kapasitas agen, jadwal, Lead/Customer otomatis, Event kalender, portal, dan job kedaluwarsa.
//! Port sebagian `test_appointment.py`. Berjalan di memori dan PostgreSQL.

use std::cell::Cell;

use erp_crm::*;
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{
    CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, collab, document, single, store, test_store, users,
};

thread_local! {
    static MINUTES: Cell<i64> = const { Cell::new(0) };
}

/// Jam palsu: Senin 5 Januari 2026 08:00 + `MINUTES`.
fn clock() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 1, 5)
        .and_then(|d| d.and_hms_opt(8, 0, 0))
        .unwrap_or_default()
        + Duration::minutes(MINUTES.with(Cell::get))
}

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
    erp_crm::register(&mut reg)?;
    Ok(reg)
}

fn raw(ctx: &mut Ctx<'_>, doctype: &str, row: Value) -> Result<()> {
    ctx.store.insert(doctype, serde_json::from_value(row)?)
}

fn setup(ctx: &mut Ctx<'_>) -> Result<()> {
    ctx.flags.ignore_links = true;
    ctx.clock = clock;
    for user in ["Administrator", "a@example.com", "b@example.com"] {
        users::add_user(ctx, user, user, &[])?;
    }
    raw(
        ctx,
        "Holiday List",
        json!({"name": "Libur", "from_date": "2000-01-01", "to_date": "2999-12-31", "docstatus": 0}),
    )?;
    raw(
        ctx,
        "Holiday",
        json!({"name": "libur-1", "parent": "Libur", "parenttype": "Holiday List", "parentfield": "holidays",
            "holiday_date": "2026-01-12", "idx": 1}),
    )?;
    let mut settings: AppointmentBookingSettings = single::get_doc(ctx)?;
    settings.appointment_duration = 30;
    settings.enable_scheduling = true;
    settings.holiday_list = Some("Libur".into());
    settings.advance_booking_days = 14;
    settings.verification_link_expiry_duration = 30;
    settings.availability_of_slots = vec![serde_json::from_value(
        json!({"day_of_week": "Monday", "from_time": "10:00:00", "to_time": "12:00:00"}),
    )?];
    settings.agent_list = vec![
        serde_json::from_value(json!({"user": "a@example.com"}))?,
        serde_json::from_value(json!({"user": "b@example.com"}))?,
    ];
    document::save(ctx, &mut settings)
}

fn appointment(name: &str, time: &str, extra: Value) -> Result<Appointment> {
    let mut v = json!({"customer_name": name, "customer_email": format!("{name}@example.com"),
        "scheduled_time": time, "status": "Open"});
    if let (Some(obj), Value::Object(more)) = (v.as_object_mut(), extra) {
        obj.extend(more);
    }
    Ok(serde_json::from_value(v)?)
}

fn book(ctx: &mut Ctx<'_>, name: &str, time: &str, extra: Value) -> Result<Appointment> {
    let mut doc = appointment(name, time, extra)?;
    document::insert(ctx, &mut doc)?;
    Ok(doc)
}

fn message(result: Result<Appointment>) -> String {
    match result {
        Err(e) => e.to_string(),
        Ok(_) => String::from("tidak ada galat"),
    }
}

fn field(ctx: &mut Ctx<'_>, doctype: &str, name: &str, key: &str) -> Result<String> {
    Ok(store::get(ctx.store, doctype, name)?
        .and_then(|r| r.get(key).and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default())
}

#[test]
fn booking_assigns_agents_and_calendar() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;

    let first = book(&mut ctx, "satu", "2026-01-05 10:30:00", json!({}))?;
    assert_eq!(first.appointment_with.as_deref(), Some("Lead"));
    let lead = first.party.clone().unwrap_or_default();
    assert_eq!(field(&mut ctx, "Lead", &lead, "email_id")?, "satu@example.com");
    let event = first.calendar_event.clone().unwrap_or_default();
    assert_eq!(
        field(&mut ctx, "Event", &event, "subject")?,
        "Appointment with satu"
    );
    let first_agents = collab::assignees(&mut ctx, "Appointment", &first.base.name)?;
    assert_eq!(first_agents.len(), 1);

    let second = book(&mut ctx, "dua", "2026-01-05 10:30:00", json!({}))?;
    let second_agents = collab::assignees(&mut ctx, "Appointment", &second.base.name)?;
    assert_eq!(second_agents.len(), 1);
    assert_ne!(first_agents, second_agents);

    let e = message(book(&mut ctx, "tiga", "2026-01-05 10:30:00", json!({})));
    assert!(e.contains("Time slot is not available"), "{e}");

    let e = message(book(&mut ctx, "lampau", "2026-01-05 07:00:00", json!({})));
    assert!(e.contains("cannot be scheduled for a past time"), "{e}");
    let e = message(book(&mut ctx, "luar", "2026-01-05 12:00:00", json!({})));
    assert!(e.contains("within the available slot timings"), "{e}");
    let e = message(book(&mut ctx, "libur", "2026-01-12 10:00:00", json!({})));
    assert!(e.contains("on a holiday"), "{e}");
    let e = message(book(&mut ctx, "jauh", "2026-01-26 10:00:00", json!({})));
    assert!(e.contains("up to 14 day(s) in advance"), "{e}");
    let e = message(book(
        &mut ctx,
        "manual",
        "2026-01-05 11:00:00",
        json!({"status": "Unverified"}),
    ));
    assert!(e.contains("cannot have 'Unverified' status"), "{e}");
    let e = message(book(
        &mut ctx,
        "palsu",
        "2026-01-05 11:00:00",
        json!({"calendar_event": event}),
    ));
    assert!(e.contains("cannot be set by hand"), "{e}");

    // Menutup janji menutup Event dan tugasnya.
    let mut doc: Appointment = document::get(&mut ctx, &first.base.name)?;
    doc.status = Some("Closed".into());
    document::save(&mut ctx, &mut doc)?;
    assert_eq!(field(&mut ctx, "Event", &event, "status")?, "Closed");
    assert!(collab::assignees(&mut ctx, "Appointment", &first.base.name)?.is_empty());

    document::delete::<Appointment>(&mut ctx, &second.base.name)?;
    let second_event = second.calendar_event.clone().unwrap_or_default();
    assert!(store::get(ctx.store, "Event", &second_event)?.is_none());
    Ok(())
}

#[test]
fn customer_by_contact_and_portal_flow() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    raw(
        &mut ctx,
        "Contact Email",
        json!({"name": "ce-1", "parent": "C-1", "parenttype": "Contact", "parentfield": "email_ids",
            "email_id": "lama@example.com", "idx": 1}),
    )?;
    raw(
        &mut ctx,
        "Dynamic Link",
        json!({"name": "dl-1", "parent": "C-1", "parenttype": "Contact", "parentfield": "links",
            "link_doctype": "Customer", "link_name": "Pelanggan A", "idx": 1}),
    )?;
    let existing = book(&mut ctx, "lama", "2026-01-05 10:00:00", json!({}))?;
    assert_eq!(existing.appointment_with.as_deref(), Some("Customer"));
    assert_eq!(existing.party.as_deref(), Some("Pelanggan A"));

    let portal = book(
        &mut ctx,
        "portal",
        "2026-01-05 11:00:00",
        json!({"created_through_portal": 1}),
    )?;
    assert_eq!(portal.status.as_deref(), Some("Unverified"));
    assert_eq!(portal.calendar_event, None);
    let e = message({
        let mut doc: Appointment = document::get(&mut ctx, &portal.base.name)?;
        doc.status = Some("Open".into());
        document::save(&mut ctx, &mut doc).map(|()| doc)
    });
    assert!(e.contains("only be opened via email verification"), "{e}");
    let mut doc: Appointment = document::get(&mut ctx, &portal.base.name)?;
    doc.email_verified = true;
    doc.status = Some("Open".into());
    document::save(&mut ctx, &mut doc)?;
    let verified: Appointment = document::get(&mut ctx, &portal.base.name)?;
    assert!(verified.calendar_event.is_some());
    assert_eq!(verified.appointment_with.as_deref(), Some("Lead"));
    assert!(verified.party.is_some());

    // Janji portal yang tidak diverifikasi ditutup setelah tautannya kedaluwarsa.
    let stale = book(
        &mut ctx,
        "basi",
        "2026-01-05 11:30:00",
        json!({"created_through_portal": 1}),
    )?;
    appointment::handle_expired_unverified_appointments(&mut ctx)?;
    assert_eq!(
        field(&mut ctx, "Appointment", &stale.base.name, "status")?,
        "Unverified"
    );
    MINUTES.with(|m| m.set(31));
    appointment::handle_expired_unverified_appointments(&mut ctx)?;
    assert_eq!(
        field(&mut ctx, "Appointment", &stale.base.name, "status")?,
        "Closed"
    );
    Ok(())
}
