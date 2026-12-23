//! Issue, Service Level Agreement, dan Warranty Claim. Port sebagian `test_issue.py`,
//! `test_service_level_agreement.py`, dan `test_warranty_claim.py`. Berjalan di memori dan PostgreSQL.

use std::cell::Cell;

use erp_support::sla::{self, Calendar};
use erp_support::*;
use frappe_core::doctypes::Contact;
use frappe_core::meta::chrono::{Duration, NaiveDate, NaiveDateTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{
    CORE_DOCTYPE_JSON, Controller, Ctx, Registry, Result, builtin, document, single, store, test_store, users,
};

thread_local! {
    static NOW: Cell<i64> = const { Cell::new(0) };
}

fn base() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 1, 5)
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .unwrap_or_default()
}

/// Jam palsu: Senin 5 Januari 2026 + detik di `NOW`.
fn clock() -> NaiveDateTime {
    base() + Duration::seconds(NOW.with(Cell::get))
}

fn set_time(day: i64, hour: i64, minute: i64) {
    NOW.with(|n| n.set(day * 86400 + hour * 3600 + minute * 60));
}

fn time(day: i64, hour: i64, minute: i64) -> NaiveDateTime {
    base() + Duration::seconds(day * 86400 + hour * 3600 + minute * 60)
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
    erp_support::register(&mut reg)?;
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

fn setup(ctx: &mut Ctx<'_>) -> Result<()> {
    ctx.flags.ignore_links = true;
    ctx.clock = clock;
    users::add_user(ctx, "Administrator", "Administrator", &[])
}

fn agreement(service_level: &str, extra: Value) -> Value {
    let workdays = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday"];
    let mut v = json!({
        "service_level": service_level,
        "enabled": 1,
        "apply_sla_for_resolution": 1,
        "holiday_list": "Libur",
        "document_type": "Issue",
        "support_and_resolution": workdays.iter()
            .map(|d| json!({"workday": d, "start_time": "10:00:00", "end_time": "18:00:00"}))
            .collect::<Vec<_>>(),
        "priorities": [
            {"priority": "Low", "response_time": 3600, "resolution_time": 14400, "default_priority": 1},
            {"priority": "High", "response_time": 1800, "resolution_time": 7200},
        ],
        "sla_fulfilled_on": [{"status": "Resolved"}, {"status": "Closed"}],
        "pause_sla_on": [{"status": "On Hold"}],
    });
    if let (Some(obj), Value::Object(more)) = (v.as_object_mut(), extra) {
        obj.extend(more);
    }
    v
}

fn track(ctx: &mut Ctx<'_>) -> Result<()> {
    single::set_value(
        ctx,
        "Support Settings",
        &[("track_service_level_agreement", json!(1))],
    )
}

fn set_status(ctx: &mut Ctx<'_>, name: &str, status: &str) -> Result<Issue> {
    issue::set_status(ctx, name, status)?;
    document::get(ctx, name)
}

#[test]
fn sla_validations() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    let e = message(insert::<ServiceLevelAgreement>(
        &mut ctx,
        agreement("24 Jam", json!({})),
    ));
    assert!(e.contains("is not enabled in Support Settings"), "{e}");
    track(&mut ctx)?;
    let e = message(insert::<ServiceLevelAgreement>(
        &mut ctx,
        agreement("X", json!({"document_type": "ToDo"})),
    ));
    assert!(e.contains("Please select a valid document type."), "{e}");
    let e = message(insert::<ServiceLevelAgreement>(
        &mut ctx,
        agreement(
            "X",
            json!({"priorities": [{"priority": "Low", "response_time": 3600, "resolution_time": 3600,
                "default_priority": 1}, {"priority": "Low", "response_time": 60, "resolution_time": 60}]}),
        ),
    ));
    assert!(e.contains("Priority Low has been repeated."), "{e}");
    let e = message(insert::<ServiceLevelAgreement>(
        &mut ctx,
        agreement(
            "X",
            json!({"priorities": [{"priority": "Low", "response_time": 60, "resolution_time": 60}]}),
        ),
    ));
    assert!(e.contains("Select a Default Priority."), "{e}");
    let e = message(insert::<ServiceLevelAgreement>(
        &mut ctx,
        agreement(
            "X",
            json!({"priorities": [{"priority": "Low", "response_time": 600, "resolution_time": 60,
                "default_priority": 1}]}),
        ),
    ));
    assert!(e.contains("can't be greater than Resolution Time."), "{e}");
    let e = message(insert::<ServiceLevelAgreement>(
        &mut ctx,
        agreement(
            "X",
            json!({"support_and_resolution": [{"workday": "Monday", "start_time": "18:00:00", "end_time": "10:00:00"}]}),
        ),
    ));
    assert!(
        e.contains("Start Time can't be greater than or equal to End Time for Monday."),
        "{e}"
    );
    let e = message(insert::<ServiceLevelAgreement>(
        &mut ctx,
        agreement(
            "X",
            json!({"support_and_resolution": [
                {"workday": "Monday", "start_time": "10:00:00", "end_time": "18:00:00"},
                {"workday": "Monday", "start_time": "10:00:00", "end_time": "12:00:00"}]}),
        ),
    ));
    assert!(e.contains("Workday Monday has been repeated."), "{e}");

    let sla: ServiceLevelAgreement = insert(
        &mut ctx,
        agreement("Bawaan", json!({"default_service_level_agreement": 1})),
    )?;
    assert_eq!(sla.default_priority.as_deref(), Some("Low"));
    let e = message(insert::<ServiceLevelAgreement>(
        &mut ctx,
        agreement("Bawaan 2", json!({"default_service_level_agreement": 1})),
    ));
    assert!(
        e.contains("Default Service Level Agreement for Issue already exists."),
        "{e}"
    );

    // check_agreement_status: perjanjian yang lewat tanggal akhirnya dinonaktifkan.
    let old: ServiceLevelAgreement = insert(&mut ctx, agreement("Lama", json!({"end_date": "2026-01-01"})))?;
    sla::check_agreement_status(&mut ctx)?;
    let row = store::get(ctx.store, "Service Level Agreement", &old.base.name)?.unwrap_or_default();
    assert_eq!(row.get("enabled").map(|v| frappe_core::num::cint(v, 0)), Some(0));
    Ok(())
}

#[test]
fn working_time_calendar() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    track(&mut ctx)?;
    // Senin 19 Januari libur.
    ctx.store.insert(
        "Holiday",
        serde_json::from_value(
            json!({"name": "libur-1", "parent": "Libur", "parenttype": "Holiday List",
            "parentfield": "holidays", "holiday_date": "2026-01-19", "is_half_day": 0, "idx": 1}),
        )?,
    )?;
    let sla: ServiceLevelAgreement = insert(&mut ctx, agreement("Kalender", json!({})))?;
    let calendar = Calendar::of(&mut ctx, &sla)?;
    // Sebelum jam kerja: mulai 10:00.
    assert_eq!(
        sla::add_working_seconds(time(0, 9, 0), 3600, &calendar),
        time(0, 11, 0)
    );
    // Melewati akhir pekan: Jumat 17:00 + 2 jam = Senin 11:00; Senin 19 Januari libur, jadi Selasa.
    assert_eq!(
        sla::add_working_seconds(time(4, 17, 0), 7200, &calendar),
        time(7, 11, 0)
    );
    assert_eq!(
        sla::add_working_seconds(time(11, 17, 0), 7200, &calendar),
        time(15, 11, 0)
    );
    assert_eq!(
        sla::get_working_seconds_between(time(4, 17, 0), time(7, 11, 0), &calendar),
        7200
    );

    // calculate_first_response_time lintas hari: 1 jam Jumat + 1 jam Senin.
    let issue = Issue {
        service_level_agreement: Some(sla.base.name.clone()),
        service_level_agreement_creation: Some(time(4, 17, 0)),
        ..Issue::default()
    };
    let frt = issue::calculate_first_response_time(&mut ctx, &issue, time(7, 11, 0))?;
    assert_eq!(frt, Decimal::from(7200));
    // Hari yang sama, keduanya di luar jam kerja: 1.
    let issue = Issue {
        service_level_agreement_creation: Some(time(0, 7, 0)),
        ..issue
    };
    assert_eq!(
        issue::calculate_first_response_time(&mut ctx, &issue, time(0, 8, 0))?,
        Decimal::ONE
    );
    Ok(())
}

#[test]
fn issue_sla_lifecycle() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    track(&mut ctx)?;
    set_time(0, 9, 0);
    let sla: ServiceLevelAgreement = insert(&mut ctx, agreement("24 Jam", json!({})))?;
    insert::<ServiceLevelAgreement>(
        &mut ctx,
        agreement("Bawaan", json!({"default_service_level_agreement": 1})),
    )?;

    let issue: Issue = insert(&mut ctx, json!({"subject": "Printer mati"}))?;
    assert_eq!(
        issue.service_level_agreement.as_deref(),
        Some(sla.base.name.as_str())
    );
    assert_eq!(issue.priority.as_deref(), Some("Low"));
    assert_eq!(issue.response_by, Some(time(0, 11, 0)));
    assert_eq!(issue.sla_resolution_by, Some(time(0, 14, 0)));
    assert_eq!(issue.agreement_status.as_deref(), Some("First Response Due"));
    assert_eq!(issue.raised_by.as_deref(), Some("Administrator"));
    assert!(issue.opening_time.is_some());

    // Ditahan pada 10:30: respons pertama tercatat.
    set_time(0, 10, 30);
    let held = set_status(&mut ctx, &issue.base.name, "On Hold")?;
    assert_eq!(held.first_responded_on, Some(time(0, 10, 30)));
    assert_eq!(held.first_response_time, Decimal::from(1800));
    assert_eq!(held.on_hold_since, Some(time(0, 10, 30)));
    assert_eq!(held.agreement_status.as_deref(), Some("Resolution Due"));
    assert_eq!(held.response_by, Some(time(0, 11, 0)));

    // Dibuka lagi pada 12:30: tenggat penyelesaian bergeser 2 jam kerja.
    set_time(0, 12, 30);
    let resumed = set_status(&mut ctx, &issue.base.name, "Open")?;
    assert_eq!(resumed.total_hold_time, Decimal::from(7200));
    assert_eq!(resumed.on_hold_since, None);
    assert_eq!(resumed.sla_resolution_by, Some(time(0, 16, 0)));
    assert_eq!(resumed.response_by, Some(time(0, 11, 0)));

    // Selesai pada 15:00, sebelum tenggat.
    set_time(0, 15, 0);
    let resolved = set_status(&mut ctx, &issue.base.name, "Resolved")?;
    assert_eq!(resolved.sla_resolution_date, Some(time(0, 15, 0)));
    assert_eq!(resolved.resolution_time, Decimal::from(21600));
    assert_eq!(resolved.user_resolution_time, Decimal::from(21600));
    assert_eq!(resolved.sla_resolution_by, Some(time(0, 16, 0)));
    assert_eq!(resolved.agreement_status.as_deref(), Some("Fulfilled"));
    // Tetap selesai: hasil SLA tidak berubah.
    set_time(1, 12, 0);
    let closed = set_status(&mut ctx, &issue.base.name, "Closed")?;
    assert_eq!(closed.agreement_status.as_deref(), Some("Fulfilled"));
    assert_eq!(closed.sla_resolution_date, Some(time(0, 15, 0)));

    // fail_overdue_agreements: respons pertama lewat tenggat.
    set_time(1, 9, 0);
    let late: Issue = insert(&mut ctx, json!({"subject": "Lambat", "priority": "High"}))?;
    assert_eq!(late.response_by, Some(time(1, 10, 30)));
    set_time(1, 11, 0);
    sla::fail_overdue_agreements(&mut ctx)?;
    let late: Issue = document::get(&mut ctx, &late.base.name)?;
    assert_eq!(late.agreement_status.as_deref(), Some("Failed"));
    Ok(())
}

#[test]
fn issue_without_sla_contacts_and_auto_close() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    set_time(0, 9, 0);
    // Customer ada di lapisan lebih tinggi, jadi tautan kontak ditulis langsung ke tabel.
    let contact: Contact = insert(
        &mut ctx,
        json!({"first_name": "Ana", "email_ids": [{"email_id": "ana@example.com", "is_primary": 1}]}),
    )?;
    ctx.store.insert(
        "Dynamic Link",
        serde_json::from_value(
            json!({"name": "dl-ana", "parent": contact.base.name, "parenttype": "Contact",
            "parentfield": "links", "idx": 1, "link_doctype": "Customer", "link_name": "Pelanggan A"}),
        )?,
    )?;
    let issue: Issue = insert(
        &mut ctx,
        json!({"subject": "Tagihan", "raised_by": "Ana <ana@example.com>"}),
    )?;
    assert_eq!(issue.contact.as_deref(), Some(contact.base.name.as_str()));
    assert_eq!(issue.customer.as_deref(), Some("Pelanggan A"));
    assert_eq!(issue.service_level_agreement, None);

    // Tanpa SLA: metrik penyelesaian tetap dicatat, dan dihapus saat dibuka lagi.
    set_time(0, 11, 0);
    let resolved = set_status(&mut ctx, &issue.base.name, "Resolved")?;
    assert_eq!(resolved.sla_resolution_date, Some(time(0, 11, 0)));
    assert_eq!(resolved.resolution_time, Decimal::from(7200));
    assert_eq!(resolved.first_responded_on, None);
    let reopened = set_status(&mut ctx, &issue.base.name, "Open")?;
    assert_eq!(reopened.sla_resolution_date, None);
    assert_eq!(reopened.resolution_time, Decimal::ZERO);

    // Contact.on_trash melepas Issue dari kontak.
    document::delete::<Contact>(&mut ctx, &contact.base.name)?;
    let after: Issue = document::get(&mut ctx, &issue.base.name)?;
    assert_eq!(after.contact.as_deref().unwrap_or(""), "");

    // auto_close_tickets: Replied yang tidak berubah 7 hari ditutup.
    single::set_value(
        &mut ctx,
        "Support Settings",
        &[("close_issue_after_days", json!(7))],
    )?;
    let replied = set_status(&mut ctx, &issue.base.name, "Replied")?;
    set_time(6, 9, 0);
    let fresh: Issue = insert(&mut ctx, json!({"subject": "Baru", "status": "Replied"}))?;
    set_time(8, 9, 0);
    issue::auto_close_tickets(&mut ctx)?;
    let old: Issue = document::get(&mut ctx, &replied.base.name)?;
    assert_eq!(old.status.as_deref(), Some("Closed"));
    let fresh: Issue = document::get(&mut ctx, &fresh.base.name)?;
    assert_eq!(fresh.status.as_deref(), Some("Replied"));
    Ok(())
}

#[test]
fn warranty_claim_rules() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    set_time(0, 9, 0);
    let claim = |extra: Value| {
        let mut v = json!({"customer": "Pelanggan A", "complaint": "Rusak", "company": "_Test Company",
            "complaint_date": "2026-01-05"});
        if let (Some(obj), Value::Object(more)) = (v.as_object_mut(), extra) {
            obj.extend(more);
        }
        v
    };
    let e = message(insert::<WarrantyClaim>(
        &mut ctx,
        claim(json!({"customer": null})),
    ));
    assert!(e.contains("Customer is required"), "{e}");
    let under: WarrantyClaim = insert(&mut ctx, claim(json!({"warranty_expiry_date": "2026-06-01"})))?;
    assert_eq!(under.warranty_amc_status.as_deref(), Some("Under Warranty"));
    let amc: WarrantyClaim = insert(
        &mut ctx,
        claim(json!({"warranty_expiry_date": "2025-06-01", "amc_expiry_date": "2025-12-01"})),
    )?;
    assert_eq!(amc.warranty_amc_status.as_deref(), Some("Out of AMC"));
    let out: WarrantyClaim = insert(&mut ctx, claim(json!({"warranty_expiry_date": "2025-06-01"})))?;
    assert_eq!(out.warranty_amc_status.as_deref(), Some("Out of Warranty"));

    // Tanggal penyelesaian saat ditutup, dan dihapus saat dibuka lagi.
    let mut doc: WarrantyClaim = document::get(&mut ctx, &under.base.name)?;
    doc.status = Some("Closed".into());
    doc.resolved_by = Some("Administrator".into());
    document::save(&mut ctx, &mut doc)?;
    assert_eq!(doc.resolution_date, Some(time(0, 9, 0)));
    doc.status = Some("Open".into());
    document::save(&mut ctx, &mut doc)?;
    assert_eq!(doc.resolution_date, None);
    assert_eq!(doc.resolved_by, None);
    Ok(())
}

/// DocType Communication tiruan: belum ada di inti.
const COMMUNICATION: &str = r#"{"name": "Communication", "module": "Core", "autoname": "hash", "fields": [
    {"fieldname": "reference_doctype", "fieldtype": "Data"},
    {"fieldname": "reference_name", "fieldtype": "Data"},
    {"fieldname": "sent_or_received", "fieldtype": "Data"}],
    "permissions": [{"role": "System Manager", "read": 1, "write": 1, "create": 1}]}"#;

/// SUP-08-006: balasan pertama yang terkirim mengisi waktu respons pertama.
#[test]
fn first_sent_reply_sets_response_time() -> Result<()> {
    let mut reg = registry()?;
    reg.load_json(&[COMMUNICATION])?;
    let _db = lock_db();
    let mut boxed = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *boxed, &reg, "Administrator");
    setup(&mut ctx)?;
    track(&mut ctx)?;
    insert::<ServiceLevelAgreement>(
        &mut ctx,
        agreement("Standar", json!({"default_service_level_agreement": 1})),
    )?;
    set_time(0, 10, 0);
    let ticket: Issue = insert(&mut ctx, json!({"subject": "Balasan"}))?;
    assert!(ticket.service_level_agreement.is_some());
    set_time(0, 11, 0);
    // DocType tiruan tidak punya controller: baris disisipkan langsung lalu event dipanggil.
    let reply = json!({"name": "balasan-1", "reference_doctype": "Issue", "reference_name": ticket.base.name,
        "sent_or_received": "Sent", "docstatus": 0, "idx": 0, "owner": "Administrator",
        "modified_by": "Administrator", "creation": "2026-01-05 11:00:00", "modified": "2026-01-05 11:00:00"});
    let mut reply = reply.as_object().cloned().unwrap_or_default();
    ctx.store.insert("Communication", reply.clone())?;
    issue::set_first_response_time(&mut ctx, "Communication", &mut reply)?;
    let ticket: Issue = document::get(&mut ctx, &ticket.base.name)?;
    assert!(ticket.first_response_time > Decimal::ZERO);
    Ok(())
}

/// DocType Customer tiruan: erp_party bukan dependensi Support.
const CUSTOMER: &str = r#"{"name": "Customer", "module": "Selling", "fields": [
    {"fieldname": "customer_name", "fieldtype": "Data"},
    {"fieldname": "territory", "fieldtype": "Data"},
    {"fieldname": "customer_group", "fieldtype": "Data"}]}"#;

/// `set_customer_details`: kontak utama pelanggan mengisi field kontak klaim garansi.
#[test]
fn warranty_claim_takes_customer_contact() -> Result<()> {
    let mut reg = registry()?;
    reg.load_json(&[CUSTOMER])?;
    let _db = lock_db();
    let mut boxed = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *boxed, &reg, "Administrator");
    setup(&mut ctx)?;
    let customer = json!({"name": "PT Uji", "customer_name": "PT Uji", "territory": "Indonesia",
        "docstatus": 0, "idx": 0, "owner": "Administrator", "modified_by": "Administrator",
        "creation": "2026-01-01 00:00:00", "modified": "2026-01-01 00:00:00"});
    ctx.store
        .insert("Customer", customer.as_object().cloned().unwrap_or_default())?;
    let contact: Contact = insert(
        &mut ctx,
        json!({"first_name": "Ani", "is_primary_contact": 1,
            "email_ids": [{"email_id": "ani@example.com", "is_primary": 1}],
            "links": [{"link_doctype": "Customer", "link_name": "PT Uji"}]}),
    )?;
    let claim: WarrantyClaim = insert(
        &mut ctx,
        json!({"customer": "PT Uji", "status": "Open", "complaint_date": "2026-01-05",
            "complaint": "Mati", "company": "_Test Company"}),
    )?;
    assert_eq!(claim.territory.as_deref(), Some("Indonesia"));
    assert_eq!(claim.contact_person, Some(contact.base.name));
    assert_eq!(claim.contact_email.as_deref(), Some("ani@example.com"));
    Ok(())
}
