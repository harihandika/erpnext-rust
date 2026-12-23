//! Laporan CRM (CRM-07) di atas baris yang disisipkan langsung ke store. Berjalan di memori dan PostgreSQL.

use frappe_core::meta::chrono::{NaiveDate, NaiveDateTime};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::report::{self, ReportResult};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Store, builtin, test_store};

/// Communication belum ada di inti; definisi minimal untuk laporan yang membacanya.
const COMMUNICATION: &str = r#"{"name": "Communication", "module": "Core", "autoname": "hash", "fields": [
    {"fieldname": "sender", "fieldtype": "Data"},
    {"fieldname": "recipients", "fieldtype": "Data"},
    {"fieldname": "communication_date", "fieldtype": "Datetime"},
    {"fieldname": "sent_or_received", "fieldtype": "Data"},
    {"fieldname": "reference_doctype", "fieldtype": "Data"},
    {"fieldname": "reference_name", "fieldtype": "Data"},
    {"fieldname": "content", "fieldtype": "Text"}], "permissions": []}"#;

fn clock() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 3, 31)
        .and_then(|d| d.and_hms_opt(9, 0, 0))
        .unwrap_or_default()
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
    erp_accounts_core::register(&mut reg)?;
    erp_stock_core::register(&mut reg)?;
    erp_stock::register(&mut reg)?;
    erp_accounts::register(&mut reg)?;
    erp_selling::register(&mut reg)?;
    erp_buying::register(&mut reg)?;
    reg.load_json(erp_party::DOCTYPE_JSON)?;
    erp_support::register(&mut reg)?;
    erp_crm::register(&mut reg)?;
    if !reg.has("Communication") {
        reg.load_json(&[COMMUNICATION])?;
    }
    Ok(reg)
}

fn put(ctx: &mut Ctx<'_>, doctype: &str, name: &str, value: Value) -> Result<()> {
    let mut row = value.as_object().cloned().unwrap_or_default();
    row.insert("name".into(), name.into());
    for (key, default) in [
        ("creation", json!("2026-01-01 00:00:00")),
        ("modified", json!("2026-01-01 00:00:00")),
        ("owner", json!("Administrator")),
        ("modified_by", json!("Administrator")),
        ("docstatus", json!(0)),
        ("idx", json!(0)),
    ] {
        row.entry(key).or_insert(default);
    }
    ctx.store.insert(doctype, row)
}

fn run(ctx: &mut Ctx<'_>, name: &str, filters: Value) -> Result<ReportResult> {
    let filters = filters.as_object().cloned().unwrap_or_default();
    report::run(ctx, name, &filters)
}

fn with_store(test: fn(&mut Ctx<'_>) -> Result<()>) -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store: Box<dyn Store> = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = clock;
    test(&mut ctx)
}

/// Baris pertama yang kolom `key`-nya bernilai `value`.
fn find<'r>(out: &'r ReportResult, key: &str, value: &str) -> Option<&'r frappe_core::Row> {
    out.result
        .iter()
        .find(|r| r.get(key).and_then(Value::as_str) == Some(value))
}

fn get(row: Option<&frappe_core::Row>, key: &str) -> Value {
    row.and_then(|r| r.get(key)).cloned().unwrap_or(Value::Null)
}

fn lead_efficiency(ctx: &mut Ctx<'_>) -> Result<()> {
    for (name, utm, owner, day) in [
        ("L1", "promo", "sales@example.com", "2026-01-10"),
        ("L2", "promo", "sales@example.com", "2026-01-11"),
        ("L3", "ads", "lain@example.com", "2026-02-01"),
    ] {
        put(
            ctx,
            "Lead",
            name,
            json!({"utm_campaign": utm, "lead_owner": owner, "creation": format!("{day} 10:00:00")}),
        )?;
    }
    put(ctx, "Customer", "C1", json!({"lead_name": "L1"}))?;
    for (name, to, party, docstatus, status) in [
        ("Q1", "Lead", "L1", 1, "Ordered"),
        ("Q2", "Customer", "C1", 1, "Open"),
        ("Q3", "Lead", "L2", 0, "Draft"),
    ] {
        put(
            ctx,
            "Quotation",
            name,
            json!({"quotation_to": to, "party_name": party, "docstatus": docstatus, "status": status}),
        )?;
    }
    put(
        ctx,
        "Opportunity",
        "O1",
        json!({"opportunity_from": "Lead", "party_name": "L1"}),
    )?;
    for (name, quotation, docstatus, amount) in [
        ("SOI1", "Q1", 1, 1000.0),
        ("SOI2", "Q2", 1, 500.0),
        ("SOI3", "Q1", 0, 999.0),
    ] {
        put(
            ctx,
            "Sales Order Item",
            name,
            json!({"prevdoc_docname": quotation, "docstatus": docstatus, "base_net_amount": amount,
                "parent": "SO1", "parenttype": "Sales Order", "parentfield": "items"}),
        )?;
    }
    let out = run(ctx, "Campaign Efficiency", json!({}))?;
    let promo = find(&out, "utm_campaign", "promo");
    assert_eq!(get(promo, "lead_count"), json!(2));
    assert_eq!(get(promo, "opp_count"), json!(1));
    assert_eq!(get(promo, "quot_count"), json!(2));
    assert_eq!(get(promo, "order_count"), json!(1));
    assert_eq!(get(promo, "order_value").as_f64(), Some(1500.0));
    assert_eq!(get(promo, "opp_lead").as_f64(), Some(50.0));
    assert_eq!(get(promo, "quot_lead").as_f64(), Some(100.0));
    assert_eq!(get(promo, "order_quot").as_f64(), Some(50.0));
    assert_eq!(get(find(&out, "utm_campaign", "ads"), "lead_count"), json!(1));

    let out = run(
        ctx,
        "Lead Owner Efficiency",
        json!({"from_date": "2026-01-01", "to_date": "2026-01-31"}),
    )?;
    assert_eq!(out.result.len(), 1);
    assert_eq!(
        get(find(&out, "lead_owner", "sales@example.com"), "lead_count"),
        json!(2)
    );
    let e = run(
        ctx,
        "Campaign Efficiency",
        json!({"from_date": "2026-02-01", "to_date": "2026-01-01"}),
    );
    assert!(e.is_err());
    Ok(())
}

fn lead_details_and_prospects(ctx: &mut Ctx<'_>) -> Result<()> {
    put(
        ctx,
        "Territory",
        "Semua",
        json!({"lft": 1, "rgt": 4, "is_group": 1}),
    )?;
    put(
        ctx,
        "Territory",
        "Jawa",
        json!({"lft": 2, "rgt": 3, "parent_territory": "Semua"}),
    )?;
    let lead = |territory: &str, company: &str, created: &str| {
        json!({"lead_name": "Ana", "company_name": "PT Ana", "status": "Lead", "territory": territory,
            "company": company, "creation": created})
    };
    put(ctx, "Lead", "L1", lead("Jawa", "PT", "2026-01-10 10:00:00"))?;
    put(ctx, "Lead", "L2", lead("Semua", "", "2026-01-11 10:00:00"))?;
    put(ctx, "Lead", "L3", lead("Jawa", "Lain", "2026-01-12 10:00:00"))?;
    put(ctx, "Lead", "L4", lead("Jawa", "PT", "2025-10-01 10:00:00"))?;
    for (name, primary, disabled, line) in [("A1", 1, 0, "Jl. Merdeka"), ("A2", 1, 1, "Lama")] {
        put(
            ctx,
            "Address",
            name,
            json!({"address_line1": line, "city": "Bandung", "is_primary_address": primary,
                "disabled": disabled}),
        )?;
        put(
            ctx,
            "Dynamic Link",
            &format!("DL-{name}"),
            json!({"parent": name, "parenttype": "Address", "parentfield": "links",
                "link_doctype": "Lead", "link_name": "L1"}),
        )?;
    }
    let out = run(
        ctx,
        "Lead Details",
        json!({"company": "PT", "from_date": "2026-01-01", "to_date": "2026-01-31", "territory": "Semua"}),
    )?;
    let mut names: Vec<&str> = out
        .result
        .iter()
        .filter_map(|r| r.get("name").and_then(Value::as_str))
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["L1", "L2"]);
    let first = find(&out, "name", "L1");
    assert_eq!(get(first, "address"), json!("Jl. Merdeka"));
    assert_eq!(get(first, "city"), json!("Bandung"));

    put(
        ctx,
        "Opportunity",
        "O1",
        json!({"opportunity_from": "Lead", "party_name": "L4"}),
    )?;
    for (name, doctype, reference, direction, created) in [
        ("COM1", "Lead", "L4", "Received", "2026-01-01 00:00:00"),
        ("COM2", "Opportunity", "O1", "Received", "2026-02-01 00:00:00"),
        ("COM3", "Lead", "L4", "Sent", "2026-03-01 00:00:00"),
        ("COM4", "Lead", "L1", "Received", "2026-03-01 00:00:00"),
    ] {
        put(
            ctx,
            "Communication",
            name,
            json!({"reference_doctype": doctype, "reference_name": reference,
                "sent_or_received": direction, "content": name, "creation": created,
                "communication_date": created}),
        )?;
    }
    // L1 (dibuat 10 Jan) belum 90 hari; hanya L4.
    let out = run(
        ctx,
        "Prospects Engaged But Not Converted",
        json!({"lead_age": 90}),
    )?;
    assert_eq!(out.result.len(), 1);
    assert_eq!(get(out.result.first(), "last_communication"), json!("COM2"));
    assert_eq!(
        get(out.result.first(), "reference_document_type"),
        json!("Opportunity")
    );
    let out = run(
        ctx,
        "Prospects Engaged But Not Converted",
        json!({"lead_age": 90, "no_of_interaction": 5}),
    )?;
    assert_eq!(out.result.len(), 2);
    Ok(())
}

fn response_and_conversion(ctx: &mut Ctx<'_>) -> Result<()> {
    for (name, day, seconds) in [
        ("O1", "2026-02-05", 100.0),
        ("O2", "2026-02-05", 200.0),
        ("O3", "2026-02-06", 50.0),
        ("O4", "2026-02-06", 0.0),
    ] {
        put(
            ctx,
            "Opportunity",
            name,
            json!({"first_response_time": seconds, "creation": format!("{day} 08:00:00")}),
        )?;
    }
    let period = json!({"from_date": "2026-02-01", "to_date": "2026-02-28"});
    let out = run(ctx, "First Response Time for Opportunity", period.clone())?;
    assert_eq!(out.result.len(), 2);
    assert_eq!(get(out.result.first(), "creation_date"), json!("2026-02-06"));
    assert_eq!(
        get(out.result.get(1), "first_response_time").as_f64(),
        Some(150.0)
    );

    let empty = run(ctx, "Lead Conversion Time", period.clone())?;
    assert_eq!(empty.message.as_deref(), Some("No record found"));
    put(
        ctx,
        "Opportunity",
        "O5",
        json!({"opportunity_from": "Lead", "party_name": "L1", "contact_email": "ana@example.com",
            "customer_name": "Ana"}),
    )?;
    put(
        ctx,
        "Sales Invoice",
        "SINV1",
        json!({"contact_email": "ana@example.com", "posting_date": "2026-02-20", "docstatus": 1}),
    )?;
    put(
        ctx,
        "Communication",
        "IN",
        json!({"sender": "ana@example.com", "communication_date": "2026-02-01 09:00:00"}),
    )?;
    put(
        ctx,
        "Communication",
        "OUT",
        json!({"recipients": "Ana <ana@example.com>", "communication_date": "2026-01-10 09:00:00"}),
    )?;
    put(ctx, "Issue", "ISS1", json!({"raised_by": "ana@example.com"}))?;
    let out = run(ctx, "Lead Conversion Time", period)?;
    assert_eq!(out.result.len(), 2);
    assert_eq!(get(out.result.first(), "customer"), json!("Ana"));
    assert_eq!(get(out.result.first(), "duration").as_f64(), Some(41.0));
    assert_eq!(get(out.result.first(), "interactions").as_f64(), Some(1.0));
    assert_eq!(get(out.result.get(1), "customer"), json!("Average"));
    assert_eq!(get(out.result.get(1), "support_tickets").as_f64(), Some(1.0));
    Ok(())
}

fn lost(ctx: &mut Ctx<'_>) -> Result<()> {
    put(
        ctx,
        "Opportunity",
        "O1",
        json!({"status": "Lost", "company": "PT", "lost_on": "2026-02-10 10:00:00",
            "customer_name": "Ana"}),
    )?;
    put(
        ctx,
        "Opportunity",
        "O2",
        json!({"status": "Open", "company": "PT", "lost_on": "2026-02-10 10:00:00"}),
    )?;
    for (idx, reason) in [(1, "Harga"), (2, "Waktu")] {
        put(
            ctx,
            "Opportunity Lost Reason Detail",
            &format!("R{idx}"),
            json!({"parent": "O1", "parenttype": "Opportunity", "parentfield": "lost_reasons", "idx": idx,
                "lost_reason": reason}),
        )?;
    }
    let mut filters = json!({"company": "PT", "from_date": "2026-02-01", "to_date": "2026-02-28"});
    let out = run(ctx, "Lost Opportunity", filters.clone())?;
    assert_eq!(out.result.len(), 1);
    assert_eq!(get(out.result.first(), "lost_reason"), json!("Harga, Waktu"));
    filters["lost_reason"] = json!("Lain");
    assert!(run(ctx, "Lost Opportunity", filters)?.result.is_empty());
    Ok(())
}

fn pipeline(ctx: &mut Ctx<'_>) -> Result<()> {
    put(ctx, "Company", "PT", json!({"default_currency": "IDR"}))?;
    put(
        ctx,
        "Currency Exchange",
        "FX",
        json!({"from_currency": "USD", "to_currency": "IDR", "date": "2026-01-01",
            "exchange_rate": 15000.0}),
    )?;
    for stage in ["Penawaran", "Prospek"] {
        put(ctx, "Sales Stage", stage, json!({"stage_name": stage}))?;
    }
    for (name, stage, amount, currency, closing, assign) in [
        (
            "O1",
            "Prospek",
            100.0,
            "IDR",
            "2026-01-15",
            r#"["a@example.com"]"#,
        ),
        (
            "O2",
            "Penawaran",
            2.0,
            "USD",
            "2026-04-20",
            r#"["a@example.com","b@example.com"]"#,
        ),
        ("O3", "", 50.0, "IDR", "2026-01-20", ""),
    ] {
        put(
            ctx,
            "Opportunity",
            name,
            json!({"company": "PT", "sales_stage": stage, "opportunity_amount": amount,
                "currency": currency, "expected_closing": closing, "transaction_date": "2026-01-10",
                "status": "Open", "utm_source": "web", "_assign": assign}),
        )?;
    }
    let out = run(
        ctx,
        "Opportunity Summary by Sales Stage",
        json!({"based_on": "Source", "data_based_on": "Number"}),
    )?;
    let web = find(&out, "utm_source", "web");
    assert_eq!(get(web, "Prospek"), json!(1));
    assert_eq!(get(web, "__no_sales_stage"), json!(1));
    let out = run(
        ctx,
        "Opportunity Summary by Sales Stage",
        json!({"based_on": "Opportunity Owner", "data_based_on": "Amount", "company": "PT"}),
    )?;
    let a = find(&out, "opportunity_owner", "a@example.com");
    assert_eq!(get(a, "Penawaran").as_f64(), Some(30000.0));
    assert_eq!(get(a, "Prospek").as_f64(), Some(100.0));
    let none = find(&out, "opportunity_owner", "Not Assigned");
    assert_eq!(get(none, "__no_sales_stage").as_f64(), Some(50.0));
    assert!(
        run(
            ctx,
            "Opportunity Summary by Sales Stage",
            json!({"based_on": "Source", "data_based_on": "Amount"}),
        )
        .is_err()
    );

    let base = json!({"from_date": "2026-01-01", "to_date": "2026-06-30", "range": "Quarterly",
        "pipeline_by": "Owner", "based_on": "Number"});
    let out = run(ctx, "Sales Pipeline Analytics", base.clone())?;
    let fields: Vec<&str> = out.columns.iter().map(|c| c.fieldname.as_str()).collect();
    assert_eq!(fields, ["opportunity_owner", "q1_2026", "q2_2026"]);
    let a = find(&out, "opportunity_owner", "a@example.com");
    assert_eq!(get(a, "q1_2026"), json!(1));
    assert_eq!(get(a, "q2_2026"), json!(1));
    assert_eq!(
        get(find(&out, "opportunity_owner", "b@example.com"), "q1_2026"),
        json!(0)
    );

    let mut monthly = base;
    monthly["range"] = json!("Monthly");
    monthly["pipeline_by"] = json!("Sales Stage");
    monthly["based_on"] = json!("Amount");
    monthly["company"] = json!("PT");
    let out = run(ctx, "Sales Pipeline Analytics", monthly)?;
    assert_eq!(out.columns.len(), 7);
    let offer = find(&out, "sales_stage", "Penawaran");
    assert_eq!(get(offer, "april_2026").as_f64(), Some(30000.0));
    assert_eq!(get(offer, "january_2026").as_f64(), Some(0.0));
    assert!(run(ctx, "Sales Pipeline Analytics", json!({})).is_err());
    Ok(())
}

#[test]
fn campaign_and_lead_owner_efficiency() -> Result<()> {
    with_store(lead_efficiency)
}

#[test]
fn lead_details_and_engaged_prospects() -> Result<()> {
    with_store(lead_details_and_prospects)
}

#[test]
fn response_time_and_conversion_time() -> Result<()> {
    with_store(response_and_conversion)
}

#[test]
fn lost_opportunities() -> Result<()> {
    with_store(lost)
}

#[test]
fn summary_and_pipeline() -> Result<()> {
    with_store(pipeline)
}
