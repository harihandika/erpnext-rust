//! Email Campaign (port `test_email_campaign.py` tanpa pengiriman email) serta event Event dan Contact.
//! Berjalan di memori dan PostgreSQL.

use std::cell::Cell;

use erp_crm::*;
use frappe_core::doctypes::{Contact, Event};
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{
    CORE_DOCTYPE_JSON, Controller, Ctx, Registry, Result, builtin, document, store, test_store, users,
};

thread_local! {
    static DAYS: Cell<i64> = const { Cell::new(0) };
}

/// Jam palsu: 5 Januari 2026 09:00 + `DAYS`.
fn clock() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 1, 5)
        .and_then(|d| d.and_hms_opt(9, 0, 0))
        .unwrap_or_default()
        + Duration::days(DAYS.with(Cell::get))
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

fn setup(ctx: &mut Ctx<'_>) -> Result<()> {
    ctx.flags.ignore_links = true;
    ctx.clock = clock;
    users::add_user(ctx, "Administrator", "Administrator", &[])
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

fn field(ctx: &mut Ctx<'_>, doctype: &str, name: &str, key: &str) -> Result<String> {
    Ok(store::get(ctx.store, doctype, name)?
        .and_then(|r| r.get(key).and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default())
}

#[test]
fn email_campaign_dates_and_status() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    let campaign: Campaign = insert(
        &mut ctx,
        json!({"campaign_name": "Promo", "campaign_schedules": [
            {"send_after_days": 1, "email_template": "Halo"},
            {"send_after_days": 5, "email_template": "Halo"}]}),
    )?;
    let empty: Campaign = insert(&mut ctx, json!({"campaign_name": "Kosong"}))?;
    let lead: Lead = insert(
        &mut ctx,
        json!({"lead_name": "Ana", "email_id": "ana@example.com"}),
    )?;
    let silent: Lead = insert(&mut ctx, json!({"lead_name": "Budi"}))?;
    let value = |campaign: &str, recipient: &str, start: &str| {
        json!({"campaign_name": campaign, "email_campaign_for": "Lead", "recipient": recipient,
            "start_date": start})
    };
    let name = campaign.base.name.clone();
    let e = message(insert::<EmailCampaign>(
        &mut ctx,
        value(&name, &lead.base.name, "2026-01-04"),
    ));
    assert!(e.contains("Start Date cannot be before the current date"), "{e}");
    let e = message(insert::<EmailCampaign>(
        &mut ctx,
        value(&empty.base.name, &lead.base.name, "2026-01-05"),
    ));
    assert!(e.contains("Please set up the Campaign Schedule"), "{e}");
    let e = message(insert::<EmailCampaign>(
        &mut ctx,
        value(&name, &silent.base.name, "2026-01-05"),
    ));
    assert!(e.contains("Please set an email id for the Lead Budi"), "{e}");

    let running: EmailCampaign = insert(&mut ctx, value(&name, &lead.base.name, "2026-01-05"))?;
    assert_eq!(running.end_date, NaiveDate::from_ymd_opt(2026, 1, 10));
    assert_eq!(running.status.as_deref(), Some("In Progress"));
    let e = message(insert::<EmailCampaign>(
        &mut ctx,
        value(&name, &lead.base.name, "2026-01-20"),
    ));
    assert!(e.contains("already exists for the Lead"), "{e}");

    let later: Lead = insert(
        &mut ctx,
        json!({"lead_name": "Citra", "email_id": "citra@example.com"}),
    )?;
    let scheduled: EmailCampaign = insert(&mut ctx, value(&name, &later.base.name, "2026-01-20"))?;
    assert_eq!(scheduled.status.as_deref(), Some("Scheduled"));

    DAYS.with(|d| d.set(6));
    email_campaign::set_email_campaign_status(&mut ctx)?;
    assert_eq!(
        field(&mut ctx, "Email Campaign", &running.base.name, "status")?,
        "Completed"
    );
    assert_eq!(
        field(&mut ctx, "Email Campaign", &scheduled.base.name, "status")?,
        "Scheduled"
    );
    Ok(())
}

#[test]
fn events_join_prospect_and_contacts_update_lead_phone() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    let lead: Lead = insert(&mut ctx, json!({"lead_name": "Dewi"}))?;
    let prospect: Prospect = insert(
        &mut ctx,
        json!({"company_name": "PT Dewi", "company": "_Test Company", "leads": [{"lead": lead.base.name}]}),
    )?;
    let event: Event = insert(
        &mut ctx,
        json!({"subject": "Temu", "starts_on": "2026-01-06 10:00:00", "event_type": "Private",
            "event_participants": [{"reference_doctype": "Lead", "reference_docname": lead.base.name}]}),
    )?;
    let event: Event = document::get(&mut ctx, &event.base.name)?;
    let participants: Vec<&str> = event
        .event_participants
        .iter()
        .filter_map(|p| p.reference_docname.as_deref())
        .collect();
    assert_eq!(
        participants,
        [lead.base.name.as_str(), prospect.base.name.as_str()]
    );

    let mut contact: Contact = insert(
        &mut ctx,
        json!({"first_name": "Dewi Kontak", "links": [{"link_doctype": "Lead", "link_name": lead.base.name}],
            "phone_nos": [{"phone": "0812", "is_primary_mobile_no": 1}]}),
    )?;
    assert_eq!(field(&mut ctx, "Lead", &lead.base.name, "mobile_no")?, "0812");
    contact.phone_nos.clear();
    document::save(&mut ctx, &mut contact)?;
    assert_eq!(field(&mut ctx, "Lead", &lead.base.name, "mobile_no")?, "");
    Ok(())
}
