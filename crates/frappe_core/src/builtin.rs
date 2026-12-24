//! Controller DocType bawaan Frappe (FRM-10-001..003): Currency, Country, Language, Gender, Salutation, Address,
//! Contact, Dynamic Link, UTM Campaign/Source/Medium, Module Def, Error Log, dan Event. Port dari
//! `frappe/{geo,contacts,core,website,desk}/doctype/*`.
//!
//! Belum: template alamat (Jinja), komunikasi/pengulangan/sinkron Google pada Event, `validate_placement`
//! Module Def (bergantung daftar app terpasang), dan impor data negara/bahasa bawaan.

use frappe_meta::serde_json::Value;
use frappe_meta::{DocType, DocTypeInfo};

use crate::context::{Ctx, Registry};
use crate::document::{self, Controller};
use crate::permissions::{self, Perm};
use crate::query::{self, Filter, ListQuery};
use crate::{Error, Result, defaults, naming, store, users};

use crate::doctypes::{
    ActivityLog, Address, Comment, Contact, Country, Currency, CustomField, DOCTYPE_JSON, DynamicLink,
    ErrorLog, Event, File, Gender, Language, ModuleDef, PropertySetter, Salutation, Tag, TagLink, ToDo,
    UtmCampaign, UtmMedium, UtmSource,
};

/// Mendaftarkan DocType bawaan beserta controllernya. DocType inti ([`crate::CORE_DOCTYPE_JSON`]) didaftarkan
/// terpisah.
pub fn register(reg: &mut Registry) -> Result<&mut Registry> {
    crate::search::register(reg);
    crate::method::register(reg);
    crate::report::register(reg);
    reg.load_json(DOCTYPE_JSON)?
        .controller::<ActivityLog>()
        .controller::<Address>()
        .controller::<Comment>()
        .controller::<Tag>()
        .controller::<TagLink>()
        .controller::<ToDo>()
        .controller::<Contact>()
        .controller::<Country>()
        .controller::<Currency>()
        .controller::<CustomField>()
        .controller::<PropertySetter>()
        .controller::<ErrorLog>()
        .controller::<Event>()
        .controller::<File>()
        .controller::<Gender>()
        .controller::<Language>()
        .controller::<ModuleDef>()
        .controller::<Salutation>()
        .controller::<UtmCampaign>()
        .controller::<UtmMedium>()
        .controller::<UtmSource>();
    Ok(reg)
}

impl Controller for Currency {}
impl Controller for Gender {}
impl Controller for Salutation {}
impl Controller for ModuleDef {}
impl Controller for UtmCampaign {}
impl Controller for UtmMedium {}
impl Controller for UtmSource {}

/// Kode ISO 3166-1 alpha-2 (yang dikenal `pycountry`).
const ISO_ALPHA2: &str = "AD AE AF AG AI AL AM AO AQ AR AS AT AU AW AX AZ BA BB BD BE BF BG BH BI BJ BL BM BN \
    BO BQ BR BS BT BV BW BY BZ CA CC CD CF CG CH CI CK CL CM CN CO CR CU CV CW CX CY CZ DE DJ DK DM DO DZ EC EE \
    EG EH ER ES ET FI FJ FK FM FO FR GA GB GD GE GF GG GH GI GL GM GN GP GQ GR GS GT GU GW GY HK HM HN HR HT HU \
    ID IE IL IM IN IO IQ IR IS IT JE JM JO JP KE KG KH KI KM KN KP KR KW KY KZ LA LB LC LI LK LR LS LT LU LV LY \
    MA MC MD ME MF MG MH MK ML MM MN MO MP MQ MR MS MT MU MV MW MX MY MZ NA NC NE NF NG NI NL NO NP NR NU NZ OM \
    PA PE PF PG PH PK PL PM PN PR PS PT PW PY QA RE RO RS RU RW SA SB SC SD SE SG SH SI SJ SK SL SM SN SO SR SS \
    ST SV SX SY SZ TC TD TF TG TH TJ TK TL TM TN TO TR TT TV TW TZ UA UG UM US UY UZ VA VC VE VG VI VN VU WF WS \
    YE YT ZA ZM ZW";

impl Controller for Country {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        let code = self.code.clone().unwrap_or_default();
        let upper = code.to_ascii_uppercase();
        if !ISO_ALPHA2.split_ascii_whitespace().any(|c| c == upper) {
            return Err(Error::validation(format!(
                "{code} is not a valid ISO 3166 ALPHA-2 code."
            )));
        }
        Ok(())
    }
}

/// `^[a-zA-Z]+[-_]*[a-zA-Z]+$`
fn valid_language(name: &str) -> bool {
    name.len() >= 2
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.ends_with(|c: char| c.is_ascii_alphabetic())
        && name
            .trim_start_matches(|c: char| c.is_ascii_alphabetic())
            .trim_start_matches(['-', '_'])
            .chars()
            .all(|c| c.is_ascii_alphabetic())
}

impl Controller for Language {
    fn before_rename(
        &mut self,
        _ctx: &mut Ctx<'_>,
        _old: &str,
        new: &str,
        _merge: bool,
    ) -> Result<Option<String>> {
        if !valid_language(new) {
            return Err(Error::validation(
                "Name must begin and end with a letter and can only contain letters, hyphen or underscore.",
            ));
        }
        Ok(None)
    }

    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if !valid_language(self.language_code.as_deref().unwrap_or("")) {
            return Err(Error::validation(
                "Language Code must begin and end with a letter and can only contain letters, hyphen or \
                 underscore.",
            ));
        }
        Ok(())
    }

    /// `update_user_defaults`: default tanggal/waktu/angka pengguna berbahasa ini ikut berubah.
    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let has_language = ctx
            .registry
            .get("User")
            .is_ok_and(|m| m.fields.iter().any(|f| f.fieldname == "language"));
        if !has_language {
            return Ok(());
        }
        let users = ctx
            .store
            .find("User", &[("language", Value::from(self.base.name.as_str()))])?;
        for (key, value) in [
            ("date_format", &self.date_format),
            ("time_format", &self.time_format),
            ("number_format", &self.number_format),
            ("first_day_of_the_week", &self.first_day_of_the_week),
        ] {
            if !document::has_value_changed(ctx, &*self, key)? {
                continue;
            }
            for user in &users {
                let user = user.get("name").and_then(Value::as_str).unwrap_or("");
                defaults::set_default(ctx, key, value.as_deref().filter(|v| !v.is_empty()), user)?;
            }
        }
        Ok(())
    }
}

/// `set_link_title`: `link_title` mengikuti judul dokumen yang dirujuk; lalu `deduplicate_dynamic_links`.
fn set_links(ctx: &mut Ctx<'_>, links: &mut Vec<DynamicLink>) -> Result<()> {
    for link in links.iter_mut() {
        let (Some(doctype), Some(name)) = (link.link_doctype.clone(), link.link_name.clone()) else {
            continue;
        };
        let meta = ctx.doctype(&doctype)?;
        let doc = store::get(ctx.store, &doctype, &name)?.ok_or_else(|| Error::not_found(&doctype, &name))?;
        let title = meta
            .title_field
            .as_deref()
            .and_then(|f| doc.get(f))
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map_or_else(|| name.clone(), str::to_string);
        link.link_title = Some(title);
    }
    let mut seen: Vec<(Option<String>, Option<String>)> = Vec::new();
    links.retain(|l| {
        let key = (l.link_doctype.clone(), l.link_name.clone());
        let new = !seen.contains(&key);
        if new {
            seen.push(key);
        }
        new
    });
    Ok(())
}

/// Nama dokumen `parenttype` yang punya Dynamic Link ke `(doctype, name)`.
fn linked_parents(ctx: &mut Ctx<'_>, parenttype: &str, link: &DynamicLink) -> Result<Vec<String>> {
    let text = |v: &Option<String>| Value::from(v.clone().unwrap_or_default());
    let filters = [
        ("link_doctype", text(&link.link_doctype)),
        ("link_name", text(&link.link_name)),
        ("parenttype", Value::from(parenttype)),
    ];
    Ok(ctx
        .store
        .find(DynamicLink::DOCTYPE, &filters)?
        .iter()
        .filter_map(|r| r.get("parent").and_then(Value::as_str).map(str::to_string))
        .collect())
}

fn user_email(ctx: &mut Ctx<'_>, user: &str) -> Result<Option<String>> {
    Ok(store::get(ctx.store, "User", user)?
        .and_then(|r| r.get("email").and_then(Value::as_str).map(str::to_string)))
}

impl Controller for Address {
    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.address_title.as_deref().is_none_or(str::is_empty) {
            self.address_title = self.links.first().and_then(|l| {
                l.link_title
                    .clone()
                    .filter(|t| !t.is_empty())
                    .or_else(|| l.link_name.clone())
            });
        }
        let Some(title) = self.address_title.clone().filter(|t| !t.is_empty()) else {
            return Err(Error::validation("Address Title is mandatory."));
        };
        let kind = self.address_type.clone().unwrap_or_default();
        let base = format!("{}-{}", title.trim(), kind.trim());
        self.base.name = if store::get(ctx.store, Self::DOCTYPE, &base)?.is_some() {
            naming::make_autoname(ctx, &format!("{base}-.#"), &Default::default())?
        } else {
            base
        };
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.link_to_owner_contact(ctx)?;
        self.validate_preferred_address(ctx)?;
        set_links(ctx, &mut self.links)
    }
}

impl Address {
    /// `link_address`: alamat tanpa link mewarisi link kontak milik pembuatnya.
    fn link_to_owner_contact(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let owner = self.base.owner.clone().unwrap_or_default();
        if !self.links.is_empty() || matches!(owner.as_str(), "Guest" | "Administrator") {
            return Ok(());
        }
        let Some(email) = user_email(ctx, &owner)?.filter(|e| !e.is_empty()) else {
            return Ok(());
        };
        let contacts = ctx
            .store
            .find(Contact::DOCTYPE, &[("email_id", Value::from(email))])?;
        let Some(name) = contacts
            .first()
            .and_then(|c| c.get("name"))
            .and_then(Value::as_str)
        else {
            return Ok(());
        };
        let contact: Contact = document::get(ctx, name)?;
        self.links = contact
            .links
            .iter()
            .map(|l| DynamicLink {
                link_doctype: l.link_doctype.clone(),
                link_name: l.link_name.clone(),
                ..DynamicLink::default()
            })
            .collect();
        Ok(())
    }

    /// Alamat utama/pengiriman lain milik pihak yang sama kehilangan tanda itu.
    fn validate_preferred_address(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        for (field, on) in [
            ("is_primary_address", self.is_primary_address),
            ("is_shipping_address", self.is_shipping_address),
        ] {
            if !on {
                continue;
            }
            for link in &self.links {
                for parent in linked_parents(ctx, Self::DOCTYPE, link)? {
                    let preferred = store::get(ctx.store, Self::DOCTYPE, &parent)?.is_some_and(|a| {
                        let flag = |k: &str| crate::num::cint(a.get(k).unwrap_or(&Value::Null), 0) != 0;
                        flag(field) && !flag("disabled")
                    });
                    if preferred {
                        store::set_value(ctx.store, Self::DOCTYPE, &parent, &[(field, Value::from(0))])?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// `get_full_name` kontak.
pub fn full_name(
    first: Option<&str>,
    middle: Option<&str>,
    last: Option<&str>,
    company: Option<&str>,
) -> String {
    let full = [first, middle, last]
        .iter()
        .filter_map(|p| p.map(str::trim).filter(|p| !p.is_empty()))
        .collect::<Vec<_>>()
        .join(" ");
    if full.is_empty() {
        company.unwrap_or("").to_string()
    } else {
        full
    }
}

/// `append_number_if_name_exists`: `value`, atau `value-N` dengan N sesudah yang terbesar.
pub fn append_number_if_name_exists(ctx: &mut Ctx<'_>, doctype: &str, value: &str) -> Result<String> {
    if store::get(ctx.store, doctype, value)?.is_none() {
        return Ok(value.to_string());
    }
    let prefix = format!("{value}-");
    let pattern = format!(
        "{}%",
        prefix
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    let rows = query::get_all(
        ctx,
        doctype,
        &ListQuery::filtered(vec![Filter::new("name", "like", pattern)]),
    )?;
    let mut next = rows
        .iter()
        .filter_map(|r| {
            r.get("name")?
                .as_str()?
                .strip_prefix(&prefix)?
                .parse::<u64>()
                .ok()
        })
        .max()
        .map_or(1, |n| n + 1);
    loop {
        let name = format!("{prefix}{next}");
        if store::get(ctx.store, doctype, &name)?.is_none() {
            return Ok(name);
        }
        next += 1;
    }
}

/// `reads_contacts_only_as_owner`: pengguna hanya boleh membaca Contact karena pembuatnya.
fn reads_contacts_only_as_owner(ctx: &mut Ctx<'_>, user: &str) -> Result<bool> {
    let meta: &DocType = ctx.doctype(Contact::DOCTYPE)?;
    let session = std::mem::replace(&mut ctx.user, user.to_string());
    let perms = permissions::role_permissions(ctx, meta, false);
    ctx.user = session;
    Ok(perms?.if_owner.contains_key(&Perm::Read))
}

impl Controller for Contact {
    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut name = self.compose_full_name();
        if let Some(link) = self.links.first() {
            name = format!("{name}-{}", link.link_name.as_deref().unwrap_or("").trim());
        }
        self.base.name = append_number_if_name_exists(ctx, Self::DOCTYPE, &name)?;
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.full_name = Some(self.compose_full_name());
        self.set_primary_email()?;
        self.set_primary_numbers()?;
        self.validate_user(ctx)?;
        self.set_user(ctx)?;
        set_links(ctx, &mut self.links)?;
        self.validate_primary_contact(ctx)
    }
}

impl Contact {
    fn compose_full_name(&self) -> String {
        full_name(
            self.first_name.as_deref(),
            self.middle_name.as_deref(),
            self.last_name.as_deref(),
            self.company_name.as_deref(),
        )
    }

    fn set_primary_email(&mut self) -> Result<()> {
        if self.email_ids.len() == 1 {
            self.email_ids[0].is_primary = true;
        }
        if self.email_ids.iter().filter(|e| e.is_primary).count() > 1 {
            return Err(Error::validation("Only one Email ID can be set as primary."));
        }
        self.email_id = Some(
            self.email_ids
                .iter()
                .find(|e| e.is_primary)
                .and_then(|e| e.email_id.as_deref())
                .map(|e| e.trim().to_string())
                .unwrap_or_default(),
        );
        Ok(())
    }

    fn set_primary_numbers(&mut self) -> Result<()> {
        let pick = |phone: bool| -> Result<String> {
            let mut found = self.phone_nos.iter().filter(|p| {
                if phone {
                    p.is_primary_phone
                } else {
                    p.is_primary_mobile_no
                }
            });
            let first = found.next().and_then(|p| p.phone.clone()).unwrap_or_default();
            if found.next().is_some() {
                let label = if phone { "Phone" } else { "Mobile No" };
                return Err(Error::validation(format!(
                    "Only one {label} can be set as primary."
                )));
            }
            Ok(first)
        };
        let (phone, mobile) = (pick(true)?, pick(false)?);
        self.phone = Some(phone);
        self.mobile_no = Some(mobile);
        Ok(())
    }

    fn validate_user(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.user.as_deref().is_none_or(str::is_empty)
            || ctx.flags.ignore_permissions
            || !document::has_value_changed(ctx, &*self, "user")?
        {
            return Ok(());
        }
        if !permissions::has_permission(ctx, "User", Perm::Write, None)? {
            return Err(Error::PermissionDenied(
                "You can't link this Contact to a User.".into(),
            ));
        }
        Ok(())
    }

    /// Kontak dengan email sama seperti seorang User ditautkan ke User itu, bila pembuatnya tepercaya.
    fn set_user(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let email = self.email_id.clone().unwrap_or_default();
        if self.user.as_deref().is_some_and(|u| !u.is_empty()) || email.is_empty() {
            return Ok(());
        }
        let Some(user) = users::user_by_email(ctx, &email)? else {
            return Ok(());
        };
        let owner = self.base.owner.clone().unwrap_or_else(|| ctx.user.clone());
        if owner != user && reads_contacts_only_as_owner(ctx, &owner)? {
            return Ok(());
        }
        let linked = ctx
            .store
            .find(Self::DOCTYPE, &[("user", Value::from(user.as_str()))])?;
        for row in linked {
            let other = row.get("owner").and_then(Value::as_str).unwrap_or("").to_string();
            if other == user || !reads_contacts_only_as_owner(ctx, &other)? {
                return Ok(());
            }
        }
        self.user = Some(user);
        Ok(())
    }

    /// Satu pihak hanya punya satu kontak utama. Dokumen pihak dikunci agar penyimpanan serentak antre.
    fn validate_primary_contact(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !self.is_primary_contact || self.links.is_empty() {
            return Ok(());
        }
        let mut targets: Vec<(String, String)> = self
            .links
            .iter()
            .filter_map(|l| Some((l.link_doctype.clone()?, l.link_name.clone()?)))
            .collect();
        targets.sort();
        for (doctype, name) in &targets {
            store::lock(ctx.store, doctype, name)?;
        }
        for link in &self.links {
            for parent in linked_parents(ctx, Self::DOCTYPE, link)? {
                if parent == self.base.name {
                    continue;
                }
                let primary = store::get(ctx.store, Self::DOCTYPE, &parent)?.is_some_and(|c| {
                    crate::num::cint(c.get("is_primary_contact").unwrap_or(&Value::Null), 0) != 0
                });
                if primary {
                    let off = [("is_primary_contact", Value::from(0))];
                    store::set_value(ctx.store, Self::DOCTYPE, &parent, &off)?;
                }
            }
        }
        Ok(())
    }
}

impl Controller for ErrorLog {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        let method = self.method.clone().unwrap_or_default();
        if method.chars().count() > 140 {
            let error = self.error.clone().unwrap_or_default();
            self.error = Some(format!("{method}\n{error}"));
            self.method = Some(method.chars().take(140).collect());
        }
        Ok(())
    }
}

impl Controller for Event {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.starts_on.is_none() {
            self.starts_on = Some(ctx.now());
        }
        if self.starts_on == self.ends_on {
            self.ends_on = None;
        }
        if let (Some(start), Some(end)) = (self.starts_on, self.ends_on) {
            if end < start {
                return Err(Error::validation_kind(
                    "InvalidDates",
                    "Ends On cannot be before Starts On",
                ));
            }
            if self.repeat_on.as_deref() == Some("Daily") && start.date() != end.date() {
                return Err(Error::validation("Daily Events should finish on the Same Day."));
            }
        }
        if self.sync_with_google_calendar && self.google_calendar.as_deref().is_none_or(str::is_empty) {
            return Err(Error::validation(
                "Select Google Calendar to which event should be synced.",
            ));
        }
        if !self.sync_with_google_calendar {
            self.add_video_conferencing = false;
        }
        if self
            .google_meet_link
            .as_deref()
            .is_some_and(|l| !l.is_empty() && !l.starts_with("https://"))
        {
            self.google_meet_link = Some(String::new());
        }
        Ok(())
    }
}
