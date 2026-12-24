//! Opportunity (CRM-02-008), port `crm/doctype/opportunity/opportunity.py`, dan job `auto_close_opportunity`
//! (CRM-08-002).
//!
//! Belum: `onload`, `validate_party_specific_items` (Party Specific Item ada di lapisan penjualan),
//! `address_display`, dan salin email Communication. Pemetaan ke dokumen penjualan/pembelian ada di
//! [`crate::mapper`]. Kurs diambil dari `Currency Exchange` terbaru (tanpa API kurs luar).

use erp_support::customer::{default_address, default_contact};
use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::Duration;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::num::flt;
use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

use crate::lead::{update_lead_status, validate_lead_is_enabled};
use crate::util::{
    bold, copy_comments, find, get_row, int, link_open_events, link_open_tasks, opt, s, set_note_authors,
    single_flag, single_int, text, throw, value,
};
use crate::{Lead, Opportunity, Prospect, ProspectOpportunity};

/// `PARTY_DOCTYPES`.
pub const PARTY_DOCTYPES: [&str; 3] = ["Lead", "Customer", "Prospect"];
const PARTY_DERIVED_FIELDS: [&str; 2] = ["territory", "customer_group"];

pub(crate) fn dec(d: Decimal) -> Value {
    Value::from(d.normalize().to_string())
}

fn ov(v: &Option<String>) -> Value {
    v.clone().map_or(Value::Null, Value::from)
}

impl Controller for Opportunity {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let previous = document::previous(ctx, self)?;
        let changed = |field: &str, doc: &Opportunity| -> Result<bool> {
            match &previous {
                None => Ok(true),
                Some(p) => Ok(field_value(p, field)? != field_value(doc, field)?),
            }
        };
        if previous.is_none() && self.opportunity_type.is_none() {
            self.opportunity_type = Some("Sales".into());
        }
        let party_changed = changed("party_name", self)? || changed("opportunity_from", self)?;
        if s(&self.opportunity_from) == "Lead" && self.party_name.is_some() && party_changed {
            validate_lead_is_enabled(ctx, s(&self.party_name), "Opportunity")?;
        }
        self.make_new_lead_if_required(ctx)?;
        if !PARTY_DOCTYPES.contains(&s(&self.opportunity_from)) {
            return throw("Opportunity From must be one of Lead, Customer or Prospect");
        }
        self.validate_item_details(ctx)?;
        self.validate_uom_is_integer(ctx)?;
        self.validate_cust_name(ctx)?;
        self.validate_party(ctx)?;
        let party_changed = changed("party_name", self)? || changed("opportunity_from", self)?;
        self.set_party_address_and_contact(ctx, previous.as_ref())?;
        self.validate_party_contact_and_address(ctx, party_changed, previous.as_ref())?;
        if let Some(p) = previous.as_ref().filter(|_| party_changed) {
            self.refresh_party_fields(ctx, p)?;
        }
        self.map_party_fields(ctx)?;
        for (i, item) in self.items.iter().enumerate() {
            if item.qty <= Decimal::ZERO {
                return throw(format!(
                    "Row #{}: Quantity must be greater than 0 for Item {}",
                    i + 1,
                    s(&item.item_code)
                ));
            }
        }
        let status_changed = changed("status", self)?;
        if let Some(p) = previous.as_ref().filter(|_| status_changed) {
            validate_status_against_quotations(s(&self.status), quotation_status(ctx, &self.base.name)?)?;
            if s(&p.status) == "Lost" {
                self.lost_reasons.clear();
                self.order_lost_reason = None;
            }
        }
        if status_changed {
            self.lost_on = (s(&self.status) == "Lost").then(|| ctx.now().date());
        }
        self.set_exchange_rate(ctx, previous.as_ref())?;
        let leads = if s(&self.opportunity_from) == "Lead" && self.party_name.is_some() {
            vec![s(&self.party_name).to_string()]
        } else {
            Vec::new()
        };
        let notes = previous.as_ref().map(|p| p.notes.clone());
        set_note_authors(ctx, &mut self.notes, notes.as_deref(), &leads)?;
        if s(&self.title).is_empty() {
            self.title = self.customer_name.clone();
        }
        self.calculate_totals();
        Ok(())
    }

    fn after_insert(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if s(&self.opportunity_from) == "Lead" {
            update_lead_status(ctx, s(&self.party_name))?;
        }
        let from = s(&self.opportunity_from).to_string();
        let party = s(&self.party_name).to_string();
        let source = (from.as_str(), party.as_str());
        let target = (Opportunity::DOCTYPE, self.base.name.as_str());
        if from == "Lead" {
            link_open_tasks(ctx, source, target)?;
            link_open_events(ctx, source, target)?;
        }
        // carry_forward_communication (email Communication belum ada di inti)
        if (from == "Lead" || from == "Prospect")
            && single_flag(ctx, "CRM Settings", "carry_forward_communication_and_comments")?
        {
            copy_comments(ctx, source, target)?;
        }
        Ok(())
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.update_prospect(ctx)?;
        if document::has_value_changed(ctx, self, "status")? {
            self.update_lead_status(ctx)?;
        }
        Ok(())
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if ctx.registry.has(ProspectOpportunity::DOCTYPE) {
            ctx.store.delete(
                ProspectOpportunity::DOCTYPE,
                &[("opportunity", Value::from(self.base.name.as_str()))],
            )?;
        }
        Ok(())
    }

    fn after_delete(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.update_lead_status(ctx)
    }
}

fn field_value(doc: &Opportunity, field: &str) -> Result<Value> {
    Ok(serde_json::to_value(doc)?
        .get(field)
        .cloned()
        .unwrap_or(Value::Null))
}

/// `validate_status_against_quotations`.
fn validate_status_against_quotations(status: &str, quotation_status: Option<&str>) -> Result<()> {
    if status == "Lost" && quotation_status.is_some() {
        return throw("Cannot declare as Lost because an active Quotation exists.");
    }
    if matches!(status, "Quotation" | "Converted") && Some(status) != quotation_status {
        return throw(format!(
            "Status {} is set from the Opportunity's Quotations",
            bold(status)
        ));
    }
    if quotation_status == Some("Converted") && status != "Converted" {
        return throw("Status cannot be changed because an ordered Quotation exists.");
    }
    Ok(())
}

/// Quotation tersubmit yang dibuat dari Opportunity ini (di header atau di item).
fn linked_quotations(ctx: &mut Ctx<'_>, opportunity: &str) -> Result<Vec<Row>> {
    if opportunity.is_empty() || !ctx.registry.has("Quotation") {
        return Ok(Vec::new());
    }
    let mut names: Vec<String> = find(
        ctx,
        "Quotation Item",
        &[("prevdoc_docname", Value::from(opportunity))],
    )?
    .iter()
    .map(|r| text(r, "parent").to_string())
    .collect();
    let mut out = Vec::new();
    for q in ctx.store.find("Quotation", &[("docstatus", Value::from(1))])? {
        let name = text(&q, "name").to_string();
        if text(&q, "opportunity") == opportunity || names.contains(&name) {
            names.retain(|n| *n != name);
            out.push(q);
        }
    }
    Ok(out)
}

/// `has_active_quotation`.
pub fn has_active_quotation(ctx: &mut Ctx<'_>, opportunity: &str) -> Result<bool> {
    Ok(linked_quotations(ctx, opportunity)?
        .iter()
        .any(|q| int(q, "is_active") == 1 && !matches!(text(q, "status"), "Lost" | "Cancelled" | "Expired")))
}

/// `has_ordered_quotation`.
pub fn has_ordered_quotation(ctx: &mut Ctx<'_>, opportunity: &str) -> Result<bool> {
    Ok(linked_quotations(ctx, opportunity)?
        .iter()
        .any(|q| matches!(text(q, "status"), "Ordered" | "Partially Ordered")))
}

fn quotation_status(ctx: &mut Ctx<'_>, opportunity: &str) -> Result<Option<&'static str>> {
    if has_ordered_quotation(ctx, opportunity)? {
        return Ok(Some("Converted"));
    }
    if has_active_quotation(ctx, opportunity)? {
        return Ok(Some("Quotation"));
    }
    Ok(None)
}

/// `get_party_prospect`.
pub(crate) fn party_prospect(ctx: &mut Ctx<'_>, from: &str, party: &str) -> Result<Option<String>> {
    match from {
        "Prospect" => Ok(opt(party)),
        "Lead" if !party.is_empty() => Ok(opt(&value(
            ctx,
            "Prospect Lead",
            &[("lead", Value::from(party))],
            "parent",
        )?)),
        _ => Ok(None),
    }
}

impl Opportunity {
    fn update_lead_status(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if s(&self.opportunity_from) == "Lead" && get_row(ctx, Lead::DOCTYPE, s(&self.party_name))?.is_some()
        {
            update_lead_status(ctx, s(&self.party_name))?;
        }
        Ok(())
    }

    /// `make_new_lead_if_required`: pihak dari email kontak (Customer lewat Contact, Lead, atau Lead baru).
    fn make_new_lead_if_required(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let email = s(&self.contact_email).to_string();
        if self.party_name.is_some() || email.is_empty() {
            return Ok(());
        }
        for contact in find(ctx, "Contact", &[("email_id", Value::from(email.as_str()))])? {
            let customer = value(
                ctx,
                "Dynamic Link",
                &[
                    ("parenttype", Value::from("Contact")),
                    ("parent", Value::from(text(&contact, "name"))),
                    ("link_doctype", Value::from("Customer")),
                ],
                "link_name",
            )?;
            if !customer.is_empty() {
                self.party_name = Some(customer);
                self.opportunity_from = Some("Customer".into());
                return Ok(());
            }
        }
        let mut lead_name = value(
            ctx,
            Lead::DOCTYPE,
            &[("email_id", Value::from(email.as_str()))],
            "name",
        )?;
        if lead_name.is_empty() {
            let mut sender = frappe_core::collab::fullname(ctx, &email)?;
            if sender == email {
                sender = String::new();
            }
            if sender.is_empty() {
                if let Some((local, _)) = email.split_once('@') {
                    for part in local.split('.') {
                        let mut chars = part.chars();
                        if let Some(first) = chars.next() {
                            sender.extend(first.to_uppercase());
                            sender.push_str(&chars.as_str().to_lowercase());
                        }
                        sender.push(' ');
                    }
                }
            }
            let mut lead: Lead = document::new_doc(ctx)?;
            lead.email_id = Some(email.clone());
            lead.lead_name = Some(if sender.is_empty() {
                "Unknown".into()
            } else {
                sender
            });
            ctx.with_flags(
                |f| f.ignore_permissions = true,
                |ctx| document::insert(ctx, &mut lead),
            )?;
            lead_name = lead.base.name;
        }
        self.opportunity_from = Some("Lead".into());
        self.party_name = Some(lead_name);
        Ok(())
    }

    fn validate_item_details(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        for d in &mut self.items {
            let Some(item) = get_row(ctx, "Item", s(&d.item_code))? else {
                continue;
            };
            for (target, source) in [
                (&mut d.item_name, "item_name"),
                (&mut d.description, "description"),
                (&mut d.item_group, "item_group"),
                (&mut d.brand, "brand"),
                (&mut d.uom, "stock_uom"),
            ] {
                if s(target).is_empty() {
                    *target = opt(text(&item, source));
                }
            }
        }
        Ok(())
    }

    fn validate_cust_name(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let party = s(&self.party_name).to_string();
        if party.is_empty() {
            return Ok(());
        }
        match s(&self.opportunity_from) {
            "Customer" => {
                self.customer_name =
                    get_row(ctx, "Customer", &party)?.and_then(|r| opt(text(&r, "customer_name")));
            }
            "Lead" => {
                let mut name = value(
                    ctx,
                    "Prospect Lead",
                    &[("lead", Value::from(party.as_str()))],
                    "parent",
                )?;
                if name.is_empty() {
                    if let Some(lead) = get_row(ctx, Lead::DOCTYPE, &party)? {
                        name = opt(text(&lead, "company_name"))
                            .unwrap_or_else(|| text(&lead, "lead_name").to_string());
                    }
                }
                self.customer_name = opt(&name);
            }
            "Prospect" => self.customer_name = Some(party),
            _ => {}
        }
        Ok(())
    }

    /// `validate_party_frozen_disabled` untuk Customer.
    fn validate_party(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if s(&self.opportunity_from) != "Customer" {
            return Ok(());
        }
        let party = s(&self.party_name);
        if let Some(customer) = get_row(ctx, "Customer", party)? {
            if int(&customer, "disabled") != 0 {
                return Err(Error::validation_kind(
                    "PartyDisabled",
                    format!("Customer {} is disabled", bold(party)),
                ));
            }
            if int(&customer, "is_frozen") != 0 {
                return Err(Error::validation_kind(
                    "PartyFrozen",
                    format!("Customer {} is frozen", bold(party)),
                ));
            }
        }
        Ok(())
    }

    /// `validate_uom_is_integer("uom", "qty")`.
    fn validate_uom_is_integer(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for (i, item) in self.items.iter().enumerate() {
            let uom = s(&item.uom);
            if uom.is_empty() || item.qty.fract().is_zero() {
                continue;
            }
            let whole = get_row(ctx, "UOM", uom)?.is_some_and(|row| int(&row, "must_be_whole_number") != 0);
            if whole {
                return throw(format!(
                    "Row {}: Quantity ({}) cannot be a fraction. To allow this, disable {} in UOM {}.",
                    i + 1,
                    item.qty.normalize(),
                    bold("Must be Whole Number"),
                    bold(uom)
                ));
            }
        }
        Ok(())
    }

    /// `set_party_address_and_contact`: alamat dan kontak bawaan pihak, lalu detail kontak. `address_display`
    /// belum (template alamat).
    fn set_party_address_and_contact(
        &mut self,
        ctx: &mut Ctx<'_>,
        previous: Option<&Opportunity>,
    ) -> Result<()> {
        let from = s(&self.opportunity_from).to_string();
        let party = s(&self.party_name).to_string();
        let source = (from.as_str(), party.as_str());
        // nilai dianggap tidak dikirim bila kosong atau sama dengan yang tersimpan
        let unsent = |current: &Option<String>, old: Option<&Option<String>>| {
            s(current).is_empty() || old.is_some_and(|o| s(o) == s(current))
        };
        if !party.is_empty() && previous.is_none_or(|p| s(&p.party_name) != party) {
            if unsent(&self.customer_address, previous.map(|p| &p.customer_address)) {
                self.customer_address = default_address(ctx, source)?;
            }
            if unsent(&self.contact_person, previous.map(|p| &p.contact_person)) {
                self.contact_person = default_contact(ctx, source)?;
            }
        }
        let person = s(&self.contact_person).to_string();
        let changed = previous.map_or(!person.is_empty(), |p| s(&p.contact_person) != person);
        if !changed {
            return Ok(());
        }
        let row = get_row(ctx, "Contact", &person)?.unwrap_or_default();
        if unsent(&self.contact_display, previous.map(|p| &p.contact_display)) {
            self.contact_display = opt(text(&row, "full_name"));
        }
        if unsent(&self.contact_mobile, previous.map(|p| &p.contact_mobile)) {
            self.contact_mobile = opt(text(&row, "mobile_no"));
        }
        if unsent(&self.contact_email, previous.map(|p| &p.contact_email)) {
            self.contact_email = opt(text(&row, "email_id"));
        }
        Ok(())
    }

    fn validate_party_contact_and_address(
        &self,
        ctx: &mut Ctx<'_>,
        party_changed: bool,
        previous: Option<&Opportunity>,
    ) -> Result<()> {
        let party = s(&self.party_name);
        if party.is_empty() {
            return Ok(());
        }
        for (value_, old, doctype) in [
            (
                &self.contact_person,
                previous.map(|p| &p.contact_person),
                "Contact",
            ),
            (
                &self.customer_address,
                previous.map(|p| &p.customer_address),
                "Address",
            ),
        ] {
            let name = s(value_);
            let field_changed = old.is_none_or(|o| s(o) != name);
            if name.is_empty() || !(field_changed || party_changed) {
                continue;
            }
            let linked = !find(
                ctx,
                "Dynamic Link",
                &[
                    ("parenttype", Value::from(doctype)),
                    ("parent", Value::from(name)),
                    ("link_doctype", Value::from(s(&self.opportunity_from))),
                    ("link_name", Value::from(party)),
                ],
            )?
            .is_empty();
            if !linked {
                return throw(format!(
                    "{doctype} {} is not linked to {} {}",
                    bold(name),
                    s(&self.opportunity_from),
                    bold(party)
                ));
            }
        }
        Ok(())
    }

    /// `refresh_party_fields`: judul dan field pihak yang masih berisi nilai pihak lama diganti.
    fn refresh_party_fields(&mut self, ctx: &mut Ctx<'_>, previous: &Opportunity) -> Result<()> {
        if self.title == previous.title && self.title == previous.customer_name {
            self.title = self.customer_name.clone();
        }
        let from = s(&self.opportunity_from).to_string();
        let has_field = |ctx: &Ctx<'_>, f: &str| ctx.doctype(&from).is_ok_and(|m| m.field(f).is_some());
        let old_party =
            get_row(ctx, s(&previous.opportunity_from), s(&previous.party_name))?.unwrap_or_default();
        let new_party = get_row(ctx, &from, s(&self.party_name))?.unwrap_or_default();
        for field in PARTY_DERIVED_FIELDS {
            if !has_field(&*ctx, field) {
                continue;
            }
            let (current, before) = match field {
                "territory" => (&mut self.territory, &previous.territory),
                _ => (&mut self.customer_group, &previous.customer_group),
            };
            if s(current) == s(before) && s(current) == text(&old_party, field) {
                *current = opt(text(&new_party, field));
            }
        }
        Ok(())
    }

    /// `map_fields`: kolom kosong diisi dari field standar pihak yang bernama sama.
    fn map_party_fields(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let from = s(&self.opportunity_from).to_string();
        let Some(party) = get_row(ctx, &from, s(&self.party_name))? else {
            return Ok(());
        };
        let party_meta = ctx.doctype(&from)?;
        let meta = ctx.doctype(Self::DOCTYPE)?;
        let Value::Object(mut row) = serde_json::to_value(&*self)? else {
            return Ok(());
        };
        let mut changed = false;
        for f in meta.value_fields().filter(|f| !f.fieldtype.is_table()) {
            let empty = row
                .get(&f.fieldname)
                .is_none_or(|v| v.is_null() || v.as_i64() == Some(0) || matches!(v.as_str(), Some("" | "0")));
            let standard = party_meta
                .field(&f.fieldname)
                .is_some_and(|pf| pf.fieldtype.stores_value() && !pf.fieldtype.is_table());
            if !empty || !standard {
                continue;
            }
            if let Some(v) = party.get(&f.fieldname).filter(|v| !v.is_null()) {
                row.insert(f.fieldname.clone(), v.clone());
                changed = true;
            }
        }
        if changed {
            *self = serde_json::from_value(Value::Object(row))?;
        }
        Ok(())
    }

    fn set_exchange_rate(&mut self, ctx: &mut Ctx<'_>, previous: Option<&Opportunity>) -> Result<()> {
        let company_currency = get_row(ctx, "Company", s(&self.company))?
            .map(|r| text(&r, "default_currency").to_string())
            .unwrap_or_default();
        if !company_currency.is_empty() && s(&self.currency) == company_currency {
            self.conversion_rate = Decimal::ONE;
            return Ok(());
        }
        let currency_alone = previous
            .is_some_and(|p| p.currency != self.currency && p.conversion_rate == self.conversion_rate);
        if company_currency.is_empty()
            || self.currency.is_none()
            || !(self.conversion_rate.is_zero() || self.conversion_rate == Decimal::ONE || currency_alone)
        {
            return Ok(());
        }
        let date = self
            .transaction_date
            .unwrap_or_else(|| ctx.now().date())
            .to_string();
        let mut rates: Vec<Row> = find(
            ctx,
            "Currency Exchange",
            &[
                ("from_currency", Value::from(s(&self.currency))),
                ("to_currency", Value::from(company_currency.as_str())),
            ],
        )?
        .into_iter()
        .filter(|r| text(r, "date") <= date.as_str() && int(r, "for_selling") != 0)
        .collect();
        rates.sort_by(|a, b| text(b, "date").cmp(text(a, "date")));
        if let Some(rate) = rates.first() {
            self.conversion_rate = rate.get("exchange_rate").map_or(Decimal::ZERO, flt);
        }
        Ok(())
    }

    fn calculate_totals(&mut self) {
        let (mut total, mut base_total) = (Decimal::ZERO, Decimal::ZERO);
        let rate = self.conversion_rate;
        for item in &mut self.items {
            item.amount = item.rate * item.qty;
            item.base_rate = rate * item.rate;
            item.base_amount = rate * item.amount;
            total += item.amount;
            base_total += item.base_amount;
        }
        self.total = total;
        self.base_total = base_total;
        self.base_opportunity_amount = self.opportunity_amount * rate;
    }

    fn update_prospect(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let prospect = party_prospect(ctx, s(&self.opportunity_from), s(&self.party_name))?;
        if let Some(previous) = document::previous(ctx, self)? {
            let old = party_prospect(ctx, s(&previous.opportunity_from), s(&previous.party_name))?;
            if old.is_some() && old != prospect {
                ctx.store.delete(
                    ProspectOpportunity::DOCTYPE,
                    &[
                        ("opportunity", Value::from(self.base.name.as_str())),
                        ("parenttype", Value::from("Prospect")),
                        ("parent", Value::from(old.as_deref().unwrap_or(""))),
                    ],
                )?;
            }
        }
        let Some(prospect) = prospect else {
            return Ok(());
        };
        let mut doc: Prospect = document::get(ctx, &prospect)?;
        let row = ProspectOpportunity {
            opportunity: Some(self.base.name.clone()),
            amount: self.opportunity_amount,
            stage: self.sales_stage.clone(),
            deal_owner: self.opportunity_owner.clone(),
            probability: self.probability,
            expected_closing: self.expected_closing,
            currency: self.currency.clone(),
            contact_person: self.contact_person.clone(),
            ..ProspectOpportunity::default()
        };
        let existing: Vec<String> = doc
            .opportunities
            .iter()
            .filter(|d| s(&d.opportunity) == self.base.name)
            .map(|d| d.base.name.clone())
            .collect();
        for name in &existing {
            store::set_value(
                ctx.store,
                ProspectOpportunity::DOCTYPE,
                name,
                &[
                    ("opportunity", Value::from(self.base.name.as_str())),
                    ("amount", dec(row.amount)),
                    ("stage", ov(&row.stage)),
                    ("deal_owner", ov(&row.deal_owner)),
                    ("probability", dec(row.probability)),
                    (
                        "expected_closing",
                        row.expected_closing
                            .map_or(Value::Null, |d| Value::from(d.to_string())),
                    ),
                    ("currency", ov(&row.currency)),
                    ("contact_person", ov(&row.contact_person)),
                ],
            )?;
        }
        if existing.is_empty() {
            doc.opportunities.push(row);
            ctx.with_flags(
                |f| {
                    f.ignore_permissions = true;
                    f.ignore_mandatory = true;
                },
                |ctx| document::save(ctx, &mut doc),
            )?;
        }
        Ok(())
    }
}

/// `declare_enquiry_lost`: tandai Lost dengan alasan dan pesaing, kecuali ada Quotation aktif.
pub fn declare_enquiry_lost(
    ctx: &mut Ctx<'_>,
    name: &str,
    lost_reasons: &[&str],
    competitors: &[&str],
    detailed_reason: Option<&str>,
) -> Result<Opportunity> {
    let mut doc: Opportunity = document::get(ctx, name)?;
    if has_active_quotation(ctx, name)? {
        return throw("Cannot declare as Lost because an active Quotation exists.");
    }
    if lost_reasons.is_empty() {
        return throw("Please select at least one Lost Reason");
    }
    doc.status = Some("Lost".into());
    doc.lost_reasons = lost_reasons
        .iter()
        .map(|r| crate::OpportunityLostReasonDetail {
            lost_reason: Some((*r).to_string()),
            ..Default::default()
        })
        .collect();
    doc.competitors = competitors
        .iter()
        .map(|c| crate::CompetitorDetail {
            competitor: Some((*c).to_string()),
            ..Default::default()
        })
        .collect();
    if let Some(reason) = detailed_reason {
        doc.order_lost_reason = Some(reason.to_string());
    }
    document::save(ctx, &mut doc)?;
    Ok(doc)
}

/// `set_multiple_status`.
pub fn set_multiple_status(ctx: &mut Ctx<'_>, names: &[&str], status: &str) -> Result<()> {
    for name in names {
        let mut doc: Opportunity = document::get(ctx, name)?;
        doc.status = Some(status.to_string());
        document::save(ctx, &mut doc)?;
    }
    Ok(())
}

/// Method Python yang digantikan [`auto_close_opportunity`].
pub const AUTO_CLOSE_JOB: &str = "erpnext.crm.doctype.opportunity.opportunity.auto_close_opportunity";

/// `auto_close_opportunity`: Opportunity `Replied` yang tidak berubah selama `close_opportunity_after_days`
/// (CRM Settings) menjadi `Closed`.
pub fn auto_close_opportunity(ctx: &mut Ctx<'_>) -> Result<()> {
    let days = single_int(ctx, "CRM Settings", "close_opportunity_after_days")?;
    let limit = (ctx.now() - Duration::days(days))
        .format("%Y-%m-%d %H:%M:%S%.6f")
        .to_string();
    let query = ListQuery::filtered(vec![
        Filter::eq("status", "Replied"),
        Filter::new("modified", "<", limit),
    ]);
    for row in query::get_all(ctx, Opportunity::DOCTYPE, &query)? {
        store::set_value(
            ctx.store,
            Opportunity::DOCTYPE,
            text(&row, "name"),
            &[("status", Value::from("Closed"))],
        )?;
    }
    Ok(())
}
