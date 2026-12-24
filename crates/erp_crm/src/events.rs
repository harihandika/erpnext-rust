//! Event dokumen CRM (`doc_events` di `hooks.py`): Event, Contact, Communication, Contact Us Settings, dan Email
//! Unsubscribe (CRM-08-007..012), port `crm/utils.py` dan `email_campaign.unsubscribe_recipient`.
//!
//! Communication, Contact Us Settings, dan Email Unsubscribe belum ada di inti: handler-nya baru berjalan setelah
//! DocType itu terdaftar. `link_existing_conversations` (Telephony) tidak dijalankan.

use frappe_core::doctypes::{Event, EventParticipants};
use frappe_core::document;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::Value;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result, single};

use crate::util::{find, get_row, int, single_flag, text};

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

/// `Communication.after_insert`: Prospect dari Lead/Opportunity yang dirujuk ditambahkan ke linimasa.
pub fn link_communications_with_prospect(
    ctx: &mut Ctx<'_>,
    _doctype: &str,
    communication: &mut Row,
) -> Result<()> {
    let reference = text(communication, "reference_doctype").to_string();
    let docname = text(communication, "reference_name").to_string();
    let Some(prospect) = get_linked_prospect(ctx, &reference, &docname)? else {
        return Ok(());
    };
    let links = communication
        .get("timeline_links")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let already = links
        .iter()
        .filter_map(Value::as_object)
        .any(|l| text(l, "link_doctype") == "Prospect" && text(l, "link_name") == prospect);
    if already || !ctx.registry.has("Communication Link") {
        return Ok(());
    }
    let parent = text(communication, "name").to_string();
    let now = ctx.now().format("%Y-%m-%d %H:%M:%S%.6f").to_string();
    let mut row = Row::new();
    for (key, value) in [
        ("name", Value::from(format!("{parent}-prospect-{prospect}"))),
        ("parent", Value::from(parent.as_str())),
        ("parenttype", Value::from("Communication")),
        ("parentfield", Value::from("timeline_links")),
        ("idx", Value::from(links.len() as u64 + 1)),
        ("docstatus", Value::from(0)),
        ("owner", Value::from(ctx.user.as_str())),
        ("modified_by", Value::from(ctx.user.as_str())),
        ("creation", Value::from(now.as_str())),
        ("modified", Value::from(now.as_str())),
        ("link_doctype", Value::from("Prospect")),
        ("link_name", Value::from(prospect.as_str())),
    ] {
        row.insert(key.into(), value);
    }
    ctx.store.insert("Communication Link", row.clone())?;
    let mut links = links;
    links.push(Value::Object(row));
    communication.insert("timeline_links".into(), Value::Array(links));
    Ok(())
}

/// `Communication.after_insert`: balasan yang diterima memperbarui `modified` Lead/Opportunity (CRM Settings).
pub fn update_modified_timestamp(ctx: &mut Ctx<'_>, _doctype: &str, communication: &mut Row) -> Result<()> {
    let reference = text(communication, "reference_doctype").to_string();
    let docname = text(communication, "reference_name").to_string();
    if !matches!(reference.as_str(), "Lead" | "Opportunity")
        || text(communication, "sent_or_received") != "Received"
        || get_row(ctx, &reference, &docname)?.is_none()
        || !single_flag(ctx, "CRM Settings", "update_timestamp_on_new_communication")?
    {
        return Ok(());
    }
    let now = ctx.now().format("%Y-%m-%d %H:%M:%S%.6f").to_string();
    store::set_value(ctx.store, &reference, &docname, &[("modified", Value::from(now))])
}

/// `Contact Us Settings.on_update`: formulir kontak dimatikan berarti Opportunity tidak lagi dibuat darinya.
pub fn disable_opportunity_creation(ctx: &mut Ctx<'_>, _doctype: &str, settings: &mut Row) -> Result<()> {
    if int(settings, "is_disabled") == 0 {
        return Ok(());
    }
    single::set_value(
        ctx,
        "CRM Settings",
        &[("enable_opportunity_creation_from_contact_us", Value::from(0))],
    )
}

/// `Email Unsubscribe.after_insert`: penerima Email Campaign berhenti berlangganan.
pub fn unsubscribe_recipient(ctx: &mut Ctx<'_>, _doctype: &str, unsubscribe: &mut Row) -> Result<()> {
    if text(unsubscribe, "reference_doctype") != "Email Campaign" {
        return Ok(());
    }
    let name = text(unsubscribe, "reference_name").to_string();
    let Some(campaign) = get_row(ctx, "Email Campaign", &name)? else {
        return Ok(());
    };
    if text(&campaign, "email_campaign_for") != "Email Group" {
        return store::set_value(
            ctx.store,
            "Email Campaign",
            &name,
            &[("status", Value::from("Unsubscribed"))],
        );
    }
    let email = text(unsubscribe, "email").to_string();
    if email.is_empty() {
        return Ok(());
    }
    let members = find(
        ctx,
        "Email Group Member",
        &[
            ("email_group", Value::from(text(&campaign, "recipient"))),
            ("email", Value::from(email.as_str())),
        ],
    )?;
    for member in members {
        store::set_value(
            ctx.store,
            "Email Group Member",
            text(&member, "name"),
            &[("unsubscribed", Value::from(1))],
        )?;
    }
    Ok(())
}
