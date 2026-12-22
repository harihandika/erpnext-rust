//! Manufacturing Settings (MFG-03-002).

use frappe_core::document::{self, Controller};
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::{Ctx, Error, Result};

use crate::ManufacturingSettings;

/// `DEFAULT_CAPACITY_PLANNING_DAYS`
const CAPACITY_PLANNING_DAYS: i64 = 30;

impl Controller for ManufacturingSettings {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.enable_operations_and_job_cards {
            return Ok(());
        }
        // `has_value_changed`
        let previous = document::previous(ctx, &*self)?;
        if previous.is_some_and(|p| !p.enable_operations_and_job_cards) {
            return Ok(());
        }
        let used = ctx
            .store
            .find("BOM", &[("with_operations", Value::from(1))])?
            .iter()
            .any(|bom| bom.get("docstatus").map_or(0, |v| cint(v, 0)) < 2);
        if used {
            return Err(Error::validation(
                "Cannot disable Enable Operations and Job Cards, as there are BOMs with operations.",
            ));
        }
        Ok(())
    }

    fn before_save(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if self.backflush_raw_materials_based_on.as_deref() != Some("BOM") {
            self.validate_components_quantities_per_bom = false;
        }
        if self.capacity_planning_for_days == 0 {
            self.capacity_planning_for_days = CAPACITY_PLANNING_DAYS;
        }
        Ok(())
    }
}
