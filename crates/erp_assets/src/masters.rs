//! Controller master sederhana modul ini. Port langsung dari controller Python masing-masing.

use frappe_core::document::Controller;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Error, Result};

use crate::AssetShiftFactor;

impl Controller for AssetShiftFactor {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.shift_factor <= Default::default() {
            return Err(Error::validation("Shift Factor must be greater than zero."));
        }
        if self.default {
            let others = ctx.store.find(Self::DOCTYPE, &[("default", Value::from(1))])?;
            if let Some(other) = others
                .iter()
                .filter_map(|r| r.get("name").and_then(Value::as_str))
                .find(|n| *n != self.base.name)
            {
                return Err(Error::validation(format!(
                    "Asset Shift Factor {other} is set as default currently. Please change it first."
                )));
            }
        }
        Ok(())
    }
}
