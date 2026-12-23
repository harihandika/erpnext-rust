//! Lead (CRM-02-006), port `crm/doctype/lead/lead.py`, dan pemetaan Lead -> Opportunity (CRM-06-002,
//! `lead/mapper.py`).
//!
//! Belum: `onload` (alamat dan kontak untuk form). `make_customer` dan `make_quotation` ada di [`crate::mapper`].

use frappe_core::collab;
use frappe_core::doctypes::{Contact, ContactEmail, ContactPhone, DynamicLink, Event, EventParticipants};
use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::permissions::{self, Perm};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

use crate::util::{
    bold, can, find, get_row, int, map_fields, opt, parse_full_name, s, set_note_authors, single_flag, text,
    throw, validate_email_address, value,
};
use crate::{CrmNote, Lead, Opportunity, Prospect, ProspectLead};

/// `comma_and`: `a, b and c`.
pub(crate) fn comma_and(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

impl Controller for Lead {
    fn before_insert(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if self.lead_name.is_some()
            && self.first_name.is_none()
            && self.middle_name.is_none()
            && self.last_name.is_none()
        {
            let (first, middle, last) = parse_full_name(s(&self.lead_name));
            (self.first_name, self.middle_name, self.last_name) = (first, middle, last);
        }
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if s(&self.lead_owner) == "Guest" {
            self.lead_owner = None;
        }
        self.set_full_name();
        self.set_lead_name(ctx)?;
        self.title = opt(s(&self.company_name)).or_else(|| self.lead_name.clone());
        if s(&self.status) != "Do Not Contact" {
            let row = serde_json::to_value(&*self)?;
            if let Value::Object(row) = row {
                self.status = Some(lead_status(ctx, &row)?);
            }
        }
        self.check_email_id_is_unique(ctx)?;
        self.validate_email_id(ctx)?;
        let previous = document::previous(ctx, self)?.map(|p| p.notes);
        set_note_authors(ctx, &mut self.notes, previous.as_deref(), &[])
    }

    fn after_insert(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !single_flag(ctx, "CRM Settings", "auto_creation_of_contact")? {
            return Ok(());
        }
        if s(&self.utm_source) == "Existing Customer" && self.customer.is_some() {
            let contact = value(
                ctx,
                DynamicLink::DOCTYPE,
                &[
                    ("link_doctype", Value::from("Customer")),
                    ("parenttype", Value::from("Contact")),
                    ("link_name", Value::from(s(&self.customer))),
                ],
                "parent",
            )?;
            if !contact.is_empty() {
                let mut contact: Contact = document::get(ctx, &contact)?;
                return self.link_to_contact(ctx, &mut contact);
            }
        }
        let mut contact = self.create_contact(ctx)?;
        self.link_to_contact(ctx, &mut contact)
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        update_prospect_row(ctx, self)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let name = self.base.name.clone();
        for issue in find(ctx, "Issue", &[("lead", Value::from(name.as_str()))])? {
            store::set_value(ctx.store, "Issue", text(&issue, "name"), &[("lead", Value::Null)])?;
        }
        crate::prospect::delete_contact_and_address(ctx, Self::DOCTYPE, &name)?;
        for row in find(ctx, "Prospect Lead", &[("lead", Value::from(name.as_str()))])? {
            let mut prospect: Prospect = document::get(ctx, text(&row, "parent"))?;
            prospect.leads.retain(|l| s(&l.lead) != name);
            ctx.with_flags(
                |f| {
                    f.ignore_mandatory = true;
                    f.ignore_permissions = true;
                },
                |ctx| document::save(ctx, &mut prospect),
            )?;
        }
        Ok(())
    }
}

impl Lead {
    fn set_full_name(&mut self) {
        if self.first_name.as_deref().is_some_and(|f| !f.is_empty()) {
            let parts: Vec<&str> = [
                &self.salutation,
                &self.first_name,
                &self.middle_name,
                &self.last_name,
            ]
            .into_iter()
            .map(s)
            .filter(|p| !p.is_empty())
            .collect();
            self.lead_name = Some(parts.join(" "));
        }
    }

    fn set_lead_name(&mut self, ctx: &Ctx<'_>) -> Result<()> {
        if !s(&self.lead_name).is_empty() {
            return Ok(());
        }
        if !s(&self.company_name).is_empty() {
            self.lead_name = self.company_name.clone();
        } else if !s(&self.email_id).is_empty() {
            self.lead_name = s(&self.email_id).split('@').next().map(str::to_string);
        } else if !ctx.flags.ignore_mandatory {
            return throw("A Lead requires either a person's name or an organization's name");
        }
        Ok(())
    }

    fn check_email_id_is_unique(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let email = s(&self.email_id);
        if email.is_empty() || single_flag(ctx, "CRM Settings", "allow_lead_duplication_based_on_emails")? {
            return Ok(());
        }
        let duplicates: Vec<String> = ctx
            .store
            .find(Self::DOCTYPE, &[("email_id", Value::from(email))])?
            .iter()
            .map(|r| text(r, "name").to_string())
            .filter(|n| *n != self.base.name)
            .map(|n| bold(&n))
            .collect();
        if duplicates.is_empty() {
            return Ok(());
        }
        Err(Error::validation_kind(
            "DuplicateEntryError",
            format!(
                "Email Address must be unique, it is already used in {}",
                comma_and(&duplicates)
            ),
        ))
    }

    fn validate_email_id(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let email = s(&self.email_id);
        if email.is_empty() {
            return Ok(());
        }
        validate_email_address(email)?;
        let owner = s(&self.lead_owner);
        if !owner.is_empty() {
            let owner_email = get_row(ctx, "User", owner)?
                .map(|u| text(&u, "email").to_string())
                .unwrap_or_default();
            if owner_email == email {
                return throw("Lead Owner cannot be same as the Lead Email Address");
            }
        }
        Ok(())
    }

    /// `create_contact`: Contact baru dari data Lead (tanpa cek permission).
    fn create_contact(&self, ctx: &mut Ctx<'_>) -> Result<Contact> {
        let mut contact: Contact = document::new_doc(ctx)?;
        contact.first_name = self.first_name.clone().or_else(|| self.lead_name.clone());
        contact.last_name = self.last_name.clone();
        contact.salutation = self.salutation.clone();
        contact.gender = self.gender.clone();
        contact.designation = self.job_title.clone();
        contact.company_name = self.company_name.clone();
        if let Some(email) = opt(s(&self.email_id)) {
            contact.email_ids.push(ContactEmail {
                email_id: Some(email),
                is_primary: true,
                ..ContactEmail::default()
            });
        }
        if let Some(phone) = opt(s(&self.phone)) {
            contact.phone_nos.push(ContactPhone {
                phone: Some(phone),
                is_primary_phone: true,
                ..ContactPhone::default()
            });
        }
        if let Some(mobile) = opt(s(&self.mobile_no)) {
            contact.phone_nos.push(ContactPhone {
                phone: Some(mobile),
                is_primary_mobile_no: true,
                ..ContactPhone::default()
            });
        }
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| document::insert(ctx, &mut contact),
        )?;
        document::get(ctx, &contact.base.name)
    }

    fn link_to_contact(&self, ctx: &mut Ctx<'_>, contact: &mut Contact) -> Result<()> {
        contact.links.push(DynamicLink {
            link_doctype: Some(Self::DOCTYPE.into()),
            link_name: Some(self.base.name.clone()),
            link_title: self.lead_name.clone(),
            ..DynamicLink::default()
        });
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| document::save(ctx, contact),
        )
    }
}

/// `Lead.update_prospect`: salin data Lead ke baris `Prospect Lead`-nya.
fn update_prospect_row(ctx: &mut Ctx<'_>, lead: &Lead) -> Result<()> {
    let rows = find(
        ctx,
        "Prospect Lead",
        &[("lead", Value::from(lead.base.name.as_str()))],
    )?;
    let Some(row) = rows.first() else {
        return Ok(());
    };
    let v = |o: &Option<String>| o.clone().map_or(Value::Null, Value::from);
    store::set_value(
        ctx.store,
        "Prospect Lead",
        text(row, "name"),
        &[
            ("lead_name", v(&lead.lead_name)),
            ("email", v(&lead.email_id)),
            ("mobile_no", v(&lead.mobile_no)),
            ("lead_owner", v(&lead.lead_owner)),
            ("status", v(&lead.status)),
        ],
    )
}

fn party_filter(lead: &str) -> (&'static str, Value) {
    ("party_name", Value::from(lead))
}

/// Status Lead menurut `status_map` (`Open`, `Lost Quotation`, `Opportunity`, `Quotation`, `Converted`; yang
/// terakhir cocok menang, bila tidak ada status tetap).
pub fn lead_status(ctx: &mut Ctx<'_>, lead: &Row) -> Result<String> {
    let name = text(lead, "name").to_string();
    let current = text(lead, "status").to_string();
    let has_customer =
        !name.is_empty() && !find(ctx, "Customer", &[("lead_name", Value::from(name.as_str()))])?.is_empty();
    if has_customer {
        return Ok("Converted".into());
    }
    let quotations: Vec<Row> = if name.is_empty() {
        Vec::new()
    } else {
        find(
            ctx,
            "Quotation",
            &[party_filter(&name), ("docstatus", Value::from(1))],
        )?
    };
    let has_quotation = quotations
        .iter()
        .any(|q| int(q, "is_active") == 1 && text(q, "status") != "Lost");
    if has_quotation {
        return Ok("Quotation".into());
    }
    let has_opportunity = !name.is_empty()
        && find(ctx, "Opportunity", &[party_filter(&name)])?
            .iter()
            .any(|o| text(o, "status") != "Lost");
    if has_opportunity {
        return Ok("Opportunity".into());
    }
    if quotations.iter().any(|q| text(q, "status") == "Lost") {
        return Ok("Lost Quotation".into());
    }
    if matches!(current.as_str(), "Opportunity" | "Quotation" | "Lost Quotation") {
        return Ok("Open".into());
    }
    Ok(current)
}

/// `Lead.set_status(update=True)`: hitung ulang status Lead tersimpan, tulis bila berubah (dengan komentar
/// `Label`), lalu perbarui baris Prospect-nya.
pub fn update_lead_status(ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
    let Some(row) = get_row(ctx, "Lead", name)? else {
        return Ok(());
    };
    if text(&row, "status") == "Do Not Contact" {
        return Ok(());
    }
    let status = lead_status(ctx, &row)?;
    if status != text(&row, "status") {
        let now = Value::from(ctx.now().format("%Y-%m-%d %H:%M:%S%.6f").to_string());
        store::set_value(
            ctx.store,
            "Lead",
            name,
            &[("status", Value::from(status.as_str())), ("modified", now)],
        )?;
        if ctx.registry.has("Comment") {
            collab::add_comment(ctx, "Lead", name, "Label", &status)?;
        }
    }
    let lead: Lead = document::get(ctx, name)?;
    update_prospect_row(ctx, &lead)
}

/// `validate_lead_is_enabled`.
pub fn validate_lead_is_enabled(ctx: &mut Ctx<'_>, lead: &str, doctype: &str) -> Result<()> {
    let disabled = get_row(ctx, "Lead", lead)?.is_some_and(|r| int(&r, "disabled") != 0);
    if disabled {
        return Err(Error::validation_kind(
            "PartyDisabled",
            format!("Lead {lead} is disabled. Enable it to create a new {doctype}."),
        ));
    }
    Ok(())
}

/// `_set_missing_values`: alamat dan kontak pertama yang tertaut ke sumber.
pub(crate) fn linked_address_and_contact(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name: &str,
) -> Result<(Option<String>, Option<String>)> {
    let mut first = |parenttype: &str| -> Result<Option<String>> {
        let v = value(
            ctx,
            DynamicLink::DOCTYPE,
            &[
                ("link_doctype", Value::from(doctype)),
                ("link_name", Value::from(name)),
                ("parenttype", Value::from(parenttype)),
            ],
            "parent",
        )?;
        Ok(opt(&v))
    };
    let address = first("Address")?;
    let contact = first("Contact")?;
    Ok((address, contact))
}

/// `make_opportunity` (Lead -> Opportunity): Opportunity baru yang belum disimpan.
pub fn make_opportunity(ctx: &mut Ctx<'_>, lead: &str) -> Result<Opportunity> {
    validate_lead_is_enabled(ctx, lead, "Opportunity")?;
    let meta = ctx.doctype("Lead")?;
    let source = document::load(ctx, meta, lead)?.ok_or_else(|| Error::not_found("Lead", lead))?;
    let mut target = match serde_json::to_value(document::new_doc::<Opportunity>(ctx)?)? {
        Value::Object(row) => row,
        _ => Row::new(),
    };
    map_fields(
        ctx,
        "Lead",
        &source,
        &mut target,
        "Opportunity",
        &[
            ("doctype", "opportunity_from"),
            ("name", "party_name"),
            ("lead_name", "contact_display"),
            ("company_name", "customer_name"),
            ("email_id", "contact_email"),
            ("mobile_no", "contact_mobile"),
            ("lead_owner", "opportunity_owner"),
            ("notes", "notes"),
        ],
    )?;
    let mut opportunity: Opportunity = serde_json::from_value(Value::Object(target))?;
    let (address, contact) = linked_address_and_contact(ctx, "Lead", lead)?;
    if address.is_some() {
        opportunity.customer_address = address;
    }
    if contact.is_some() {
        opportunity.contact_person = contact;
    }
    Ok(opportunity)
}

/// Argumen dialog `create_prospect_and_contact`.
#[derive(Debug, Default, Clone)]
pub struct ProspectAndContact {
    /// Buat Contact dari data Lead dan tautkan.
    pub create_contact: bool,
    /// Buat Prospect yang memuat Lead ini.
    pub create_prospect: bool,
    /// Nama Prospect; kosong memakai nama perusahaan Lead.
    pub prospect_name: Option<String>,
}

/// `Lead.create_prospect_and_contact`.
pub fn create_prospect_and_contact(ctx: &mut Ctx<'_>, lead: &str, data: &ProspectAndContact) -> Result<()> {
    let doc: Lead = document::get(ctx, lead)?;
    permissions::check_doc(ctx, &doc, Perm::Write)?;
    if data.create_contact {
        let mut contact = doc.create_contact(ctx)?;
        doc.link_to_contact(ctx, &mut contact)?;
    }
    if !data.create_prospect {
        return Ok(());
    }
    permissions::check(ctx, Prospect::DOCTYPE, Perm::Create, None)?;
    let company = data
        .prospect_name
        .clone()
        .filter(|n| !n.is_empty())
        .or_else(|| doc.company_name.clone());
    let mut prospect: Prospect = document::new_doc(ctx)?;
    prospect.company_name = company.clone();
    prospect.no_of_employees = doc.no_of_employees.clone();
    prospect.industry = doc.industry.clone();
    prospect.market_segment = doc.market_segment.clone();
    prospect.annual_revenue = doc.annual_revenue;
    prospect.territory = doc.territory.clone();
    prospect.fax = doc.fax.clone();
    prospect.website = doc.website.clone();
    prospect.prospect_owner = doc.lead_owner.clone();
    prospect.company = doc.company.clone();
    prospect.notes = doc
        .notes
        .iter()
        .map(|n| CrmNote {
            note: n.note.clone(),
            added_by: n.added_by.clone(),
            added_on: n.added_on,
            ..CrmNote::default()
        })
        .collect();
    prospect.leads.push(ProspectLead {
        lead: Some(doc.base.name.clone()),
        lead_name: doc.lead_name.clone(),
        email: doc.email_id.clone(),
        mobile_no: doc.mobile_no.clone(),
        lead_owner: doc.lead_owner.clone(),
        status: doc.status.clone(),
        ..ProspectLead::default()
    });
    let inserted = ctx.with_flags(
        |f| {
            f.ignore_permissions = true;
            f.ignore_mandatory = true;
        },
        |ctx| document::insert(ctx, &mut prospect),
    );
    match inserted {
        Err(Error::Duplicate { .. }) => {
            throw(format!("Prospect {} already exists", company.unwrap_or_default()))
        }
        other => other,
    }
}

/// `add_lead_to_prospect`: tambahkan Lead ke Prospect. Komentar (bila diatur di CRM Settings) dan Event terbuka
/// ikut disalin; Communication belum ada di inti.
pub fn add_lead_to_prospect(ctx: &mut Ctx<'_>, lead: &str, prospect: &str) -> Result<()> {
    if !lead.is_empty() && !can(ctx, Lead::DOCTYPE, Perm::Read, lead)? {
        return Err(Error::PermissionDenied(format!("No permission for Lead {lead}")));
    }
    let mut doc: Prospect = document::get(ctx, prospect)?;
    doc.leads.push(ProspectLead {
        lead: opt(lead),
        ..ProspectLead::default()
    });
    document::save(ctx, &mut doc)?;
    if single_flag(ctx, "CRM Settings", "carry_forward_communication_and_comments")? {
        let comments = find(
            ctx,
            "Comment",
            &[
                ("reference_doctype", Value::from(Lead::DOCTYPE)),
                ("reference_name", Value::from(lead)),
                ("comment_type", Value::from("Comment")),
            ],
        )?;
        for comment in comments {
            collab::add_comment(
                ctx,
                Prospect::DOCTYPE,
                &doc.base.name,
                "Comment",
                text(&comment, "content"),
            )?;
        }
    }
    let participants = find(
        ctx,
        "Event Participants",
        &[
            ("reference_doctype", Value::from(Lead::DOCTYPE)),
            ("reference_docname", Value::from(lead)),
        ],
    )?;
    for participant in participants {
        let name = text(&participant, "parent").to_string();
        let open = get_row(ctx, "Event", &name)?.is_some_and(|e| text(&e, "status") == "Open");
        if !open {
            continue;
        }
        let mut event: Event = document::get(ctx, &name)?;
        event.event_participants.push(EventParticipants {
            reference_doctype: Some(Prospect::DOCTYPE.into()),
            reference_docname: Some(doc.base.name.clone()),
            ..EventParticipants::default()
        });
        document::save(ctx, &mut event)?;
    }
    Ok(())
}

/// `get_lead_details` untuk form transaksi. Belum: teks alamat (`set_address_details`) dan template pajak
/// (`set_taxes`) yang ada di Accounts.
pub fn get_lead_details(ctx: &mut Ctx<'_>, lead: &str) -> Result<Row> {
    let mut out = Row::new();
    if lead.is_empty() {
        return Ok(out);
    }
    let doc: Lead = document::get(ctx, lead)?;
    permissions::check_doc(ctx, &doc, Perm::Read)?;
    let customer_name = doc.company_name.clone().or_else(|| doc.lead_name.clone());
    for (key, value) in [
        ("territory", doc.territory.clone()),
        ("customer_name", customer_name),
        ("contact_display", doc.lead_name.clone()),
        ("contact_email", doc.email_id.clone()),
        ("contact_mobile", doc.mobile_no.clone()),
        ("contact_phone", doc.phone.clone()),
    ] {
        out.insert(key.into(), value.map_or(Value::Null, Value::from));
    }
    let (address, _) = linked_address_and_contact(ctx, Lead::DOCTYPE, lead)?;
    out.insert(
        "customer_address".into(),
        address.map_or(Value::Null, Value::from),
    );
    Ok(out)
}
