//! Email Campaign (CRM-02-005) dan job `set_email_campaign_status` (CRM-08-005), port
//! `crm/doctype/email_campaign/email_campaign.py`: tanggal akhir dari jadwal Campaign, validasi penerima, dan
//! status.
//!
//! Belum: pengiriman email (`send_email_to_leads_or_contacts`, butuh Email Template dan Communication) dan
//! `unsubscribe_recipient` (DocType Email Unsubscribe belum ada di inti).

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::{Duration, NaiveDate};
use frappe_core::meta::serde_json::Value;
use frappe_core::store;
use frappe_core::{Ctx, Result};

use crate::util::{bold, find, get_row, int, s, text, throw};
use crate::{CampaignEmailSchedule, EmailCampaign};

/// Method Python yang digantikan [`set_email_campaign_status`].
pub const STATUS_JOB: &str = "erpnext.crm.doctype.email_campaign.email_campaign.set_email_campaign_status";

impl Controller for EmailCampaign {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.set_date(ctx)?;
        self.validate_recipient_email(ctx)?;
        self.validate_email_campaign_already_exists(ctx)?;
        if let Some(status) = self.status_for(ctx.now().date()) {
            self.status = Some(status.into());
        }
        Ok(())
    }
}

impl EmailCampaign {
    fn set_date(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let changed = document::has_value_changed(ctx, self, "start_date")?;
        if changed && self.start_date.is_some_and(|d| d < ctx.now().date()) {
            return throw("Start Date cannot be before the current date");
        }
        self.end_date = end_date(ctx, s(&self.campaign_name), self.start_date)?;
        if self.end_date.is_none() {
            return throw(format!(
                "Please set up the Campaign Schedule in the Campaign {}",
                s(&self.campaign_name)
            ));
        }
        Ok(())
    }

    fn validate_recipient_email(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let recipient = s(&self.recipient);
        let campaign_for = s(&self.email_campaign_for);
        if recipient.is_empty() || !matches!(campaign_for, "Lead" | "Contact") {
            return Ok(());
        }
        let Some(row) = get_row(ctx, campaign_for, recipient)? else {
            return Ok(());
        };
        if text(&row, "email_id").is_empty() {
            return throw(match campaign_for {
                "Lead" => format!("Please set an email id for the Lead {}", text(&row, "lead_name")),
                _ => format!(
                    "Please set a primary email ID for the Contact {}",
                    bold(text(&row, "full_name"))
                ),
            });
        }
        if document::previous::<Self>(ctx, self)?.is_none() && int(&row, "unsubscribed") != 0 {
            return throw(format!(
                "{campaign_for} {} has unsubscribed from emails",
                bold(recipient)
            ));
        }
        Ok(())
    }

    fn validate_email_campaign_already_exists(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let filters = [
            ("campaign_name", Value::from(s(&self.campaign_name))),
            ("recipient", Value::from(s(&self.recipient))),
        ];
        let exists = find(ctx, Self::DOCTYPE, &filters)?.iter().any(|r| {
            text(r, "name") != self.base.name && matches!(text(r, "status"), "In Progress" | "Scheduled")
        });
        if exists {
            return throw(format!(
                "The Campaign '{}' already exists for the {} '{}'",
                s(&self.campaign_name),
                s(&self.email_campaign_for),
                s(&self.recipient)
            ));
        }
        Ok(())
    }

    /// `update_status`: `None` bila sudah `Unsubscribed` atau tanggalnya belum lengkap.
    fn status_for(&self, today: NaiveDate) -> Option<&'static str> {
        if s(&self.status) == "Unsubscribed" {
            return None;
        }
        let (start, end) = (self.start_date?, self.end_date?);
        Some(if start > today {
            "Scheduled"
        } else if end >= today {
            "In Progress"
        } else {
            "Completed"
        })
    }
}

/// Tanggal mulai ditambah `send_after_days` terbesar pada jadwal Campaign.
fn end_date(ctx: &mut Ctx<'_>, campaign: &str, start: Option<NaiveDate>) -> Result<Option<NaiveDate>> {
    let longest = find(
        ctx,
        CampaignEmailSchedule::DOCTYPE,
        &[("parent", Value::from(campaign))],
    )?
    .iter()
    .map(|r| int(r, "send_after_days"))
    .max();
    Ok(start
        .zip(longest)
        .map(|(start, days)| start + Duration::days(days)))
}

/// Job `daily_maintenance`: tanggal akhir mengikuti jadwal Campaign terbaru, lalu status diperbarui.
pub fn set_email_campaign_status(ctx: &mut Ctx<'_>) -> Result<()> {
    let today = ctx.now().date();
    for row in find(ctx, EmailCampaign::DOCTYPE, &[])? {
        if text(&row, "status") == "Unsubscribed" {
            continue;
        }
        let name = text(&row, "name").to_string();
        let mut campaign: EmailCampaign = document::get(ctx, &name)?;
        if let Some(end) = end_date(ctx, s(&campaign.campaign_name), campaign.start_date)? {
            if campaign.end_date != Some(end) {
                campaign.end_date = Some(end);
                let value = Value::from(end.to_string());
                store::set_value(ctx.store, EmailCampaign::DOCTYPE, &name, &[("end_date", value)])?;
            }
        }
        if let Some(status) = campaign.status_for(today) {
            if s(&campaign.status) != status {
                let value = Value::from(status);
                store::set_value(ctx.store, EmailCampaign::DOCTYPE, &name, &[("status", value)])?;
            }
        }
    }
    Ok(())
}
