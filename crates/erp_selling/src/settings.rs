//! Selling Settings (SEL-03-002) dan Party Specific Item (SEL-02-004). Belum: property setter (naming series, tax_id,
//! rate bundle, akun diskon, seksi komisi/UTM), pesan peringatan price list, dan fungsi pencarian item per pihak.

use frappe_core::document::Controller;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Error, Result, defaults};

use crate::{PartySpecificItem, SellingSettings};

fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

impl Controller for SellingSettings {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        for (key, value) in [
            ("cust_master_name", s(&self.cust_master_name).to_string()),
            ("customer_group", s(&self.customer_group).to_string()),
            ("territory", s(&self.territory).to_string()),
            (
                "maintain_same_sales_rate",
                i32::from(self.maintain_same_sales_rate).to_string(),
            ),
            (
                "editable_price_list_rate",
                i32::from(self.editable_price_list_rate).to_string(),
            ),
            ("selling_price_list", s(&self.selling_price_list).to_string()),
        ] {
            defaults::set_default(ctx, key, Some(&value), "__default")?; // `frappe.db.set_default`
        }
        Ok(())
    }
}

impl Controller for PartySpecificItem {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let filters = [
            ("party_type", s(&self.party_type)),
            ("party", s(&self.party)),
            ("restrict_based_on", s(&self.restrict_based_on)),
            ("based_on_value", s(&self.based_on_value)),
        ]
        .map(|(field, value)| (field, Value::from(value)));
        let duplicate = ctx
            .store
            .find(Self::DOCTYPE, &filters)?
            .iter()
            .any(|r| r.get("name").and_then(Value::as_str) != Some(self.base.name.as_str()));
        if duplicate {
            return Err(Error::validation(format!(
                "This item filter has already been applied for the {}",
                s(&self.party_type)
            )));
        }
        Ok(())
    }
}
