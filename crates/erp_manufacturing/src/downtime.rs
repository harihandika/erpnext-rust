//! Downtime Entry (MFG-02-001).

use frappe_core::document::Controller;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Error, Result};

use crate::DowntimeEntry;

impl Controller for DowntimeEntry {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let (Some(from), Some(to)) = (self.from_time, self.to_time) else {
            return Ok(());
        };
        if to <= from {
            return Err(Error::validation("To Time must be after From Time"));
        }
        // `time_diff_in_hours(..) * 60`: jam dibulatkan 6 desimal lebih dulu
        let micros = (to - from).num_microseconds().unwrap_or(0);
        let hours = (micros as f64 / 3_600_000_000.0 * 1e6).round_ties_even() / 1e6;
        self.downtime = (hours * 60.0).try_into().unwrap_or_default();

        // baris Workstation dikunci agar dua entri bersamaan diperiksa bergantian
        let workstation = self.workstation.clone().unwrap_or_default();
        ctx.store
            .find_for_update("Workstation", &[("name", Value::from(workstation.as_str()))])?;
        let others = ctx.store.find(
            Self::DOCTYPE,
            &[("workstation", Value::from(workstation.as_str()))],
        )?;
        for other in others {
            let name = other.get("name").and_then(Value::as_str).unwrap_or("");
            if name == self.base.name {
                continue;
            }
            let other: DowntimeEntry = frappe_core::meta::serde_json::from_value(Value::Object(
                other.clone().into_iter().collect(),
            ))?;
            if other.from_time.is_some_and(|f| f < to) && other.to_time.is_some_and(|t| t > from) {
                return Err(Error::validation(format!(
                    "Downtime overlaps with {} for workstation {workstation}",
                    other.base.name
                )));
            }
        }
        Ok(())
    }
}
