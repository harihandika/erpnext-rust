//! Accounts Settings (ACC-03-001). Port validasi `accounts_settings.py`.
//!
//! Belum: property setter penyembunyi bagian form (dimensi, diskon, loyalty, subscription, payment schedule di
//! print), penjadwalan auto reconcile, dan `allow_on_submit` field dimensi.

use frappe_core::document::{self, Controller};
use frappe_core::{Ctx, Error, Result, defaults};

use crate::AccountsSettings;

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

impl Controller for AccountsSettings {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.add_taxes_from_item_tax_template && self.add_taxes_from_taxes_and_charges_template {
            return throw(
                "You cannot enable both the settings 'Automatically Add Taxes from Item Tax Template' and 'Automatically Add Taxes from Taxes and Charges Template'.",
            );
        }
        let previous = document::previous(ctx, &*self)?;
        for (key, value, before) in [
            (
                "add_taxes_from_item_tax_template",
                self.add_taxes_from_item_tax_template,
                previous.as_ref().map(|p| p.add_taxes_from_item_tax_template),
            ),
            (
                "enable_common_party_accounting",
                self.enable_common_party_accounting,
                previous.as_ref().map(|p| p.enable_common_party_accounting),
            ),
        ] {
            if before != Some(value) {
                let value = if value { "1" } else { "0" };
                defaults::set_default(ctx, key, Some(value), "__default")?; // `frappe.db.set_default`
            }
        }
        if !self.allow_stale && self.stale_days <= 0 {
            return throw("Stale Days should start from 1.");
        }
        let changed = |new: i64, old: Option<i64>| old != Some(new);
        let trigger = self.auto_reconciliation_job_trigger;
        if changed(
            trigger,
            previous.as_ref().map(|p| p.auto_reconciliation_job_trigger),
        ) && !(1..60).contains(&trigger)
        {
            return throw("Cron Interval should be between 1 and 59 Min");
        }
        let size = self.reconciliation_queue_size;
        if changed(size, previous.as_ref().map(|p| p.reconciliation_queue_size)) && !(5..=100).contains(&size)
        {
            return throw("Queue Size should be between 5 and 100");
        }
        Ok(())
    }
}
