//! Campaign (CRM-02-002) dan CRM Settings (CRM-03-002). Port `crm/doctype/campaign/campaign.py` dan
//! `crm_settings/crm_settings.py`.
//!
//! Campaign dicerminkan ke UTM Campaign bernama sama. Field `crm_campaign` (custom field ERPNext di UTM Campaign)
//! dipakai bila ada di meta; tanpa field itu cermin dicari menurut nama. Custom field sinkron Frappe CRM
//! (`custom_fields_for_frappe_crm_data_sync`) belum dibuat; Frappe CRM dianggap tidak terpasang.

use frappe_core::doctypes::UtmCampaign;
use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::{Ctx, Result, defaults, resource, store};

use crate::util::{find, get_row, s, single_flag, text, throw};
use crate::{Campaign, CrmSettings};

fn has_crm_campaign(ctx: &Ctx<'_>) -> bool {
    ctx.doctype(UtmCampaign::DOCTYPE)
        .is_ok_and(|m| m.field("crm_campaign").is_some())
}

impl Controller for Campaign {
    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let naming = defaults::get_default(ctx, "campaign_naming_by", "__default")?;
        if naming.as_deref() != Some("Naming Series") {
            self.base.name = s(&self.campaign_name).to_string();
        }
        Ok(())
    }

    /// `after_insert` dan `on_change` Python: cermin UTM Campaign diperbarui setiap simpan.
    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.sync_utm_campaign(ctx)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !has_crm_campaign(ctx) {
            return Ok(());
        }
        for row in find(
            ctx,
            UtmCampaign::DOCTYPE,
            &[("crm_campaign", Value::from(self.base.name.as_str()))],
        )? {
            store::set_value(
                ctx.store,
                UtmCampaign::DOCTYPE,
                text(&row, "name"),
                &[("crm_campaign", Value::Null)],
            )?;
        }
        Ok(())
    }
}

impl Campaign {
    /// `get_utm_campaign_mirror`: nama UTM Campaign cermin campaign ini.
    fn utm_mirror_name(&self, ctx: &mut Ctx<'_>) -> Result<String> {
        if has_crm_campaign(ctx) {
            let owned = find(
                ctx,
                UtmCampaign::DOCTYPE,
                &[("crm_campaign", Value::from(self.base.name.as_str()))],
            )?;
            if let Some(row) = owned.first() {
                return Ok(text(row, "name").to_string());
            }
            let name = s(&self.campaign_name);
            if let Some(same) = get_row(ctx, UtmCampaign::DOCTYPE, name)? {
                let owner = text(&same, "crm_campaign");
                if owner.is_empty() || owner == self.base.name {
                    return Ok(name.to_string());
                }
                return Ok(self.base.name.clone());
            }
        }
        Ok(s(&self.campaign_name).to_string())
    }

    fn sync_utm_campaign(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let name = self.utm_mirror_name(ctx)?;
        let exists = get_row(ctx, UtmCampaign::DOCTYPE, &name)?.is_some();
        let mut mirror: UtmCampaign = if exists {
            document::get(ctx, &name)?
        } else {
            let mut doc: UtmCampaign = document::new_doc(ctx)?;
            doc.base.name = name;
            doc
        };
        mirror.campaign_description = self.description.clone();
        if has_crm_campaign(ctx) {
            mirror
                .extra
                .insert("crm_campaign".into(), Value::from(self.base.name.as_str()));
        }
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| {
                if exists {
                    document::save(ctx, &mut mirror)
                } else {
                    document::insert(ctx, &mut mirror)
                }
            },
        )
    }
}

/// `get_utm_campaign`: UTM Campaign yang dipakai Lead campaign ini.
pub fn get_utm_campaign(ctx: &mut Ctx<'_>, campaign: &str) -> Result<String> {
    if !crate::util::can(ctx, Campaign::DOCTYPE, frappe_core::Perm::Read, campaign)? {
        return Err(frappe_core::Error::validation_kind(
            "PermissionError",
            format!("No permission for Campaign {campaign}"),
        ));
    }
    if has_crm_campaign(ctx) {
        let owned = find(
            ctx,
            UtmCampaign::DOCTYPE,
            &[("crm_campaign", Value::from(campaign))],
        )?;
        if let Some(row) = owned.first() {
            return Ok(text(row, "name").to_string());
        }
    }
    Ok(campaign.to_string())
}

impl Controller for CrmSettings {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        defaults::set_default(
            ctx,
            "campaign_naming_by",
            Some(s(&self.campaign_naming_by)),
            "__default",
        )?;
        let valid_till = s(&self.default_valid_till).trim();
        if !valid_till.is_empty() && !valid_till.chars().all(|c| c.is_ascii_digit()) {
            return throw("Default Quotation Validity Days must be a whole number of days, 0 or more.");
        }
        if self.enable_opportunity_creation_from_contact_us
            && single_flag(ctx, "Contact Us Settings", "is_disabled")?
        {
            return throw(
                "Cannot enable Opportunity creation from Contact Us because the Contact Us form is disabled.",
            );
        }
        if self.enable_frappe_crm_data_synchronization && self.allowed_users.is_empty() {
            return throw(
                "Please add at least one user on Allowed Users to allow Data Synchronization from Frappe CRM site.",
            );
        }
        Ok(())
    }

    fn before_save(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if !self.enable_frappe_crm_data_synchronization {
            self.allowed_users.clear();
        }
        Ok(())
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.enable_frappe_crm_data_synchronization {
            create_crm_deal_fields(ctx)?;
        }
        Ok(())
    }
}

/// `custom_fields_for_frappe_crm_data_sync`: Custom Field `crm_deal` pada Quotation dan Customer. DocType yang
/// belum terdaftar (lapisan penjualan tidak dipasang) dilewati.
fn create_crm_deal_fields(ctx: &mut Ctx<'_>) -> Result<()> {
    for (dt, insert_after) in [("Quotation", "party_name"), ("Customer", "prospect_name")] {
        if !ctx.registry.has(dt) || ctx.doctype(dt)?.field("crm_deal").is_some() {
            continue;
        }
        let exists = !ctx
            .store
            .find(
                "Custom Field",
                &[("dt", Value::from(dt)), ("fieldname", Value::from("crm_deal"))],
            )?
            .is_empty();
        if exists {
            continue;
        }
        let field = serde_json::json!({"dt": dt, "fieldname": "crm_deal", "fieldtype": "Data",
            "label": "Frappe CRM Deal", "insert_after": insert_after});
        let field = field.as_object().cloned().unwrap_or_default();
        ctx.with_flags(
            |flags| flags.ignore_permissions = true,
            |ctx| resource::create_doc(ctx, "Custom Field", field),
        )?;
    }
    Ok(())
}
