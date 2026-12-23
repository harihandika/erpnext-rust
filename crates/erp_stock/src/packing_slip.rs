//! Packing Slip (STK-05-006): isi per nomor paket dari Delivery Note draf, dengan berat bersih/kotor. Port
//! `stock/doctype/packing_slip/packing_slip.py` dan `delivery_note/services/packing.py`.
//!
//! Belum: cek UOM bilangan bulat, query `item_details`, mapper `make_packing_slip`.

use frappe_core::document::{self, Controller};
use frappe_core::float::rounded;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::flt;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

use crate::PackingSlip;
use crate::common::{decimal, float, number, row_of, s, set, text, throw};

fn bold(text: &str) -> String {
    format!("<strong>{text}</strong>")
}

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(flt(v)))
}

fn int(row: &Row, key: &str) -> i64 {
    row.get(key).map_or(0, |v| frappe_core::num::cint(v, 0))
}

/// Packing Slip submit milik satu Delivery Note.
fn submitted_slips(ctx: &mut Ctx<'_>, delivery_note: &str) -> Result<Vec<Row>> {
    ctx.store.find(
        PackingSlip::DOCTYPE,
        &[
            ("delivery_note", Value::from(delivery_note)),
            ("docstatus", Value::from(1)),
        ],
    )
}

/// `get_recommended_case_no`.
pub fn recommended_case_no(ctx: &mut Ctx<'_>, delivery_note: &str) -> Result<i64> {
    let last = submitted_slips(ctx, delivery_note)?
        .iter()
        .map(|r| int(r, "to_case_no"))
        .max()
        .unwrap_or(0);
    Ok(last + 1)
}

/// `update_prevdoc_status`: `packed_qty` baris Delivery Note dan Packed Item dari Packing Slip submit.
fn update_packed_qty(ctx: &mut Ctx<'_>, slip: &PackingSlip) -> Result<()> {
    for item in &slip.items {
        for (doctype, join, detail) in [
            ("Delivery Note Item", "dn_detail", set(&item.dn_detail)),
            ("Packed Item", "pi_detail", set(&item.pi_detail)),
        ] {
            let Some(detail) = detail else {
                continue;
            };
            let filters = [(join, Value::from(detail)), ("docstatus", Value::from(1))];
            let packed: f64 = ctx
                .store
                .find("Packing Slip Item", &filters)?
                .iter()
                .map(|r| num(r, "qty"))
                .sum();
            store::set_value(
                ctx.store,
                doctype,
                detail,
                &[("packed_qty", number(decimal(packed)))],
            )?;
        }
    }
    Ok(())
}

impl PackingSlip {
    fn validate_delivery_note(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let note = row_of(ctx, "Delivery Note", s(&self.delivery_note))?;
        if note.is_empty() || int(&note, "docstatus") != 0 {
            return throw("A Packing Slip can only be created for a Draft Delivery Note.");
        }
        Ok(())
    }

    fn validate_case_nos(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.from_case_no <= 0 {
            return throw("The 'From Package No.' field must not be empty or have a value less than 1.");
        }
        if self.to_case_no == 0 {
            self.to_case_no = self.from_case_no;
            return Ok(());
        }
        if self.to_case_no < self.from_case_no {
            return throw("'To Package No.' cannot be less than 'From Package No.'");
        }
        let (from, to) = (self.from_case_no, self.to_case_no);
        let overlaps = submitted_slips(ctx, s(&self.delivery_note))?.iter().any(|r| {
            let (other_from, other_to) = (int(r, "from_case_no"), int(r, "to_case_no"));
            (from..=to).contains(&other_from)
                || (from..=to).contains(&other_to)
                || (other_from <= from && other_to >= from)
        });
        if overlaps {
            let next = recommended_case_no(ctx, s(&self.delivery_note))?;
            return throw(format!(
                "Package No(s) already in use. Try from Package No {next}"
            ));
        }
        Ok(())
    }

    /// `validate_items` dan `validate_total_qty_per_reference`.
    fn validate_items(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut totals: Vec<(String, f64)> = Vec::new();
        for (i, item) in self.items.iter().enumerate() {
            let idx = i + 1;
            let qty = float(item.qty);
            if qty <= 0.0 {
                return throw(format!("Row {idx}: Qty must be greater than 0."));
            }
            let (doctype, detail) = match (set(&item.dn_detail), set(&item.pi_detail)) {
                (Some(detail), _) => ("Delivery Note Item", detail),
                (None, Some(detail)) => ("Packed Item", detail),
                (None, None) => {
                    return throw(format!(
                        "Row {idx}: Either Delivery Note Item or Packed Item reference is mandatory."
                    ));
                }
            };
            let reference = row_of(ctx, doctype, detail)?;
            let item_code = s(&item.item_code);
            if reference.is_empty()
                || int(&reference, "docstatus") != 0
                || text(&reference, "parent") != s(&self.delivery_note)
                || text(&reference, "item_code") != item_code
            {
                return throw(format!(
                    "Row {idx}: Please provide a valid Delivery Note Item or Packed Item reference."
                ));
            }
            let remaining = num(&reference, "qty") - num(&reference, "packed_qty");
            if remaining <= 0.0 {
                return throw(format!(
                    "Row {idx}: Packing Slip is already created for Item {}.",
                    bold(item_code)
                ));
            }
            let total = match totals.iter_mut().find(|(d, _)| d == detail) {
                Some((_, total)) => {
                    *total += qty;
                    *total
                }
                None => {
                    totals.push((detail.to_string(), qty));
                    qty
                }
            };
            if total > remaining {
                return throw(format!(
                    "Row {idx}: Total packed qty cannot be greater than {remaining} for the Item {}.",
                    bold(item_code)
                ));
            }
        }
        Ok(())
    }

    /// `set_missing_values` dan `calculate_net_total_pkg`.
    fn set_weights(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        for row in &mut self.items {
            let item = row_of(ctx, "Item", s(&row.item_code))?;
            let per_unit = num(&item, "weight_per_unit");
            if per_unit != 0.0 && row.net_weight.is_zero() {
                let detail = row_of(ctx, "Delivery Note Item", s(&row.dn_detail))?;
                let factor = num(&detail, "conversion_factor");
                row.net_weight = decimal(per_unit * if factor == 0.0 { 1.0 } else { factor });
            }
            let uom = text(&item, "weight_uom");
            if !uom.is_empty() && set(&row.weight_uom).is_none() {
                row.weight_uom = Some(uom.to_string());
            }
        }
        self.net_weight_uom = self.items.first().and_then(|r| r.weight_uom.clone());
        self.gross_weight_uom.clone_from(&self.net_weight_uom);
        let mut total = 0.0;
        for row in &self.items {
            if row.weight_uom != self.net_weight_uom {
                return throw(
                    "Different UOM for items will lead to incorrect (Total) Net Weight value. Make sure that Net Weight of each item is in the same UOM.",
                );
            }
            total += float(row.net_weight) * float(row.qty);
        }
        self.net_weight_pkg = decimal(rounded(total, 2, ctx.numbers.rounding));
        if self.gross_weight_pkg.is_zero() {
            self.gross_weight_pkg = self.net_weight_pkg;
        }
        Ok(())
    }
}

impl Controller for PackingSlip {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.validate_delivery_note(ctx)?;
        self.validate_case_nos(ctx)?;
        self.validate_items(ctx)?;
        self.set_weights(ctx)
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        update_packed_qty(ctx, self)
    }

    fn before_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let note = row_of(ctx, "Delivery Note", s(&self.delivery_note))?;
        if int(&note, "docstatus") == 1 {
            return Err(Error::validation(format!(
                "Packing Slip cannot be cancelled as Delivery Note {} is already submitted.",
                bold(s(&self.delivery_note))
            )));
        }
        Ok(())
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        update_packed_qty(ctx, self)
    }
}

/// `validate_packed_qty` pada submit Delivery Note: bila ada Packing Slip, baris yang sudah dipak harus penuh.
pub(crate) fn validate_packed_qty(ctx: &mut Ctx<'_>, delivery_note: &str) -> Result<()> {
    if !ctx.registry.has(PackingSlip::DOCTYPE) || submitted_slips(ctx, delivery_note)?.is_empty() {
        return Ok(());
    }
    let filters = [("parent", Value::from(delivery_note))];
    for row in ctx.store.find("Delivery Note Item", &filters)? {
        let (packed, qty) = (num(&row, "packed_qty"), num(&row, "qty"));
        if packed != 0.0 && (packed - qty).abs() > 1e-9 {
            return throw(format!(
                "Row {}: Packed Qty must be equal to {} Qty.",
                int(&row, "idx"),
                bold("Delivery Note Item")
            ));
        }
    }
    Ok(())
}

/// `cancel_packing_slips` saat Delivery Note dibatalkan (Delivery Note sudah berstatus batal).
pub(crate) fn cancel_packing_slips(ctx: &mut Ctx<'_>, delivery_note: &str) -> Result<()> {
    if !ctx.registry.has(PackingSlip::DOCTYPE) {
        return Ok(());
    }
    for row in submitted_slips(ctx, delivery_note)? {
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| {
                let mut slip: PackingSlip = document::get(ctx, text(&row, "name"))?;
                document::cancel(ctx, &mut slip)
            },
        )?;
    }
    Ok(())
}
