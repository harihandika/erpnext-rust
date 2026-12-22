//! DocType bawaan Frappe (FRM-10): Currency, Country, Language, Address, Contact, Event, Error Log.

use frappe_core::doctypes::{
    Address, Contact, ContactEmail, ContactPhone, Country, Currency, DynamicLink, ErrorLog, Event, Language,
    UtmSource,
};
use frappe_core::meta::serde_json::{self, json};
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, builtin, document, test_store};

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    Ok(reg)
}

fn doc<T: frappe_core::meta::serde::de::DeserializeOwned>(v: serde_json::Value) -> Result<T> {
    Ok(serde_json::from_value(v)?)
}

fn message<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(e) => e.to_string(),
        Ok(v) => panic!("expected error, got {v:?}"),
    }
}

#[test]
fn currency_country_language_utm() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");

    let mut c: Currency = doc(json!({"currency_name": "IDR", "symbol": "Rp", "number_format": "#.###,##"}))?;
    document::insert(&mut ctx, &mut c)?;
    assert_eq!(c.base.name, "IDR");

    let mut bad: Country = doc(json!({"country_name": "Nowhere", "code": "zz"}))?;
    assert_eq!(
        message(document::insert(&mut ctx, &mut bad)),
        "zz is not a valid ISO 3166 ALPHA-2 code."
    );
    let mut id: Country = doc(json!({"country_name": "Indonesia", "code": "id"}))?;
    document::insert(&mut ctx, &mut id)?;

    for bad in ["-id", "i", "id1", "id-"] {
        let mut l: Language = doc(json!({"language_code": bad, "language_name": "X"}))?;
        assert!(
            message(document::insert(&mut ctx, &mut l)).starts_with("Language Code"),
            "{bad}"
        );
    }
    let mut l: Language = doc(json!({"language_code": "id", "language_name": "Indonesia"}))?;
    document::insert(&mut ctx, &mut l)?;

    let mut u: UtmSource = document::new_doc(&ctx)?;
    u.base.name = "newsletter".into();
    document::insert(&mut ctx, &mut u)?;
    assert_eq!(u.base.name, "newsletter");
    Ok(())
}

fn link(doctype: &str, name: &str) -> DynamicLink {
    DynamicLink {
        link_doctype: Some(doctype.into()),
        link_name: Some(name.into()),
        ..DynamicLink::default()
    }
}

#[test]
fn address_naming_links_and_preferred() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    let mut id: Country = doc(json!({"country_name": "Indonesia", "code": "id"}))?;
    document::insert(&mut ctx, &mut id)?;

    let address = |title: Option<&str>| -> Result<Address> {
        let mut a: Address = doc(json!({
            "address_type": "Billing", "address_line1": "Jalan 1", "city": "Jakarta",
            "country": "Indonesia", "is_primary_address": 1
        }))?;
        a.address_title = title.map(str::to_string);
        // Pihak contoh: negara (DocType apa pun boleh jadi tujuan Dynamic Link).
        a.links = vec![link("Country", "Indonesia"), link("Country", "Indonesia")];
        Ok(a)
    };

    let mut first = address(None)?;
    document::insert(&mut ctx, &mut first)?;
    assert_eq!(first.base.name, "Indonesia-Billing", "judul dari link pertama");
    assert_eq!(first.links.len(), 1, "link ganda dibuang");
    assert_eq!(first.links[0].link_title.as_deref(), Some("Indonesia"));

    let mut second = address(Some("Indonesia"))?;
    document::insert(&mut ctx, &mut second)?;
    assert_eq!(second.base.name, "Indonesia-Billing-1");
    let reloaded: Address = document::get(&mut ctx, "Indonesia-Billing")?;
    assert!(!reloaded.is_primary_address, "alamat utama lama dilepas");
    assert!(second.is_primary_address);

    let mut none = address(None)?;
    none.links.clear();
    assert_eq!(
        message(document::insert(&mut ctx, &mut none)),
        "Address Title is mandatory."
    );
    Ok(())
}

#[test]
fn contact_names_primaries_and_user() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    frappe_core::users::add_user(&mut ctx, "budi@example.com", "Budi", &[])?;

    let contact = || -> Result<Contact> {
        let mut c: Contact = doc(json!({"first_name": " Budi ", "last_name": "Santoso",
            "is_primary_contact": 1}))?;
        c.email_ids = vec![ContactEmail {
            email_id: Some("budi@example.com".into()),
            ..ContactEmail::default()
        }];
        c.phone_nos = vec![ContactPhone {
            phone: Some("0811".into()),
            is_primary_mobile_no: true,
            ..ContactPhone::default()
        }];
        Ok(c)
    };

    let mut a = contact()?;
    document::insert(&mut ctx, &mut a)?;
    assert_eq!(a.base.name, "Budi Santoso");
    assert_eq!(a.full_name.as_deref(), Some("Budi Santoso"));
    assert_eq!(a.email_id.as_deref(), Some("budi@example.com"));
    assert_eq!(a.mobile_no.as_deref(), Some("0811"));
    assert_eq!(a.user.as_deref(), Some("budi@example.com"));

    let mut b = contact()?;
    document::insert(&mut ctx, &mut b)?;
    assert_eq!(b.base.name, "Budi Santoso-1");
    let mut c = contact()?;
    c.links = vec![link("User", "budi@example.com")];
    document::insert(&mut ctx, &mut c)?;
    assert_eq!(c.base.name, "Budi Santoso-budi@example.com");
    let mut d = contact()?;
    d.links = vec![link("User", "budi@example.com")];
    document::insert(&mut ctx, &mut d)?;
    let c: Contact = document::get(&mut ctx, &c.base.name)?;
    assert!(!c.is_primary_contact, "hanya satu kontak utama per pihak");

    let mut two = contact()?;
    two.email_ids.push(two.email_ids[0].clone());
    two.email_ids.iter_mut().for_each(|e| e.is_primary = true);
    assert_eq!(
        message(document::insert(&mut ctx, &mut two)),
        "Only one Email ID can be set as primary."
    );
    Ok(())
}

#[test]
fn event_and_error_log() -> Result<()> {
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");

    let mut e: Event = doc(json!({"subject": "Rapat", "event_type": "Private",
        "starts_on": "2026-12-22 10:00:00", "ends_on": "2026-12-22 09:00:00"}))?;
    assert_eq!(
        message(document::insert(&mut ctx, &mut e)),
        "Ends On cannot be before Starts On"
    );
    let mut e: Event = doc(json!({"subject": "Rapat", "event_type": "Private",
        "starts_on": "2026-12-22 10:00:00", "ends_on": "2026-12-22 10:00:00"}))?;
    document::insert(&mut ctx, &mut e)?;
    assert!(e.ends_on.is_none());
    assert_eq!(e.base.name, "EV00001");

    let mut log: ErrorLog = doc(json!({"method": "x".repeat(200), "error": "boom"}))?;
    document::insert(&mut ctx, &mut log)?;
    assert_eq!(log.method.as_deref().map(str::len), Some(140));
    assert!(log.error.as_deref().is_some_and(|e| e.ends_with("\nboom")));
    Ok(())
}
