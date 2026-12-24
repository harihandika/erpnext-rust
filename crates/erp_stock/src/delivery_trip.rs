//! Delivery Trip (STK-05-002, STK-09-010): driver, Delivery Note per perhentian, status kunjungan, dan penautan
//! trip ke Delivery Note. Port `doctype/delivery_trip/delivery_trip.py`.
//!
//! Belum: `process_route` (Google Maps), `notify_customers` (email); tampilan alamat tidak memakai Address
//! Template.

use frappe_core::document::{self, Controller};
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::method::Method;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Perm, Registry, Result, permissions};

use crate::DeliveryTrip;
use crate::common::{flag, row_of, s, set, text, throw};
use crate::shipment::linked_to;

const NOTE: &str = "Delivery Note";

fn bold(text: &str) -> String {
    format!("<strong>{text}</strong>")
}

/// Nilai yang disalin trip ke Delivery Note (`""` = kosong).
type TripValues = [(&'static str, String); 5];

fn trip_values(trip: &DeliveryTrip) -> TripValues {
    let date = trip
        .departure_time
        .map(|d| d.date().format("%Y-%m-%d").to_string())
        .unwrap_or_default();
    [
        ("driver", s(&trip.driver).to_string()),
        ("driver_name", s(&trip.driver_name).to_string()),
        ("vehicle_no", s(&trip.vehicle).to_string()),
        ("lr_no", trip.base.name.clone()),
        ("lr_date", date),
    ]
}

fn optional(value: &str) -> Value {
    if value.is_empty() {
        Value::Null
    } else {
        Value::from(value)
    }
}

fn is_trip_value(note: &Row, field: &str, history: &[TripValues]) -> bool {
    history
        .iter()
        .flatten()
        .any(|(f, v)| *f == field && text(note, field) == v)
}

fn stop_notes(trip: &DeliveryTrip) -> Vec<String> {
    let mut notes: Vec<String> = Vec::new();
    for stop in &trip.delivery_stops {
        match set(&stop.delivery_note) {
            Some(note) if !notes.iter().any(|n| n == note) => notes.push(note.to_string()),
            _ => {}
        }
    }
    notes
}

/// `update_delivery_notes`: tautkan (atau lepaskan) trip pada `notes`.
fn update_notes(ctx: &mut Ctx<'_>, trip: &DeliveryTrip, release: bool, notes: &[String]) -> Result<()> {
    if !ctx.registry.has(NOTE) {
        return Ok(());
    }
    let mut history = vec![trip_values(trip)];
    if let Some(previous) = document::previous(ctx, trip)? {
        history.push(trip_values(&previous));
    }
    let name = trip.base.name.as_str();
    for note_name in notes {
        let Some(note) = store::get(ctx.store, NOTE, note_name)? else {
            continue;
        };
        let linked = text(&note, "delivery_trip") == name;
        let mut values: Vec<(&str, Value)> = Vec::new();
        if release {
            if !linked {
                continue;
            }
            values.push(("delivery_trip", Value::Null));
            for (field, _) in &history[0] {
                if !text(&note, field).is_empty() && is_trip_value(&note, field, &history) {
                    values.push((field, Value::Null));
                }
            }
        } else {
            if !linked {
                values.push(("delivery_trip", Value::from(name)));
            }
            for (field, value) in &history[0] {
                let current = text(&note, field);
                if current != value && (current.is_empty() || is_trip_value(&note, field, &history)) {
                    values.push((field, optional(value)));
                }
            }
        }
        if !values.is_empty() {
            store::set_value(ctx.store, NOTE, note_name, &values)?;
        }
    }
    Ok(())
}

impl DeliveryTrip {
    fn validate_driver(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let driver = row_of(ctx, "Driver", s(&self.driver))?;
        if text(&driver, "status") != "Active" {
            return throw("The driver must be active to submit a Delivery Trip.");
        }
        let expiry = text(&driver, "expiry_date");
        let departure = self
            .departure_time
            .map(|d| d.date().format("%Y-%m-%d").to_string())
            .unwrap_or_default();
        if !expiry.is_empty() && expiry < departure.as_str() {
            return throw("The driver's licence must be valid on the departure date.");
        }
        Ok(())
    }

    fn validate_notes_submitted(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut drafts = Vec::new();
        for note in stop_notes(self) {
            let row = store::get(ctx.store, NOTE, &note)?;
            if row.is_some_and(|r| !flag(&r, "docstatus")) {
                drafts.push(note);
            }
        }
        if drafts.is_empty() {
            return Ok(());
        }
        throw(format!(
            "Delivery Notes should not be in draft state when submitting a Delivery Trip. The following Delivery \
             Notes are still in draft state: {}. Please submit them first.",
            drafts.join(", ")
        ))
    }

    fn validate_notes_free(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !ctx.registry.has(NOTE) {
            return Ok(());
        }
        let mut other_company = Vec::new();
        let mut taken = Vec::new();
        for name in stop_notes(self) {
            let Some(note) = store::get(ctx.store, NOTE, &name)? else {
                continue;
            };
            if set(&self.company).is_some_and(|c| c != text(&note, "company")) {
                other_company.push(name.clone());
            }
            let trip = text(&note, "delivery_trip");
            if trip.is_empty() || trip == self.base.name {
                continue;
            }
            let open = store::get(ctx.store, DeliveryTrip::DOCTYPE, trip)?
                .is_some_and(|t| t.get("docstatus").map_or(0, |v| frappe_core::num::cint(v, 0)) < 2);
            if open {
                taken.push(format!("{name} ({trip})"));
            }
        }
        if !other_company.is_empty() {
            return throw(format!(
                "Delivery Notes {} do not belong to Company {}",
                other_company.join(", "),
                bold(s(&self.company))
            ));
        }
        if !taken.is_empty() {
            return throw(format!(
                "Delivery Notes are already on another Delivery Trip: {}",
                taken.join(", ")
            ));
        }
        Ok(())
    }

    fn set_stop_addresses(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !ctx.registry.has("Address") {
            return Ok(());
        }
        for stop in &mut self.delivery_stops {
            let Some(address) = set(&stop.address) else {
                continue;
            };
            if set(&stop.customer_address).is_some() {
                continue;
            }
            let row = row_of(ctx, "Address", address)?;
            let lines: Vec<&str> = [
                "address_line1",
                "address_line2",
                "city",
                "state",
                "pincode",
                "country",
            ]
            .iter()
            .map(|f| text(&row, f))
            .filter(|v| !v.is_empty())
            .collect();
            stop.customer_address = Some(lines.join("<br>"));
        }
        Ok(())
    }

    fn validate_stop_contacts(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for stop in &self.delivery_stops {
            let (Some(contact), Some(customer)) = (set(&stop.contact), set(&stop.customer)) else {
                continue;
            };
            let found = linked_to(ctx, "Contact", "Customer", customer)?;
            if !found.iter().any(|c| text(c, "name") == contact) {
                return throw(format!(
                    "Row #{}: Contact {} does not belong to Customer {}",
                    stop.base.idx,
                    bold(contact),
                    bold(customer)
                ));
            }
        }
        Ok(())
    }

    fn update_status(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let status = match self.base.docstatus {
            DocStatus::Draft => "Draft",
            DocStatus::Cancelled => "Cancelled",
            DocStatus::Submitted => {
                if self.delivery_stops.iter().all(|s| s.visited) {
                    "Completed"
                } else if self.delivery_stops.iter().any(|s| s.visited) {
                    "In Transit"
                } else {
                    "Scheduled"
                }
            }
        };
        self.status = Some(status.to_string());
        store::set_value(
            ctx.store,
            DeliveryTrip::DOCTYPE,
            &self.base.name,
            &[("status", Value::from(status))],
        )
    }
}

impl Controller for DeliveryTrip {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.base.docstatus == DocStatus::Submitted {
            if set(&self.driver).is_none() {
                return throw("A driver must be set to submit.");
            }
            self.validate_driver(ctx)?;
            self.validate_notes_submitted(ctx)?;
        }
        self.validate_notes_free(ctx)?;
        self.set_stop_addresses(ctx)?;
        self.validate_stop_contacts(ctx)
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let current = stop_notes(self);
        update_notes(ctx, self, false, &current)?;
        if let Some(previous) = document::previous(ctx, self)? {
            let removed: Vec<String> = stop_notes(&previous)
                .into_iter()
                .filter(|n| !current.contains(n))
                .collect();
            update_notes(ctx, self, true, &removed)?;
        }
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.update_status(ctx)
    }

    fn on_update_after_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.update_status(ctx)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.update_status(ctx)?;
        let notes = stop_notes(self);
        update_notes(ctx, self, true, &notes)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let notes = stop_notes(self);
        update_notes(ctx, self, true, &notes)
    }
}

/// Argumen `get_contact_and_address`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct CustomerArgs {
    /// Customer.
    pub name: String,
}

fn may_select(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<bool> {
    let Some(row) = store::get(ctx.store, doctype, name)? else {
        return Ok(false);
    };
    Ok(
        permissions::has_permission(ctx, doctype, Perm::Select, Some(&row))?
            || permissions::has_permission(ctx, doctype, Perm::Read, Some(&row))?,
    )
}

fn denied<T>() -> Result<T> {
    Err(Error::PermissionDenied("Insufficient Permission".into()))
}

/// `get_contact_and_address`: kontak utama dan alamat kirim Customer.
pub fn get_contact_and_address(ctx: &mut Ctx<'_>, args: CustomerArgs) -> Result<Value> {
    if !may_select(ctx, "Customer", &args.name)? {
        return denied();
    }
    let mut out = Row::new();
    for (key, doctype, flag_field) in [
        ("contact_person", "Contact", "is_primary_contact"),
        ("shipping_address", "Address", "is_shipping_address"),
    ] {
        let mut found = linked_to(ctx, doctype, "Customer", &args.name)?;
        found.sort_by_key(|r| !flag(r, flag_field));
        if let Some(first) = found.first() {
            out.insert(
                key.to_string(),
                json!({"parent": text(first, "name"), flag_field: i32::from(flag(first, flag_field))}),
            );
        }
    }
    Ok(Value::Object(out))
}

/// Argumen `get_contact_display`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct ContactArgs {
    /// Contact.
    pub contact: String,
}

/// `get_contact_display`: nama dan telepon kontak sebagai HTML.
pub fn get_contact_display(ctx: &mut Ctx<'_>, args: ContactArgs) -> Result<String> {
    let row = store::get(ctx.store, "Contact", &args.contact)?
        .ok_or_else(|| Error::not_found("Contact", &args.contact))?;
    if !permissions::has_permission(ctx, "Contact", Perm::Read, Some(&row))? {
        // atau: boleh membaca Delivery Trip dan memilih salah satu Customer kontak ini
        if !permissions::has_permission(ctx, DeliveryTrip::DOCTYPE, Perm::Read, None)? {
            return denied();
        }
        let filters = [
            ("parenttype", Value::from("Contact")),
            ("parent", Value::from(args.contact.as_str())),
            ("link_doctype", Value::from("Customer")),
        ];
        let mut allowed = false;
        for link in ctx.store.find("Dynamic Link", &filters)? {
            if may_select(ctx, "Customer", text(&link, "link_name"))? {
                allowed = true;
                break;
            }
        }
        if !allowed {
            return denied();
        }
    }
    Ok(format!(
        " <b>{} {}</b> <br> {} <br> {}",
        text(&row, "first_name"),
        text(&row, "last_name"),
        text(&row, "phone"),
        text(&row, "mobile_no")
    ))
}

/// Argumen `get_driver_email`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct DriverArgs {
    /// Driver.
    pub driver: String,
}

/// `get_driver_email`: email User driver, atau email karyawannya bila boleh dibaca.
pub fn get_driver_email(ctx: &mut Ctx<'_>, args: DriverArgs) -> Result<Value> {
    if !may_select(ctx, "Driver", &args.driver)? {
        return denied();
    }
    let driver = row_of(ctx, "Driver", &args.driver)?;
    let user = text(&driver, "user");
    let mut email = if user.is_empty() {
        String::new()
    } else {
        text(&row_of(ctx, "User", user)?, "email").to_string()
    };
    let employee = text(&driver, "employee");
    if email.is_empty() && !employee.is_empty() {
        let row = row_of(ctx, "Employee", employee)?;
        if permissions::has_permission(ctx, "Employee", Perm::Read, Some(&row))? {
            let company = text(&row, "company_email");
            email = if company.is_empty() {
                text(&row, "prefered_email")
            } else {
                company
            }
            .to_string();
        }
    }
    Ok(json!({"email": optional(&email)}))
}

/// Mendaftarkan fungsi whitelist Delivery Trip.
pub(crate) fn register(reg: &mut Registry) {
    const BASE: &str = "erpnext.stock.doctype.delivery_trip.delivery_trip";
    reg.whitelist(
        &format!("{BASE}.get_contact_and_address"),
        Method::new(get_contact_and_address),
    )
    .whitelist(
        &format!("{BASE}.get_contact_display"),
        Method::new(get_contact_display),
    )
    .whitelist(&format!("{BASE}.get_driver_email"), Method::new(get_driver_email));
}
