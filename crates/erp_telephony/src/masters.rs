//! Incoming Call Settings (TEL-02-002): jadwal penanganan panggilan tidak boleh terbalik atau tumpang tindih.

use frappe_core::document::Controller;
use frappe_core::{Ctx, Error, Result};

use crate::IncomingCallSettings;

impl Controller for IncomingCallSettings {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        let mut days: Vec<(&str, Vec<_>)> = Vec::new();
        let mut errors = Vec::new();
        for (i, row) in self.call_handling_schedule.iter().enumerate() {
            // `to_timedelta`: waktu kosong dianggap tengah malam
            let slot = (row.from_time.unwrap_or_default(), row.to_time.unwrap_or_default());
            if slot.0 >= slot.1 {
                errors.push(format!(
                    "Call Schedule Row {}: To time slot should always be ahead of From time slot. Split overnight slots by day.",
                    i + 1
                ));
            }
            let day = row.day_of_week.as_deref().unwrap_or("");
            match days.iter_mut().find(|(d, _)| *d == day) {
                Some((_, slots)) => slots.push(slot),
                None => days.push((day, vec![slot])),
            }
        }
        if !errors.is_empty() {
            return Err(Error::validation(errors.join("<br/>")));
        }
        for (day, mut slots) in days {
            slots.sort();
            for pair in slots.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                if !((a.0 < b.0 && a.1 <= b.0) || (a.0 >= b.1 && a.1 > b.1)) {
                    return Err(Error::validation(format!(
                        "Please fix overlapping time slots for {day}."
                    )));
                }
            }
        }
        Ok(())
    }
}
