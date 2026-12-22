//! Controller master sederhana modul ini. Port langsung dari controller Python masing-masing.

use frappe_core::document::Controller;
use frappe_core::{Ctx, Error, Result};

use crate::CommunicationMedium;

impl Controller for CommunicationMedium {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        for (i, slot) in self.timeslots.iter().enumerate() {
            // `to_timedelta`: waktu kosong dianggap tengah malam
            if slot.from_time.unwrap_or_default() >= slot.to_time.unwrap_or_default() {
                return Err(Error::validation(format!(
                    "Row {}: To Time must be later than From Time. Split overnight slots by day.",
                    i + 1
                )));
            }
        }
        Ok(())
    }
}
