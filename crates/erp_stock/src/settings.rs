//! Stock Reposting Settings (STK-03-004) dan Item Variant Settings (STK-03-002). Belum: konversi ke reposting per
//! item-gudang dan pengisian daftar field bawaan varian.

use chrono::TimeDelta;
use frappe_core::document::Controller;
use frappe_core::{Ctx, Error, Result};

use crate::{ItemVariantSettings, StockRepostingSettings};

impl Controller for StockRepostingSettings {
    /// Jendela reposting minimal 10 jam (kode Python; komentarnya menyebut 12).
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if !self.limit_reposting_timeslot {
            return Ok(());
        }
        if let (Some(start), Some(end)) = (self.start_time, self.end_time) {
            let mut window = end.signed_duration_since(start);
            if window < TimeDelta::zero() {
                window += TimeDelta::days(1);
            }
            if window < TimeDelta::hours(10) {
                self.end_time = Some(start.overflowing_add_signed(TimeDelta::hours(10)).0);
            }
        }
        Ok(())
    }

    fn before_save(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        if !self.item_based_reposting {
            self.enable_parallel_reposting = false;
        }
        if self.enable_parallel_reposting && self.no_of_parallel_reposting == 0 {
            self.no_of_parallel_reposting = 4;
        }
        Ok(())
    }
}

impl Controller for ItemVariantSettings {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        for row in &self.fields {
            let field = row.field_name.as_deref().unwrap_or("");
            if ["barcodes", "attributes", "has_variants", "variant_of"].contains(&field) {
                return Err(Error::validation(format!(
                    "Cannot set the field <b>{field}</b> for copying in variants"
                )));
            }
        }
        Ok(())
    }
}
