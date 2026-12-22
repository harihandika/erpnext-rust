//! Buying Settings (BUY-03-001). Port `buying_settings.py`; belum: property setter naming series Supplier.

use frappe_core::document::Controller;
use frappe_core::{Ctx, Result, defaults};

use crate::BuyingSettings;

fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

impl Controller for BuyingSettings {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        for (key, value) in [
            ("supplier_group", s(&self.supplier_group).to_string()),
            ("supp_master_name", s(&self.supp_master_name).to_string()),
            (
                "maintain_same_rate",
                i32::from(self.maintain_same_rate).to_string(),
            ),
            ("buying_price_list", s(&self.buying_price_list).to_string()),
        ] {
            defaults::set_default(ctx, key, Some(&value), "__default")?; // `frappe.db.set_default`
        }
        if !self.bill_for_rejected_quantity_in_purchase_invoice {
            self.set_valuation_rate_for_rejected_materials = false;
        }
        Ok(())
    }

    fn before_save(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if self.maintain_same_rate {
            self.set_landed_cost_based_on_purchase_invoice_rate = false;
        }
        Ok(())
    }
}
