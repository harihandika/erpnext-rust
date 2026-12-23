//! Lead, Opportunity, Prospect, Contract, Campaign, CRM Settings. Port sebagian `test_lead.py`,
//! `test_opportunity.py`, `test_prospect.py`, `test_contract.py`, `test_campaign.py`, `test_crm_settings.py`,
//! dan `test_contract_template.py`. Berjalan di memori dan PostgreSQL.

use erp_crm::*;
use frappe_core::doctypes::{Address, Contact};
use frappe_core::meta::chrono::{Duration, NaiveDate};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::{
    CORE_DOCTYPE_JSON, Controller, Ctx, Registry, Result, Row, builtin, collab, defaults, document, resource,
    single, store, test_store, users,
};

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

fn insert<T: Controller>(ctx: &mut Ctx<'_>, v: Value) -> Result<T> {
    let mut d: T = serde_json::from_value(v)?;
    document::insert(ctx, &mut d)?;
    Ok(d)
}

fn error<T: Controller>(ctx: &mut Ctx<'_>, v: Value) -> String {
    match insert::<T>(ctx, v) {
        Err(e) => e.to_string(),
        Ok(_) => String::from("tidak ada galat"),
    }
}

fn row(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Row> {
    Ok(store::get(ctx.store, doctype, name)?.unwrap_or_default())
}

fn field(ctx: &mut Ctx<'_>, doctype: &str, name: &str, key: &str) -> Result<String> {
    Ok(row(ctx, doctype, name)?
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string())
}

fn links_to(ctx: &mut Ctx<'_>, parenttype: &str, doctype: &str, name: &str) -> Result<Vec<String>> {
    Ok(ctx
        .store
        .find(
            "Dynamic Link",
            &[
                ("parenttype", Value::from(parenttype)),
                ("link_doctype", Value::from(doctype)),
                ("link_name", Value::from(name)),
            ],
        )?
        .iter()
        .filter_map(|r| r.get("parent").and_then(Value::as_str).map(str::to_string))
        .collect())
}

fn opportunity(ctx: &mut Ctx<'_>, lead: &str) -> Result<Opportunity> {
    let mut opp = erp_crm::lead::make_opportunity(ctx, lead)?;
    opp.company = Some("_Test Company".into());
    document::insert(ctx, &mut opp)?;
    Ok(opp)
}

#[test]
fn lead_names_status_and_email() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;

    let lead: Lead = insert(
        &mut ctx,
        json!({"first_name": "Lorem", "last_name": "Ipsum", "email_id": "lorem_ipsum@example.com",
            "notes": [{"note": "catatan"}]}),
    )?;
    assert_eq!(lead.lead_name.as_deref(), Some("Lorem Ipsum"));
    assert_eq!(lead.title.as_deref(), Some("Lorem Ipsum"));
    assert_eq!(lead.status.as_deref(), Some("Lead"));
    assert_eq!(lead.notes[0].added_by.as_deref(), Some("Administrator"));
    assert!(lead.notes[0].added_on.is_some());
    assert!(lead.base.name.starts_with("CRM-LEAD-"), "{}", lead.base.name);

    let duplicate = error::<Lead>(
        &mut ctx,
        json!({"lead_name": "Dua", "email_id": "lorem_ipsum@example.com"}),
    );
    assert!(duplicate.contains("Email Address must be unique"), "{duplicate}");
    let invalid = error::<Lead>(&mut ctx, json!({"lead_name": "Salah", "email_id": "salah@"}));
    assert!(invalid.contains("is not a valid Email Address"), "{invalid}");

    // test_set_lead_name_fallbacks
    let org: Lead = insert(&mut ctx, json!({"company_name": "_Test Org Lead"}))?;
    assert_eq!(org.lead_name.as_deref(), Some("_Test Org Lead"));
    let mail: Lead = insert(&mut ctx, json!({"email_id": "jane.doe@example.com"}))?;
    assert_eq!(mail.lead_name.as_deref(), Some("jane.doe"));
    let none = error::<Lead>(&mut ctx, json!({}));
    assert!(none.contains("requires either a person's name"), "{none}");
    let parsed: Lead = insert(&mut ctx, json!({"lead_name": "Ani Budi Citra"}))?;
    assert_eq!(parsed.first_name.as_deref(), Some("Ani"));
    assert_eq!(parsed.middle_name.as_deref(), Some("Budi"));
    assert_eq!(parsed.last_name.as_deref(), Some("Citra"));

    // CRM Settings mengizinkan email ganda
    let mut settings: CrmSettings = single::get_doc(&mut ctx)?;
    settings.allow_lead_duplication_based_on_emails = true;
    document::save(&mut ctx, &mut settings)?;
    insert::<Lead>(
        &mut ctx,
        json!({"lead_name": "Tiga", "email_id": "lorem_ipsum@example.com"}),
    )?;
    Ok(())
}

#[test]
fn lead_contacts_addresses_and_prospect() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;
    single::set_value(
        &mut ctx,
        "CRM Settings",
        &[("auto_creation_of_contact", Value::from("1"))],
    )?;

    let lead: Lead = insert(
        &mut ctx,
        json!({"first_name": "Lorem", "last_name": "Ipsum", "email_id": "lorem@example.com",
            "mobile_no": "0812345678", "company_name": "Prospect Co"}),
    )?;
    let other: Lead = insert(&mut ctx, json!({"lead_name": "Lain"}))?;
    let contacts = links_to(&mut ctx, "Contact", "Lead", &lead.base.name)?;
    assert_eq!(contacts.len(), 1);
    let contact: Contact = document::get(&mut ctx, &contacts[0])?;
    assert_eq!(contact.email_id.as_deref(), Some("lorem@example.com"));
    assert_eq!(contact.first_name.as_deref(), Some("Lorem"));

    // test_create_lead_and_unlinking_dynamic_links
    let address = |links: Vec<&str>| {
        json!({"address_title": "Kantor", "address_type": "Billing", "address_line1": "Baner", "city": "Pune",
            "country": "India",
            "links": links.iter().map(|l| json!({"link_doctype": "Lead", "link_name": l})).collect::<Vec<_>>()})
    };
    // Prospect dengan Lead ini, lalu sinkron baris Prospect Lead
    let prospect: Prospect = insert(
        &mut ctx,
        json!({"company_name": "Prospect Co", "company": "_Test Company",
            "leads": [{"lead": lead.base.name}]}),
    )?;
    assert_eq!(prospect.base.name, "Prospect Co");
    // kontak dan alamat Lead ikut tertaut ke Prospect
    assert_eq!(links_to(&mut ctx, "Contact", "Prospect", "Prospect Co")?.len(), 1);
    let twice = error::<Prospect>(
        &mut ctx,
        json!({"company_name": "Dua", "company": "_Test Company",
            "leads": [{"lead": other.base.name}, {"lead": other.base.name}]}),
    );
    assert!(twice.contains("is added more than once"), "{twice}");
    let elsewhere = error::<Prospect>(
        &mut ctx,
        json!({"company_name": "Tiga", "company": "_Test Company", "leads": [{"lead": lead.base.name}]}),
    );
    assert!(elsewhere.contains("is already in Prospect"), "{elsewhere}");

    // alamat dibuat sesudah Prospect, jadi hanya tertaut ke Lead
    let only: Address = insert(&mut ctx, address(vec![&lead.base.name]))?;
    let shared: Address = insert(&mut ctx, address(vec![&lead.base.name, &other.base.name]))?;

    let mut edited: Lead = document::get(&mut ctx, &lead.base.name)?;
    edited.mobile_no = Some("9999999999".into());
    document::save(&mut ctx, &mut edited)?;
    let rows = ctx
        .store
        .find("Prospect Lead", &[("lead", Value::from(lead.base.name.as_str()))])?;
    assert_eq!(
        rows[0].get("mobile_no").and_then(Value::as_str),
        Some("9999999999")
    );

    document::delete::<Lead>(&mut ctx, &lead.base.name)?;
    assert!(store::get(ctx.store, "Lead", &lead.base.name)?.is_none());
    assert!(store::get(ctx.store, "Address", &only.base.name)?.is_none());
    let shared: Address = document::get(&mut ctx, &shared.base.name)?;
    assert_eq!(shared.links.len(), 1);
    // kontak tetap ada karena juga tertaut ke Prospect
    let contact: Contact = document::get(&mut ctx, &contacts[0])?;
    assert_eq!(contact.links.len(), 1);
    let prospect: Prospect = document::get(&mut ctx, "Prospect Co")?;
    assert!(prospect.leads.is_empty());
    Ok(())
}

#[test]
fn opportunity_from_lead_and_status() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;

    let lead: Lead = insert(
        &mut ctx,
        json!({"first_name": "Rahul", "last_name": "Tripathi", "email_id": "rahul@gmail.com",
            "company_name": "Prospect Company", "territory": "Asia", "notes": [{"note": "test note"}]}),
    )?;
    let opp = opportunity(&mut ctx, &lead.base.name)?;
    assert_eq!(opp.party_name.as_deref(), Some(lead.base.name.as_str()));
    assert_eq!(opp.opportunity_from.as_deref(), Some("Lead"));
    assert_eq!(opp.customer_name.as_deref(), Some("Prospect Company"));
    assert_eq!(opp.contact_email.as_deref(), Some("rahul@gmail.com"));
    assert_eq!(opp.territory.as_deref(), Some("Asia"));
    assert_eq!(opp.title.as_deref(), Some("Prospect Company"));
    assert_eq!(opp.opportunity_type.as_deref(), Some("Sales"));
    assert_eq!(opp.notes[0].note.as_deref(), Some("test note"));
    // catatan Lead mempertahankan penulisnya
    assert_eq!(opp.notes[0].added_on, lead.notes[0].added_on);
    assert_eq!(field(&mut ctx, "Lead", &lead.base.name, "status")?, "Opportunity");

    // test_lead_status_follows_its_opportunity
    insert::<OpportunityLostReason>(&mut ctx, json!({"lost_reason": "Harga"}))?;
    let none = erp_crm::opportunity::declare_enquiry_lost(&mut ctx, &opp.base.name, &[], &[], None);
    assert!(none.is_err());
    let lost =
        erp_crm::opportunity::declare_enquiry_lost(&mut ctx, &opp.base.name, &["Harga"], &[], Some("mahal"))?;
    assert_eq!(lost.status.as_deref(), Some("Lost"));
    assert_eq!(lost.lost_on, Some(ctx.now().date()));
    assert_eq!(lost.order_lost_reason.as_deref(), Some("mahal"));
    assert_eq!(field(&mut ctx, "Lead", &lead.base.name, "status")?, "Open");
    let second = opportunity(&mut ctx, &lead.base.name)?;
    assert_eq!(field(&mut ctx, "Lead", &lead.base.name, "status")?, "Opportunity");
    document::delete::<Opportunity>(&mut ctx, &second.base.name)?;
    assert_eq!(field(&mut ctx, "Lead", &lead.base.name, "status")?, "Open");

    // test_lost_on_follows_the_lost_status: dibuka lagi, alasan kalah dihapus
    let mut reopened: Opportunity = document::get(&mut ctx, &opp.base.name)?;
    reopened.status = Some("Open".into());
    document::save(&mut ctx, &mut reopened)?;
    assert_eq!(reopened.lost_on, None);
    assert!(reopened.lost_reasons.is_empty());
    let mut by_hand: Opportunity = document::get(&mut ctx, &opp.base.name)?;
    by_hand.status = Some("Quotation".into());
    let e = document::save(&mut ctx, &mut by_hand).expect_err("status dari Quotation");
    assert!(
        e.to_string().contains("is set from the Opportunity's Quotations"),
        "{e}"
    );

    // test_disabled_lead_is_refused
    let disabled: Lead = insert(&mut ctx, json!({"lead_name": "Mati", "disabled": 1}))?;
    let e = erp_crm::lead::make_opportunity(&mut ctx, &disabled.base.name).expect_err("lead nonaktif");
    assert!(e.to_string().contains("is disabled"), "{e}");

    // test_opportunity_from_must_be_a_party_doctype
    let from = error::<Opportunity>(
        &mut ctx,
        json!({"opportunity_from": "Supplier", "party_name": "X", "company": "_Test Company"}),
    );
    assert!(from.contains("Opportunity From must be one of"), "{from}");
    Ok(())
}

#[test]
fn opportunity_totals_new_lead_and_auto_close() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;

    // test_make_new_lead_if_required
    let opp: Opportunity = insert(
        &mut ctx,
        json!({"contact_email": "new.lead@example.com", "company": "_Test Company", "conversion_rate": 2,
            "currency": "USD", "opportunity_amount": 50,
            "items": [{"item_code": "A", "qty": 2, "rate": 10}, {"item_code": "B", "qty": 1, "rate": 5}]}),
    )?;
    assert_eq!(opp.opportunity_from.as_deref(), Some("Lead"));
    let lead = opp.party_name.clone().unwrap_or_default();
    assert_eq!(field(&mut ctx, "Lead", &lead, "lead_name")?, "New Lead");
    assert_eq!(
        field(&mut ctx, "Lead", &lead, "email_id")?,
        "new.lead@example.com"
    );
    assert_eq!(opp.items[0].amount, Decimal::from(20));
    assert_eq!(opp.items[0].base_amount, Decimal::from(40));
    assert_eq!(opp.total, Decimal::from(25));
    assert_eq!(opp.base_total, Decimal::from(50));
    assert_eq!(opp.base_opportunity_amount, Decimal::from(100));
    let qty = error::<Opportunity>(
        &mut ctx,
        json!({"opportunity_from": "Lead", "party_name": lead, "company": "_Test Company",
            "items": [{"item_code": "A", "qty": 0, "rate": 1}]}),
    );
    assert!(
        qty.contains("Quantity must be greater than 0 for Item A"),
        "{qty}"
    );

    // test_auto_close_replied_opportunity
    let mut replied: Opportunity = document::get(&mut ctx, &opp.base.name)?;
    replied.status = Some("Replied".into());
    document::save(&mut ctx, &mut replied)?;
    single::set_value(
        &mut ctx,
        "CRM Settings",
        &[("close_opportunity_after_days", Value::from("15"))],
    )?;
    erp_crm::opportunity::auto_close_opportunity(&mut ctx)?;
    assert_eq!(
        field(&mut ctx, "Opportunity", &opp.base.name, "status")?,
        "Replied"
    );
    let old = (ctx.now() - Duration::days(20))
        .format("%Y-%m-%d %H:%M:%S%.6f")
        .to_string();
    store::set_value(
        ctx.store,
        "Opportunity",
        &opp.base.name,
        &[("modified", Value::from(old))],
    )?;
    erp_crm::opportunity::auto_close_opportunity(&mut ctx)?;
    assert_eq!(
        field(&mut ctx, "Opportunity", &opp.base.name, "status")?,
        "Closed"
    );
    Ok(())
}

#[test]
fn prospect_opportunity_sync() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;
    let prospect: Prospect = insert(
        &mut ctx,
        json!({"company_name": "Calon", "company": "_Test Company", "customer_group": "Komersial",
            "prospect_owner": "Administrator", "industry": "Ritel"}),
    )?;
    let mut opp = erp_crm::prospect::make_opportunity(&mut ctx, &prospect.base.name)?;
    assert_eq!(opp.opportunity_from.as_deref(), Some("Prospect"));
    assert_eq!(opp.party_name.as_deref(), Some("Calon"));
    assert_eq!(opp.customer_group.as_deref(), Some("Komersial"));
    assert_eq!(opp.opportunity_owner.as_deref(), Some("Administrator"));
    assert_eq!(opp.industry.as_deref(), Some("Ritel"));
    opp.opportunity_amount = Decimal::from(500);
    document::insert(&mut ctx, &mut opp)?;
    // test_opportunity_synced_to_prospect
    let synced: Prospect = document::get(&mut ctx, "Calon")?;
    assert_eq!(synced.opportunities.len(), 1);
    assert_eq!(
        synced.opportunities[0].opportunity.as_deref(),
        Some(opp.base.name.as_str())
    );
    assert_eq!(synced.opportunities[0].amount, Decimal::from(500));
    let mut edited: Opportunity = document::get(&mut ctx, &opp.base.name)?;
    edited.opportunity_amount = Decimal::from(700);
    document::save(&mut ctx, &mut edited)?;
    let synced: Prospect = document::get(&mut ctx, "Calon")?;
    assert_eq!(synced.opportunities.len(), 1);
    assert_eq!(synced.opportunities[0].amount, Decimal::from(700));
    assert_eq!(erp_crm::prospect::get_opportunities(&mut ctx, "Calon")?.len(), 1);
    document::delete::<Opportunity>(&mut ctx, &opp.base.name)?;
    let synced: Prospect = document::get(&mut ctx, "Calon")?;
    assert!(synced.opportunities.is_empty());
    Ok(())
}

fn date(ymd: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(ymd, "%Y-%m-%d").ok()
}

#[test]
fn contract_statuses_and_template() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;
    let today = ctx.now().date();
    let day = |n: i64| (today + Duration::days(n)).to_string();
    let base =
        || json!({"party_type": "Customer", "party_name": "_Test Customer", "contract_terms": "Syarat"});
    let with = |extra: Value| {
        let mut v = base();
        if let (Some(m), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            m.extend(e.clone());
        }
        v
    };

    let dates = error::<Contract>(&mut ctx, with(json!({"start_date": day(0), "end_date": day(-1)})));
    assert!(dates.contains("End Date cannot be before Start Date"), "{dates}");
    let unsigned: Contract = insert(&mut ctx, base())?;
    assert_eq!(unsigned.status.as_deref(), Some("Unsigned"));
    assert_eq!(unsigned.fulfilment_status.as_deref(), Some("N/A"));
    let signed = |start: i64, end: i64| {
        with(
            json!({"is_signed": 1, "signee": "Ani", "signed_on": format!("{} 10:00:00", day(0)),
            "start_date": day(start), "end_date": day(end)}),
        )
    };
    assert_eq!(
        insert::<Contract>(&mut ctx, signed(-1, 1))?.status.as_deref(),
        Some("Active")
    );
    assert_eq!(
        insert::<Contract>(&mut ctx, signed(-3, -1))?.status.as_deref(),
        Some("Inactive")
    );
    assert_eq!(
        insert::<Contract>(&mut ctx, signed(1, 3))?.status.as_deref(),
        Some("Inactive")
    );
    let no_signee = error::<Contract>(&mut ctx, with(json!({"is_signed": 1})));
    assert!(
        no_signee.contains("Signee and Signed On are required"),
        "{no_signee}"
    );

    let terms = |done: &[i64]| {
        done.iter()
            .map(|d| json!({"requirement": "Syarat", "fulfilled": d}))
            .collect::<Vec<_>>()
    };
    let fulfil = |done: &[i64]| with(json!({"requires_fulfilment": 1, "fulfilment_terms": terms(done)}));
    for (done, expected) in [
        (vec![0, 0], "Unfulfilled"),
        (vec![1, 0], "Partially Fulfilled"),
        (vec![1, 1], "Fulfilled"),
    ] {
        let c: Contract = insert(&mut ctx, fulfil(&done))?;
        assert_eq!(c.fulfilment_status.as_deref(), Some(expected));
    }
    let mut lapsed = fulfil(&[0]);
    if let Some(m) = lapsed.as_object_mut() {
        m.insert("fulfilment_deadline".into(), Value::from(day(-1)));
    }
    let lapsed: Contract = insert(&mut ctx, lapsed)?;
    assert_eq!(lapsed.fulfilment_status.as_deref(), Some("Lapsed"));

    // submit, isian setelah submit, dan pembatalan
    let mut later = fulfil(&[0]);
    if let Some(m) = later.as_object_mut() {
        m.insert("fulfilment_deadline".into(), Value::from(day(5)));
    }
    let mut c: Contract = insert(&mut ctx, later)?;
    document::submit(&mut ctx, &mut c)?;
    assert_eq!(c.signed_by_company.as_deref(), Some("Administrator"));
    c.fulfilment_terms[0].fulfilled = true;
    document::save(&mut ctx, &mut c)?;
    assert_eq!(c.fulfilment_status.as_deref(), Some("Fulfilled"));
    let mut added: Contract = document::get(&mut ctx, &c.base.name)?;
    added
        .fulfilment_terms
        .push(serde_json::from_value(json!({"requirement": "Baru"}))?);
    assert!(document::save(&mut ctx, &mut added).is_err());

    // job harian: tenggat lewat menjadi Lapsed, status mengikuti tanggal
    let mut job: Contract = insert(&mut ctx, fulfil(&[0]))?;
    document::submit(&mut ctx, &mut job)?;
    store::set_value(
        ctx.store,
        "Contract",
        &job.base.name,
        &[("fulfilment_deadline", Value::from(day(-1)))],
    )?;
    let mut active: Contract = insert(&mut ctx, signed(-1, 1))?;
    document::submit(&mut ctx, &mut active)?;
    store::set_value(
        ctx.store,
        "Contract",
        &active.base.name,
        &[("end_date", Value::from(day(-1)))],
    )?;
    erp_crm::contract::update_status_for_contracts(&mut ctx)?;
    assert_eq!(
        field(&mut ctx, "Contract", &job.base.name, "fulfilment_status")?,
        "Lapsed"
    );
    assert_eq!(
        field(&mut ctx, "Contract", &active.base.name, "status")?,
        "Inactive"
    );
    document::cancel(&mut ctx, &mut active)?;
    assert_eq!(
        field(&mut ctx, "Contract", &active.base.name, "status")?,
        "Cancelled"
    );

    // test_contract_template
    let bad = error::<ContractTemplate>(
        &mut ctx,
        json!({"title": "Rusak", "contract_terms": "{{ party_name "}),
    );
    assert!(bad.contains("Syntax error in template"), "{bad}");
    insert::<ContractTemplate>(
        &mut ctx,
        json!({"title": "Standar", "contract_terms": "Kontrak untuk {{ party_name }}{{ signee }}.",
            "requires_fulfilment": 1, "fulfilment_terms": [{"requirement": "Kirim"}]}),
    )?;
    let from_template: Contract = insert(
        &mut ctx,
        json!({"party_type": "Customer", "party_name": "_Test Customer", "contract_template": "Standar"}),
    )?;
    assert_eq!(
        from_template.contract_terms.as_deref(),
        Some("Kontrak untuk _Test Customer.")
    );
    assert!(from_template.requires_fulfilment);
    assert_eq!(from_template.fulfilment_terms.len(), 1);
    assert_eq!(
        erp_crm::contract::get_status(date("2026-01-01"), None, today),
        "Active"
    );
    Ok(())
}

#[test]
fn campaign_and_crm_settings() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;

    // test_autoname_uses_the_campaign_name_by_default + mirror UTM Campaign
    let campaign: Campaign = insert(
        &mut ctx,
        json!({"campaign_name": "Promo", "description": "Akhir tahun"}),
    )?;
    assert_eq!(campaign.base.name, "Promo");
    assert_eq!(
        field(&mut ctx, "UTM Campaign", "Promo", "campaign_description")?,
        "Akhir tahun"
    );
    assert_eq!(erp_crm::campaign::get_utm_campaign(&mut ctx, "Promo")?, "Promo");

    // test_default_quotation_validity_days_must_be_a_whole_number
    let mut settings: CrmSettings = single::get_doc(&mut ctx)?;
    settings.default_valid_till = Some("1.5".into());
    let e = document::save(&mut ctx, &mut settings).expect_err("bukan bilangan bulat");
    assert!(e.to_string().contains("whole number of days"), "{e}");
    // test_data_sync_requires_at_least_one_allowed_user
    let mut settings: CrmSettings = single::get_doc(&mut ctx)?;
    settings.enable_frappe_crm_data_synchronization = true;
    let e = document::save(&mut ctx, &mut settings).expect_err("tanpa allowed user");
    assert!(e.to_string().contains("at least one user"), "{e}");

    // test_autoname_uses_naming_series_when_configured
    let mut settings: CrmSettings = single::get_doc(&mut ctx)?;
    settings.campaign_naming_by = Some("Naming Series".into());
    document::save(&mut ctx, &mut settings)?;
    assert_eq!(
        defaults::get_default(&mut ctx, "campaign_naming_by", "__default")?.as_deref(),
        Some("Naming Series")
    );
    let series: Campaign = insert(&mut ctx, json!({"campaign_name": "Promo Dua"}))?;
    assert!(series.base.name.starts_with("SAL-CAM-"), "{}", series.base.name);
    Ok(())
}

#[test]
fn todays_event_reopens_only_pre_sales_leads() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;
    let mut names = Vec::new();
    for (i, status) in ["Replied", "Converted", "Do Not Contact"].iter().enumerate() {
        let lead: Lead = insert(&mut ctx, json!({"lead_name": format!("Lead {i}")}))?;
        store::set_value(
            ctx.store,
            "Lead",
            &lead.base.name,
            &[("status", Value::from(*status))],
        )?;
        let now = ctx.now().format("%Y-%m-%d %H:%M:%S").to_string();
        insert::<frappe_core::doctypes::Event>(
            &mut ctx,
            json!({"subject": "Follow up", "starts_on": now, "event_type": "Private", "status": "Open",
                "event_participants": [{"reference_doctype": "Lead", "reference_docname": lead.base.name}]}),
        )?;
        names.push(lead.base.name);
    }
    erp_crm::jobs::open_leads_opportunities_based_on_todays_event(&mut ctx)?;
    let mut statuses = Vec::new();
    for name in &names {
        statuses.push(field(&mut ctx, "Lead", name, "status")?);
    }
    assert_eq!(statuses, ["Open", "Converted", "Do Not Contact"]);
    Ok(())
}

/// DocType Customer tiruan: erp_party bukan dependensi CRM.
const CUSTOMER: &str = r#"{"name": "Customer", "module": "Selling", "fields": [
    {"fieldname": "prospect_name", "fieldtype": "Data"}]}"#;

/// ToDo, Event, dan komentar terbuka pada Lead ikut ke Opportunity dan Prospect.
#[test]
fn open_activities_follow_the_lead() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;
    single::set_value(
        &mut ctx,
        "CRM Settings",
        &[("carry_forward_communication_and_comments", Value::from(1))],
    )?;
    let lead: Lead = insert(&mut ctx, json!({"first_name": "Sari", "company_name": "PT Sari"}))?;
    let name = lead.base.name.as_str();
    collab::add_comment(&mut ctx, "Lead", name, "Comment", "hubungi lagi")?;
    let todo = resource::create_doc(
        &mut ctx,
        "ToDo",
        object(json!({"description": "Telepon", "reference_type": "Lead", "reference_name": name})),
    )?;
    resource::create_doc(
        &mut ctx,
        "Event",
        object(
            json!({"subject": "Rapat", "starts_on": "2026-01-05 09:00:00", "status": "Open",
            "event_participants": [{"reference_doctype": "Lead", "reference_docname": name}]}),
        ),
    )?;

    let opp = opportunity(&mut ctx, name)?;
    let todo_name = todo.get("name").and_then(Value::as_str).unwrap_or_default();
    assert_eq!(
        field(&mut ctx, "ToDo", todo_name, "reference_name")?,
        opp.base.name
    );
    assert_eq!(
        links_to_reference(
            &mut ctx,
            "Event Participants",
            "reference_docname",
            &opp.base.name
        )?,
        1
    );
    assert_eq!(
        links_to_reference(&mut ctx, "Comment", "reference_name", &opp.base.name)?,
        1
    );

    let prospect: Prospect = insert(
        &mut ctx,
        json!({"company_name": "PT Sari", "company": "_Test Company", "leads": [{"lead": name}]}),
    )?;
    assert_eq!(
        links_to_reference(
            &mut ctx,
            "Event Participants",
            "reference_docname",
            &prospect.base.name
        )?,
        1
    );
    Ok(())
}

/// `custom_fields_for_frappe_crm_data_sync`.
#[test]
fn crm_settings_adds_deal_field() -> Result<()> {
    let mut reg = registry()?;
    reg.load_json(&[CUSTOMER])?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;
    for _ in 0..2 {
        single::set_value(
            &mut ctx,
            "CRM Settings",
            &[("enable_frappe_crm_data_synchronization", Value::from(0))],
        )?;
        let mut settings: CrmSettings = document::get(&mut ctx, "CRM Settings")?;
        settings.enable_frappe_crm_data_synchronization = true;
        settings.allowed_users = serde_json::from_value(json!([{"user": "Administrator"}]))?;
        document::save(&mut ctx, &mut settings)?;
    }
    assert_eq!(links_to_reference(&mut ctx, "Custom Field", "dt", "Customer")?, 1);
    Ok(())
}

fn object(value: Value) -> Row {
    value.as_object().cloned().unwrap_or_default()
}

fn links_to_reference(ctx: &mut Ctx<'_>, doctype: &str, key: &str, value: &str) -> Result<usize> {
    Ok(ctx.store.find(doctype, &[(key, Value::from(value))])?.len())
}

/// `set_party_address_and_contact` dan `validate_uom_is_integer`.
#[test]
fn opportunity_takes_party_contact() -> Result<()> {
    let reg = registry()?;
    let _db = lock_db();
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.flags.ignore_links = true;
    users::add_user(&mut ctx, "Administrator", "Administrator", &[])?;
    let lead: Lead = insert(&mut ctx, json!({"first_name": "Dewi"}))?;
    // hanya kontak utama atau penagihan yang menjadi bawaan
    let contact: Contact = insert(
        &mut ctx,
        json!({"first_name": "Dewi Utama", "is_primary_contact": 1,
            "email_ids": [{"email_id": "dewi@example.com", "is_primary": 1}],
            "links": [{"link_doctype": "Lead", "link_name": lead.base.name}]}),
    )?;
    let opp = opportunity(&mut ctx, &lead.base.name)?;
    assert_eq!(opp.contact_person, Some(contact.base.name));
    assert_eq!(opp.contact_email.as_deref(), Some("dewi@example.com"));

    resource::create_doc(
        &mut ctx,
        "UOM",
        object(json!({"uom_name": "Unit Utuh", "must_be_whole_number": 1, "enabled": 1})),
    )?;
    let message = error::<Opportunity>(
        &mut ctx,
        json!({"opportunity_from": "Lead", "party_name": lead.base.name, "company": "_Test Company",
            "items": [{"item_name": "Barang", "uom": "Unit Utuh", "qty": "1.5"}]}),
    );
    assert!(message.contains("cannot be a fraction"), "{message}");
    Ok(())
}
