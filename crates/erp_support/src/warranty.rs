//! Warranty Claim (SUP-02-005), port `support/doctype/warranty_claim/warranty_claim.py`: Serial No milik Item,
//! tidak bisa dibatalkan selama ada Maintenance Visit aktif, tanggal penyelesaian, dan status garansi/AMC.
//!
//! Belum: peringatan Serial No yang belum dikirim ke pelanggan (hanya `msgprint`) dan `make_maintenance_visit`
//! (SUP-06-002: Maintenance Visit ada di erp_maintenance, lapisan di atas Support).

use frappe_core::document::{self, Controller};
use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Result};

use crate::WarrantyClaim;
use crate::customer::set_customer_details;
use crate::util::{find, get_row, int, s, text, throw};

crate::has_customer!(WarrantyClaim);

impl Controller for WarrantyClaim {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        set_customer_details(ctx, self)?;
        // validate_serial_no
        if let (Some(serial_no), Some(item_code)) = (&self.serial_no, &self.item_code) {
            if let Some(serial) = get_row(ctx, "Serial No", serial_no)? {
                if text(&serial, "item_code") != item_code {
                    return throw(format!(
                        "Serial No {serial_no} does not belong to Item {item_code}"
                    ));
                }
            }
        }
        if s(&self.status) == "Cancelled" && document::has_value_changed(ctx, self, "status")? {
            self.validate_no_active_visits(ctx)?;
        }
        if ctx.user != "Guest" && self.customer.is_none() {
            return throw("Customer is required");
        }
        // set_resolution
        let previous_status = get_row(ctx, "Warranty Claim", &self.base.name)?
            .map(|r| text(&r, "status").to_string())
            .unwrap_or_default();
        if s(&self.status) == "Closed" && self.resolution_date.is_none() && previous_status != "Closed" {
            self.resolution_date = Some(ctx.now());
        } else if s(&self.status) != "Closed" && previous_status == "Closed" {
            self.resolution_date = None;
            self.resolved_by = None;
        }
        self.set_warranty_amc_status();
        Ok(())
    }
}

impl WarrantyClaim {
    /// `set_warranty_amc_status`: status garansi/AMC pada tanggal keluhan.
    fn set_warranty_amc_status(&mut self) {
        if self.warranty_expiry_date.is_none() && self.amc_expiry_date.is_none() {
            return;
        }
        let Some(complaint) = self.complaint_date else {
            return;
        };
        let status = if self.warranty_expiry_date.is_some_and(|d| d >= complaint) {
            "Under Warranty"
        } else if let Some(amc) = self.amc_expiry_date {
            if amc >= complaint {
                "Under AMC"
            } else {
                "Out of AMC"
            }
        } else {
            "Out of Warranty"
        };
        self.warranty_amc_status = Some(status.into());
    }

    fn validate_no_active_visits(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut visits = Vec::new();
        for purpose in find(
            ctx,
            "Maintenance Visit Purpose",
            &[("prevdoc_docname", Value::from(self.base.name.as_str()))],
        )? {
            let parent = text(&purpose, "parent").to_string();
            let active =
                get_row(ctx, "Maintenance Visit", &parent)?.is_some_and(|v| int(&v, "docstatus") != 2);
            if active && !visits.contains(&parent) {
                visits.push(parent);
            }
        }
        if !visits.is_empty() {
            return throw(format!(
                "Cancel Material Visit {} before cancelling this Warranty Claim",
                visits.join(",")
            ));
        }
        Ok(())
    }
}
