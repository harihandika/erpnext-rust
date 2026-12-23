//! Prospect (CRM-02-011), port `crm/doctype/prospect/prospect.py`, dan pemetaan Prospect -> Opportunity
//! (CRM-06-009).
//!
//! Belum: `onload`, salin komentar/komunikasi/Event dari Lead dan Opportunity saat insert, `make_customer`
//! (Customer ada di lapisan di atas modul ini).

use frappe_core::doctypes::{Address, Contact, DynamicLink};
use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::permissions::{self, Perm};
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Result, defaults};

use crate::util::{
    bold, can, copy_comments, find, link_open_events, map_fields, s, set_note_authors, single_flag, text,
    throw,
};
use crate::{Opportunity, Prospect};

impl Controller for Prospect {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.validate_leads(ctx)?;
        let leads: Vec<String> = self
            .leads
            .iter()
            .filter_map(|r| r.lead.clone())
            .filter(|l| !l.is_empty())
            .collect();
        let previous = document::previous(ctx, self)?.map(|p| p.notes);
        set_note_authors(ctx, &mut self.notes, previous.as_deref(), &leads)
    }

    fn after_insert(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let carry = single_flag(ctx, "CRM Settings", "carry_forward_communication_and_comments")?;
        let leads = self.leads.iter().filter_map(|r| Some(("Lead", r.lead.clone()?)));
        let opportunities = self
            .opportunities
            .iter()
            .filter_map(|r| Some(("Opportunity", r.opportunity.clone()?)));
        let sources: Vec<(&str, String)> = leads.chain(opportunities).collect();
        let target = (Prospect::DOCTYPE, self.base.name.as_str());
        for (doctype, name) in sources {
            let source = (doctype, name.as_str());
            if carry {
                copy_comments(ctx, source, target)?;
            }
            link_open_events(ctx, source, target)?;
        }
        Ok(())
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.link_with_lead_contact_and_address(ctx)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        delete_contact_and_address(ctx, Self::DOCTYPE, &self.base.name)
    }
}

impl Prospect {
    fn validate_leads(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let leads: Vec<&str> = self.leads.iter().map(|r| s(&r.lead)).collect();
        for (i, lead) in leads.iter().enumerate() {
            if leads[..i].contains(lead) {
                continue;
            }
            if leads.iter().filter(|l| *l == lead).count() > 1 {
                return throw(format!("Lead {} is added more than once", bold(lead)));
            }
            let other = find(ctx, "Prospect Lead", &[("lead", Value::from(*lead))])?
                .into_iter()
                .map(|r| text(&r, "parent").to_string())
                .find(|p| *p != self.base.name);
            if let Some(other) = other {
                let readable = can(ctx, Self::DOCTYPE, Perm::Read, &other)?;
                return throw(if readable {
                    format!("Lead {} is already in Prospect {}", bold(lead), bold(&other))
                } else {
                    format!("Lead {} is already in another Prospect", bold(lead))
                });
            }
        }
        Ok(())
    }

    /// Kontak dan alamat Lead anggota ikut ditautkan ke Prospect ini.
    fn link_with_lead_contact_and_address(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut lead_links: Vec<(String, String)> = Vec::new();
        for lead in self.leads.iter().map(|r| s(&r.lead)) {
            for row in find(
                ctx,
                DynamicLink::DOCTYPE,
                &[
                    ("link_doctype", Value::from("Lead")),
                    ("link_name", Value::from(lead)),
                ],
            )? {
                let key = (
                    text(&row, "parenttype").to_string(),
                    text(&row, "parent").to_string(),
                );
                if !lead_links.contains(&key) {
                    lead_links.push(key);
                }
            }
        }
        let mut linked: Vec<(String, String)> = find(
            ctx,
            DynamicLink::DOCTYPE,
            &[
                ("link_doctype", Value::from(Self::DOCTYPE)),
                ("link_name", Value::from(self.base.name.as_str())),
                ("parentfield", Value::from("links")),
            ],
        )?
        .iter()
        .map(|r| (text(r, "parenttype").to_string(), text(r, "parent").to_string()))
        .collect();
        for key in lead_links {
            if linked.contains(&key) {
                continue;
            }
            let link = DynamicLink {
                link_doctype: Some(Self::DOCTYPE.into()),
                link_name: Some(self.base.name.clone()),
                ..DynamicLink::default()
            };
            ctx.with_flags(
                |f| f.ignore_permissions = true,
                |ctx| match key.0.as_str() {
                    "Contact" => {
                        let mut doc: Contact = document::get(ctx, &key.1)?;
                        doc.links.push(link);
                        document::save(ctx, &mut doc)
                    }
                    "Address" => {
                        let mut doc: Address = document::get(ctx, &key.1)?;
                        doc.links.push(link);
                        document::save(ctx, &mut doc)
                    }
                    _ => Ok(()),
                },
            )?;
            linked.push(key);
        }
        Ok(())
    }
}

/// `frappe.contacts.address_and_contact.delete_contact_and_address`: Contact/Address yang hanya tertaut ke
/// dokumen ini dihapus, yang lain dilepas tautannya (tanpa cek permission).
pub fn delete_contact_and_address(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<()> {
    for parenttype in ["Contact", "Address"] {
        let links = find(
            ctx,
            DynamicLink::DOCTYPE,
            &[
                ("parenttype", Value::from(parenttype)),
                ("link_doctype", Value::from(doctype)),
                ("link_name", Value::from(name)),
            ],
        )?;
        let mut parents: Vec<String> = links.iter().map(|r| text(r, "parent").to_string()).collect();
        parents.dedup();
        for parent in parents {
            ctx.with_flags(
                |f| f.ignore_permissions = true,
                |ctx| unlink_or_delete(ctx, parenttype, &parent, doctype, name),
            )?;
        }
    }
    Ok(())
}

fn unlink_or_delete(
    ctx: &mut Ctx<'_>,
    parenttype: &str,
    parent: &str,
    doctype: &str,
    name: &str,
) -> Result<()> {
    let keep = |l: &DynamicLink| !(s(&l.link_doctype) == doctype && s(&l.link_name) == name);
    if parenttype == "Contact" {
        let mut doc: Contact = document::get(ctx, parent)?;
        if doc.links.len() <= 1 {
            return document::delete::<Contact>(ctx, parent);
        }
        doc.links.retain(keep);
        return document::save(ctx, &mut doc);
    }
    let mut doc: Address = document::get(ctx, parent)?;
    if doc.links.len() <= 1 {
        return document::delete::<Address>(ctx, parent);
    }
    doc.links.retain(keep);
    document::save(ctx, &mut doc)
}

/// `make_opportunity` (Prospect -> Opportunity): Opportunity baru yang belum disimpan.
pub fn make_opportunity(ctx: &mut Ctx<'_>, prospect: &str) -> Result<Opportunity> {
    let meta = ctx.doctype(Prospect::DOCTYPE)?;
    let source =
        document::load(ctx, meta, prospect)?.ok_or_else(|| Error::not_found("Prospect", prospect))?;
    permissions::check(ctx, Prospect::DOCTYPE, Perm::Read, Some(&source))?;
    let mut target = match serde_json::to_value(document::new_doc::<Opportunity>(ctx)?)? {
        Value::Object(row) => row,
        _ => Row::new(),
    };
    map_fields(
        ctx,
        Prospect::DOCTYPE,
        &source,
        &mut target,
        Opportunity::DOCTYPE,
        &[("name", "party_name"), ("prospect_owner", "opportunity_owner")],
    )?;
    let mut opportunity: Opportunity = serde_json::from_value(Value::Object(target))?;
    opportunity.opportunity_from = Some(Prospect::DOCTYPE.into());
    opportunity.customer_name = source
        .get("company_name")
        .and_then(Value::as_str)
        .map(str::to_string);
    let group = text(&source, "customer_group").to_string();
    opportunity.customer_group = if group.is_empty() {
        defaults::get_default(ctx, "Customer Group", "__default")?
    } else {
        Some(group)
    };
    Ok(opportunity)
}

/// `get_opportunities`: Opportunity milik Prospect yang boleh dibaca pengguna.
pub fn get_opportunities(ctx: &mut Ctx<'_>, prospect: &str) -> Result<Vec<Row>> {
    use frappe_core::query::{self, Filter, ListQuery};
    let query = ListQuery::filtered(vec![
        Filter::eq("opportunity_from", "Prospect"),
        Filter::eq("party_name", prospect),
    ])
    .fields(&[
        "opportunity_owner",
        "sales_stage",
        "status",
        "expected_closing",
        "probability",
        "opportunity_amount",
        "currency",
        "contact_person",
        "contact_email",
        "contact_mobile",
        "creation",
        "name",
    ]);
    query::get_list(ctx, Opportunity::DOCTYPE, &query)
}
