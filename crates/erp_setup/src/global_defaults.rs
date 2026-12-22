//! Global Defaults (SET-03-002). Belum: property setter rounded total/in words, POS Profile, dan cek versi SQLite
//! untuk indeks pencarian item.

use frappe_core::document::Controller;
use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Result, defaults, resource};

use crate::GlobalDefaults;

impl Controller for GlobalDefaults {
    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let s = |v: &Option<String>| v.clone().unwrap_or_default();
        let b = |v: bool| i32::from(v).to_string();
        // `keydict`
        for (key, value) in [
            ("company", s(&self.default_company)),
            ("currency", s(&self.default_currency)),
            ("country", s(&self.country)),
            ("hide_currency_symbol", b(self.hide_currency_symbol)),
            ("disable_rounded_total", b(self.disable_rounded_total)),
            ("disable_in_words", b(self.disable_in_words)),
        ] {
            defaults::set_default(ctx, key, Some(&value), "__default")?; // `frappe.db.set_default`
        }
        let currency = s(&self.default_currency);
        if !currency.is_empty() {
            let row = resource::read_doc(ctx, "Currency", &currency)?;
            if row.get("enabled").map_or(0, |v| frappe_core::num::cint(v, 0)) == 0 {
                let mut change = frappe_core::Row::new();
                change.insert("enabled".into(), Value::from(1));
                resource::update_doc(ctx, "Currency", &currency, change)?;
            }
        }
        Ok(())
    }
}
