//! Appointment Booking Settings (CRM-03-001).

use frappe_core::document::Controller;
use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Error, Result};

use crate::AppointmentBookingSettings;

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

impl Controller for AppointmentBookingSettings {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.number_of_agents = self.agent_list.len() as i64;
        if self.appointment_duration <= 0 {
            return throw("Appointment Duration must be greater than 0 minutes.");
        }
        if self.enable_scheduling {
            self.validate_slots()?;
            self.validate_holiday_list(ctx)?;
            if self.advance_booking_days == 0 {
                return throw("Advance Booking Days is mandatory for Appointment Scheduling.");
            }
        }
        if self.enable_appointment_portal {
            if !self.enable_scheduling {
                return throw(
                    "Appointment Scheduling needs to be enabled for Appointment Booking through portal.",
                );
            }
            if !(15..=60).contains(&self.verification_link_expiry_duration) {
                return throw("'Verification Link Expiry Duration' must be between 15 to 60 minutes.");
            }
        }
        Ok(())
    }
}

impl AppointmentBookingSettings {
    fn validate_slots(&self) -> Result<()> {
        if self.availability_of_slots.is_empty() {
            return throw("Please fill up the Availability of Slots table to enable Appointment Scheduling.");
        }
        let mut slots = Vec::new();
        for (i, row) in self.availability_of_slots.iter().enumerate() {
            let day = row.day_of_week.as_deref().unwrap_or("");
            let (Some(from), Some(to)) = (row.from_time, row.to_time) else {
                return throw(format!("From Time and To Time are required for {day}"));
            };
            if from > to {
                return throw(format!(
                    "<b>From Time</b> cannot be later than <b>To Time</b> for {day}"
                ));
            }
            let length = to.signed_duration_since(from);
            if length.num_seconds() % (self.appointment_duration * 60) != 0 {
                return throw(
                    "The difference between from time and To Time must be a multiple of Appointment",
                );
            }
            slots.push((day, from, to, i + 1));
        }
        slots.sort_by_key(|s| (s.0, s.1));
        for pair in slots.windows(2) {
            let (previous, current) = (pair[0], pair[1]);
            if previous.0 == current.0 && current.1 < previous.2 {
                return throw(format!(
                    "Availability slots for {} cannot overlap: rows {} and {}",
                    current.0, previous.3, current.3
                ));
            }
        }
        Ok(())
    }

    fn validate_holiday_list(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(name) = self.holiday_list.as_deref().filter(|v| !v.is_empty()) else {
            return throw("Please select a Holiday List to enable Appointment Scheduling.");
        };
        let found = ctx.store.find("Holiday List", &[("name", Value::from(name))])?;
        let date = |key: &str| {
            found
                .first()
                .and_then(|r| r.get(key))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        // tanggal ISO dapat dibandingkan sebagai teks
        let (from, to) = (date("from_date"), date("to_date"));
        let now = ctx.now().date().to_string();
        if !(now >= from && !to.is_empty() && now <= to) {
            return throw(format!("Holiday List - {name} is not valid for current date."));
        }
        Ok(())
    }
}
