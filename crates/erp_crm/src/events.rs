//! Event dokumen CRM (`doc_events` di `hooks.py`): Event dan Contact (CRM-08-009, CRM-08-011), port
//! `crm/utils.py`.
//!
//! Belum: event Communication (CRM-08-007/008) dan Contact Us Settings (CRM-08-010); DocType-nya belum ada di
//! inti. `link_existing_conversations` (Telephony) tidak dijalankan.

use frappe_core::doctypes::{Event, EventParticipants};
use frappe_core::document;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::Value;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result};

use crate::util::{find, get_row, text};

/// Prospect yang terkait Lead atau Opportunity (`get_linked_prospect`).
pub fn get_linked_prospect(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Option<String>> {
    let parent_of = |ctx: &mut Ctx<'_>, child: &str, field: &str| -> Result<Option<String>> {
        Ok(find(ctx, child, &[(field, Value::from(name))])?
            .first()
            .map(|r| text(r, "parent").to_string()))
    };
    match doctype {
        "Lead" => parent_of(ctx, "Prospect Lead", "lead"),
        "Opportunity" => {
            let Some(row) = get_row(ctx, "Opportunity", name)? else {
                return Ok(None);
            };
            match text(&row, "opportunity_from") {
                "Lead" => parent_of(ctx, "Prospect Opportunity", "opportunity"),
                "Prospect" => Ok(Some(text(&row, "party_name").to_string()).filter(|p| !p.is_empty())),
                _ => Ok(None),
            }
        }
        _ => Ok(None),
    }
}

/// `Event.after_insert`: Prospect dari peserta pertama ikut menjadi peserta.
pub fn link_events_with_prospect(ctx: &mut Ctx<'_>, _doctype: &str, event: &mut Row) -> Result<()> {
    let name = text(event, "name").to_string();
    let Some(first) = event
        .get("event_participants")
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(Value::as_object)
    else {
        return Ok(());
    };
    let (doctype, docname) = (
        text(first, "reference_doctype").to_string(),
        text(first, "reference_docname").to_string(),
    );
    let Some(prospect) = get_linked_prospect(ctx, &doctype, &docname)? else {
        return Ok(());
    };
    let mut doc: Event = document::get(ctx, &name)?;
    doc.event_participants.push(EventParticipants {
        reference_doctype: Some("Prospect".into()),
        reference_docname: Some(prospect),
        ..EventParticipants::default()
    });
    document::save(ctx, &mut doc)
}

/// `Contact.validate`: nomor telepon dan ponsel kontak disalin ke Lead-nya, termasuk yang dikosongkan.
pub fn update_lead_phone_numbers(ctx: &mut Ctx<'_>, _doctype: &str, contact: &mut Row) -> Result<()> {
    let lead = contact
        .get("links")
        .and_then(Value::as_array)
        .and_then(|links| {
            links
                .iter()
                .filter_map(Value::as_object)
                .find(|l| text(l, "link_doctype") == "Lead")
        })
        .map(|l| text(l, "link_name").to_string());
    let Some(lead) = lead else {
        return Ok(());
    };
    let first_number = contact
        .get("phone_nos")
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(Value::as_object)
        .map(|r| text(r, "phone").to_string());
    if first_number.is_none() {
        // Tanpa nomor baru maupun lama, nomor Lead dibiarkan.
        let name = text(contact, "name").to_string();
        let had = !name.is_empty()
            && !find(ctx, "Contact Phone", &[("parent", Value::from(name.as_str()))])?.is_empty();
        if !had {
            return Ok(());
        }
    }
    let (phone, mobile) = (
        text(contact, "phone").to_string(),
        text(contact, "mobile_no").to_string(),
    );
    let (phone, mobile) = match first_number {
        Some(number) if phone.is_empty() && mobile.is_empty() => (number.clone(), number),
        _ => (phone, mobile),
    };
    let Some(current) = get_row(ctx, "Lead", &lead)? else {
        return Ok(());
    };
    if text(&current, "phone") != phone || text(&current, "mobile_no") != mobile {
        store::set_value(
            ctx.store,
            crate::Lead::DOCTYPE,
            &lead,
            &[("phone", Value::from(phone)), ("mobile_no", Value::from(mobile))],
        )?;
    }
    Ok(())
}
