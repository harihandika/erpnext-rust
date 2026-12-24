//! Maintenance Schedule dan Maintenance Visit. Port sebagian `test_maintenance_schedule.py` dan
//! `test_maintenance_visit.py`. Berjalan di memori dan PostgreSQL.

use erp_maintenance::schedule::make_maintenance_visit;
use erp_maintenance::visit::make_visit_from_warranty_claim;
use erp_maintenance::*;
use erp_support::WarrantyClaim;
use frappe_core::meta::chrono::{NaiveDate, NaiveDateTime};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{
    CORE_DOCTYPE_JSON, Controller, Ctx, Registry, Result, builtin, document, store, test_store, users,
};

fn clock() -> NaiveDateTime {
    day(1, 12).and_hms_opt(9, 0, 0).unwrap_or_default()
}

fn day(month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, month, day).unwrap_or_default()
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
    erp_stock_core::register(&mut reg)?;
    erp_support::register(&mut reg)?;
    erp_maintenance::register(&mut reg)?;
    Ok(reg)
}

fn insert<T: Controller>(ctx: &mut Ctx<'_>, v: Value) -> Result<T> {
    let mut d: T = serde_json::from_value(v)?;
    document::insert(ctx, &mut d)?;
    Ok(d)
}

fn raw(ctx: &mut Ctx<'_>, doctype: &str, row: Value) -> Result<()> {
    ctx.store.insert(doctype, serde_json::from_value(row)?)
}

fn field(ctx: &mut Ctx<'_>, doctype: &str, name: &str, key: &str) -> Result<String> {
    Ok(store::get(ctx.store, doctype, name)?
        .and_then(|r| r.get(key).and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default())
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
    users::add_user(ctx, "Administrator", "Administrator", &[])?;
    raw(
        ctx,
        "Company",
        json!({"name": "PT Uji", "company_name": "PT Uji", "default_holiday_list": "Libur"}),
    )?;
    raw(
        ctx,
        "Sales Person",
        json!({"name": "Teknisi", "employee": "EMP-1"}),
    )?;
    raw(
        ctx,
        "Employee",
        json!({"name": "EMP-1", "user_id": "teknisi@example.com", "company": "PT Uji"}),
    )
}

fn holiday(ctx: &mut Ctx<'_>, date: &str) -> Result<()> {
    raw(
        ctx,
        "Holiday",
        json!({"name": format!("libur-{date}"), "parent": "Libur", "parenttype": "Holiday List",
            "parentfield": "holidays", "holiday_date": date, "idx": 1}),
    )
}

fn serial(ctx: &mut Ctx<'_>, name: &str, warehouse: Value) -> Result<()> {
    raw(
        ctx,
        "Serial No",
        json!({"name": name, "serial_no": name, "item_code": "Barang", "warehouse": warehouse}),
    )
}

/// Jadwal mingguan 4 kunjungan mulai Senin 5 Januari 2026; `item` menimpa field baris item.
fn schedule(item: Value) -> Value {
    let mut row = json!({"item_code": "Barang", "item_name": "Barang", "start_date": "2026-01-05",
        "periodicity": "Weekly", "no_of_visits": 4, "sales_person": "Teknisi"});
    if let (Some(obj), Value::Object(more)) = (row.as_object_mut(), item) {
        obj.extend(more);
    }
    json!({"customer": "Pelanggan A", "company": "PT Uji", "transaction_date": "2026-01-05", "items": [row]})
}

fn dates(doc: &MaintenanceSchedule) -> Vec<NaiveDate> {
    doc.schedules.iter().filter_map(|r| r.scheduled_date).collect()
}

fn submit_schedule(ctx: &mut Ctx<'_>, item: Value) -> Result<MaintenanceSchedule> {
    let mut doc: MaintenanceSchedule = insert(ctx, schedule(item))?;
    document::submit(ctx, &mut doc)?;
    Ok(doc)
}

fn events(ctx: &mut Ctx<'_>, name: &str) -> Result<usize> {
    Ok(ctx
        .store
        .find("Event Participants", &[("reference_docname", Value::from(name))])?
        .len())
}

#[test]
fn schedule_generation_and_validations() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    holiday(&mut ctx, "2026-01-19")?;

    let mut doc: MaintenanceSchedule = insert(&mut ctx, schedule(json!({})))?;
    assert_eq!(doc.items[0].end_date, Some(day(2, 2)));
    // 19 Januari libur, maju ke hari sebelumnya.
    assert_eq!(dates(&doc), vec![day(1, 12), day(1, 18), day(1, 26), day(2, 2)]);
    assert_eq!(
        doc.schedules[0].item_reference.as_deref(),
        Some(doc.items[0].base.name.as_str())
    );
    assert_eq!(
        field(&mut ctx, "Maintenance Schedule", &doc.base.name, "status")?,
        "Draft"
    );

    // Perubahan baris item menyusun ulang jadwal.
    doc.items[0].no_of_visits = 2;
    doc.items[0].end_date = None;
    document::save(&mut ctx, &mut doc)?;
    assert_eq!(doc.items[0].end_date, Some(day(1, 19)));
    assert_eq!(dates(&doc), vec![day(1, 12), day(1, 18)]);

    assert_eq!(doc.get_pending_data("items", None, None)?, "\nBarang");
    assert_eq!(
        doc.get_pending_data("date", None, Some("Barang"))?,
        "\n12-01-2026\n18-01-2026"
    );
    assert_eq!(
        doc.get_pending_data("id", Some("18-01-2026"), Some("Barang"))?,
        doc.schedules[1].base.name
    );

    let e = message(insert::<MaintenanceSchedule>(
        &mut ctx,
        schedule(json!({"end_date": "2026-12-31"})),
    ));
    assert!(e.contains("visits need an End Date of 02-02-2026"), "{e}");
    let e = message(insert::<MaintenanceSchedule>(
        &mut ctx,
        schedule(json!({"periodicity": "Random", "end_date": "2026-01-09", "no_of_visits": 10})),
    ));
    assert!(e.contains("can not be more than the 4 days"), "{e}");
    let e = message(insert::<MaintenanceSchedule>(
        &mut ctx,
        schedule(json!({"periodicity": "Random", "end_date": "2026-01-05", "no_of_visits": 1})),
    ));
    assert!(e.contains("Start date should be less than end date"), "{e}");
    for d in ["2026-03-02", "2026-03-03", "2026-03-04", "2026-03-05"] {
        holiday(&mut ctx, d)?;
    }
    let e = message(insert::<MaintenanceSchedule>(
        &mut ctx,
        schedule(
            json!({"periodicity": "Random", "start_date": "2026-03-02", "end_date": "2026-03-05",
            "no_of_visits": 1}),
        ),
    ));
    assert!(e.contains("is a holiday for Sales Person Teknisi"), "{e}");
    Ok(())
}

#[test]
fn submit_serials_events_and_sales_order() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    serial(&mut ctx, "SN-1", Value::Null)?;
    serial(&mut ctx, "SN-2", json!("Gudang"))?;

    let mut first = submit_schedule(&mut ctx, json!({"serial_no": "SN-1", "sales_order": "SO-1"}))?;
    assert_eq!(first.status.as_deref(), Some("Submitted"));
    assert_eq!(first.schedules[0].serial_no.as_deref(), Some("SN-1"));
    assert_eq!(
        field(&mut ctx, "Serial No", "SN-1", "amc_expiry_date")?,
        "2026-02-02"
    );
    // Satu Event per baris jadwal, masing-masing dengan peserta jadwal.
    assert_eq!(events(&mut ctx, &first.base.name)?, 4);

    let e = message(insert::<MaintenanceSchedule>(
        &mut ctx,
        schedule(json!({"sales_order": "SO-1"})),
    ));
    assert!(e.contains("exists against SO-1"), "{e}");
    let e = message(submit_schedule(&mut ctx, json!({"serial_no": "SN-1"})));
    assert!(
        e.contains("is under maintenance contract until 2026-02-02"),
        "{e}"
    );
    let e = message(submit_schedule(&mut ctx, json!({"serial_no": "SN-2"})));
    assert!(e.contains("is still in stock in Warehouse"), "{e}");

    // Perpanjangan lalu dibatalkan: tanggal AMC kembali ke jadwal pertama.
    let mut renewal = submit_schedule(&mut ctx, json!({"serial_no": "SN-1", "start_date": "2026-02-03"}))?;
    assert_eq!(
        field(&mut ctx, "Serial No", "SN-1", "amc_expiry_date")?,
        "2026-03-03"
    );
    document::cancel(&mut ctx, &mut renewal)?;
    assert_eq!(
        field(&mut ctx, "Serial No", "SN-1", "amc_expiry_date")?,
        "2026-02-02"
    );

    document::cancel(&mut ctx, &mut first)?;
    assert_eq!(first.status.as_deref(), Some("Cancelled"));
    assert_eq!(field(&mut ctx, "Serial No", "SN-1", "amc_expiry_date")?, "");
    assert_eq!(events(&mut ctx, &first.base.name)?, 0);
    Ok(())
}

fn purpose(item: &str) -> Value {
    json!({"item_code": item, "service_person": "Teknisi", "work_done": "Diservis"})
}

#[test]
fn visits_update_schedule_rows() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    let ms = submit_schedule(&mut ctx, json!({}))?;
    let row = ms.schedules[0].base.name.clone();

    let mut visit = make_maintenance_visit(&mut ctx, &ms.base.name, None, Some(&row))?;
    assert_eq!(visit.maintenance_type.as_deref(), Some("Scheduled"));
    assert_eq!(visit.purposes.len(), 1);
    assert_eq!(visit.purposes[0].service_person.as_deref(), Some("Teknisi"));
    visit.completion_status = Some("Partially Completed".into());
    visit.purposes[0].work_done = Some("Diservis".into());
    document::insert(&mut ctx, &mut visit)?;
    document::submit(&mut ctx, &mut visit)?;
    let detail = "Maintenance Schedule Detail";
    assert_eq!(
        field(&mut ctx, detail, &row, "completion_status")?,
        "Partially Completed"
    );
    assert_eq!(field(&mut ctx, detail, &row, "actual_date")?, "2026-01-12");
    document::cancel(&mut ctx, &mut visit)?;
    assert_eq!(field(&mut ctx, detail, &row, "completion_status")?, "Pending");
    assert_eq!(field(&mut ctx, detail, &row, "actual_date")?, "");

    let base = json!({"customer": "Pelanggan A", "company": "PT Uji", "maintenance_schedule": ms.base.name,
        "maintenance_schedule_detail": row, "completion_status": "Fully Completed", "mntc_date": "2026-01-12",
        "purposes": [purpose("Barang")]});
    let with = |key: &str, value: Value| {
        let mut v = base.clone();
        if let Some(obj) = v.as_object_mut() {
            obj.insert(key.into(), value);
        }
        v
    };
    let e = message(insert::<MaintenanceVisit>(
        &mut ctx,
        with("customer", json!("Lain")),
    ));
    assert!(e.contains("does not match the customer"), "{e}");
    let e = message(insert::<MaintenanceVisit>(
        &mut ctx,
        with("purposes", json!([purpose("Lain")])),
    ));
    assert!(e.contains("does not match the item of its schedule row"), "{e}");
    let e = message(insert::<MaintenanceVisit>(
        &mut ctx,
        with("mntc_date", json!("2026-05-01")),
    ));
    assert!(
        e.contains("Date must be between 05-01-2026 and 02-02-2026"),
        "{e}"
    );
    let e = message(insert::<MaintenanceVisit>(&mut ctx, with("purposes", json!([]))));
    assert!(e.contains("Add Items in the Purpose Table"), "{e}");
    serial(&mut ctx, "SN-9", json!("Gudang"))?;
    let mut in_stock = purpose("Barang");
    if let Some(obj) = in_stock.as_object_mut() {
        obj.insert("serial_no".into(), json!("SN-9"));
    }
    let e = message(insert::<MaintenanceVisit>(
        &mut ctx,
        with("purposes", json!([in_stock])),
    ));
    assert!(e.contains("is still in stock in Warehouse"), "{e}");
    Ok(())
}

#[test]
fn visits_update_warranty_claim() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    setup(&mut ctx)?;
    let claim: WarrantyClaim = insert(
        &mut ctx,
        json!({"customer": "Pelanggan A", "company": "PT Uji", "complaint": "Rusak", "item_code": "Barang",
            "complaint_date": "2026-01-05"}),
    )?;
    let name = claim.base.name.clone();

    let draft = make_visit_from_warranty_claim(&mut ctx, &name)?.unwrap_or_default();
    assert_eq!(draft.customer.as_deref(), Some("Pelanggan A"));
    assert_eq!(draft.purposes[0].prevdoc_docname.as_deref(), Some(name.as_str()));

    let visit = |date: &str, status: &str| {
        let mut p = purpose("Barang");
        if let Some(obj) = p.as_object_mut() {
            obj.insert("prevdoc_doctype".into(), json!("Warranty Claim"));
            obj.insert("prevdoc_docname".into(), json!(name));
        }
        json!({"customer": "Pelanggan A", "company": "PT Uji", "completion_status": status,
            "mntc_date": date, "purposes": [p]})
    };
    let claim_status = |ctx: &mut Ctx<'_>| field(ctx, "Warranty Claim", &name, "status");

    let mut partial: MaintenanceVisit = insert(&mut ctx, visit("2026-01-10", "Partially Completed"))?;
    document::submit(&mut ctx, &mut partial)?;
    assert_eq!(claim_status(&mut ctx)?, "Work In Progress");
    let mut full: MaintenanceVisit = insert(&mut ctx, visit("2026-01-12", "Fully Completed"))?;
    document::submit(&mut ctx, &mut full)?;
    assert_eq!(claim_status(&mut ctx)?, "Closed");
    assert_eq!(
        field(&mut ctx, "Warranty Claim", &name, "resolved_by")?,
        "teknisi@example.com"
    );
    assert!(make_visit_from_warranty_claim(&mut ctx, &name)?.is_none());

    let e = message(document::cancel(&mut ctx, &mut partial));
    assert!(e.contains(&full.base.name), "{e}");
    let mut partial: MaintenanceVisit = document::get(&mut ctx, &partial.base.name)?;
    document::cancel(&mut ctx, &mut full)?;
    assert_eq!(claim_status(&mut ctx)?, "Work In Progress");
    document::cancel(&mut ctx, &mut partial)?;
    assert_eq!(claim_status(&mut ctx)?, "Open");
    assert_eq!(
        field(&mut ctx, "Warranty Claim", &name, "resolution_details")?,
        ""
    );

    let mut other = visit("2026-01-12", "Fully Completed");
    if let Some(obj) = other.as_object_mut() {
        obj.insert("customer".into(), json!("Lain"));
    }
    let e = message(insert::<MaintenanceVisit>(&mut ctx, other));
    assert!(e.contains("do not belong to Customer"), "{e}");
    Ok(())
}
