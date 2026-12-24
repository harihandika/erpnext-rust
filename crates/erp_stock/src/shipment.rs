//! Shipment (STK-05-012, STK-09-034): validasi paket, pihak, Delivery Note, nilai barang, dan status. Port
//! `doctype/shipment/shipment.py`.
//!
//! Belum: `on_discard`.

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocStatus;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::method::Method;
use frappe_core::num::flt;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Perm, Registry, Result, permissions};

use crate::Shipment;
use crate::common::{Precision, decimal, flag, float, row_of, s, set, text, throw};

fn bold(text: &str) -> String {
    format!("<strong>{text}</strong>")
}

/// Party satu sisi kiriman.
struct Side<'a> {
    label: &'static str,
    kind: &'a mut Option<String>,
    company: &'a mut Option<String>,
    customer: &'a mut Option<String>,
    supplier: &'a mut Option<String>,
    shown: &'a mut Option<String>,
}

/// Isi `shown` dengan party sesuai jenisnya dan kosongkan party jenis lain.
fn resolve_party(side: Side<'_>) -> Result<(String, String)> {
    let kind = s(side.kind).to_string();
    let chosen = match kind.as_str() {
        "Company" => side.company.clone(),
        "Customer" => side.customer.clone(),
        "Supplier" => side.supplier.clone(),
        _ => None,
    };
    let Some(party) = chosen.filter(|p| !p.is_empty()) else {
        return throw(format!("{kind} is required for the {} party", side.label));
    };
    for (other, value) in [
        ("Company", side.company),
        ("Customer", side.customer),
        ("Supplier", side.supplier),
    ] {
        if other != kind {
            *value = None;
        }
    }
    *side.shown = Some(party.clone());
    Ok((kind, party))
}

fn is_linked(ctx: &mut Ctx<'_>, doctype: &str, name: &str, kind: &str, party: &str) -> Result<bool> {
    if !ctx.registry.has("Dynamic Link") {
        return Ok(false);
    }
    let filters = [
        ("parenttype", Value::from(doctype)),
        ("parent", Value::from(name)),
        ("link_doctype", Value::from(kind)),
        ("link_name", Value::from(party)),
    ];
    Ok(!ctx.store.find("Dynamic Link", &filters)?.is_empty())
}

impl Shipment {
    fn validate_weight(&self) -> Result<()> {
        for parcel in &self.shipment_parcel {
            let idx = parcel.base.idx;
            if parcel.weight <= Decimal::ZERO {
                return throw("Parcel weight cannot be 0");
            }
            if parcel.count < 1 {
                return throw(format!("Row #{idx}: Parcel count must be at least 1"));
            }
            for (label, value) in [
                ("Length (cm)", parcel.length),
                ("Width (cm)", parcel.width),
                ("Height (cm)", parcel.height),
            ] {
                if value < Decimal::ZERO {
                    return throw(format!("Row #{idx}: Parcel {label} cannot be negative"));
                }
            }
        }
        Ok(())
    }

    fn validate_pickup_time(&self, ctx: &mut Ctx<'_>, previous: Option<&Shipment>) -> Result<()> {
        if self
            .pickup_from
            .zip(self.pickup_to)
            .is_some_and(|(from, to)| to <= from)
        {
            return throw("Pickup To time should be greater than Pickup From time");
        }
        let changed = previous.is_none_or(|p| p.pickup_date != self.pickup_date);
        let today = ctx.now().date();
        if changed && self.pickup_date.unwrap_or(today) < today {
            return throw("Pickup Date cannot be before today");
        }
        Ok(())
    }

    fn validate_parties(&mut self, ctx: &mut Ctx<'_>, previous: Option<&Shipment>) -> Result<()> {
        let pickup = resolve_party(Side {
            label: "Pickup",
            kind: &mut self.pickup_from_type,
            company: &mut self.pickup_company,
            customer: &mut self.pickup_customer,
            supplier: &mut self.pickup_supplier,
            shown: &mut self.pickup,
        })?;
        let changed = previous.is_none_or(|p| {
            (&p.pickup_company, &p.pickup_customer, &p.pickup_supplier)
                != (&self.pickup_company, &self.pickup_customer, &self.pickup_supplier)
                || p.pickup_address_name != self.pickup_address_name
                || p.pickup_contact_name != self.pickup_contact_name
        });
        if changed {
            let links = [
                ("Address", set(&self.pickup_address_name)),
                ("Contact", set(&self.pickup_contact_name)),
            ];
            validate_links(ctx, &links, &pickup)?;
        }
        let delivery = resolve_party(Side {
            label: "Delivery",
            kind: &mut self.delivery_to_type,
            company: &mut self.delivery_company,
            customer: &mut self.delivery_customer,
            supplier: &mut self.delivery_supplier,
            shown: &mut self.delivery_to,
        })?;
        let changed = previous.is_none_or(|p| {
            (&p.delivery_company, &p.delivery_customer, &p.delivery_supplier)
                != (
                    &self.delivery_company,
                    &self.delivery_customer,
                    &self.delivery_supplier,
                )
                || p.delivery_address_name != self.delivery_address_name
                || p.delivery_contact_name != self.delivery_contact_name
        });
        if changed {
            let links = [
                ("Address", set(&self.delivery_address_name)),
                ("Contact", set(&self.delivery_contact_name)),
            ];
            validate_links(ctx, &links, &delivery)?;
        }
        Ok(())
    }

    fn validate_delivery_notes(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut seen: Vec<String> = Vec::new();
        for row in &mut self.shipment_delivery_note {
            let idx = row.base.idx;
            let note = s(&row.delivery_note).to_string();
            if seen.contains(&note) {
                return throw(format!(
                    "Row #{idx}: Delivery Note {} is added more than once",
                    bold(&note)
                ));
            }
            let found = row_of(ctx, "Delivery Note", &note)?;
            if found.get("docstatus").map_or(0, |v| frappe_core::num::cint(v, 0)) != 1 {
                return throw(format!(
                    "Row #{idx}: Delivery Note {} must be submitted",
                    bold(&note)
                ));
            }
            row.grand_total = found
                .get("base_grand_total")
                .map_or(Decimal::ZERO, |v| decimal(float(flt(v))));
            seen.push(note);
        }
        Ok(())
    }

    fn delivery_notes_value(&self) -> Decimal {
        self.shipment_delivery_note.iter().map(|r| r.grand_total).sum()
    }

    /// Nilai yang diisi pengguna dipertahankan; yang masih hasil hitungan diperbarui.
    fn set_value_of_goods(&mut self, ctx: &mut Ctx<'_>, previous: Option<&Shipment>) {
        let precision = Precision::of(ctx);
        let calculated = previous.is_some_and(|p| {
            p.value_of_goods == self.value_of_goods
                && precision.money(float(p.value_of_goods))
                    == precision.money(float(p.delivery_notes_value()))
        });
        if self.value_of_goods.is_zero() || calculated {
            self.value_of_goods = self.delivery_notes_value();
        }
    }

    fn set_status(&mut self, ctx: &mut Ctx<'_>, status: &str) -> Result<()> {
        self.status = Some(status.to_string());
        store::set_value(
            ctx.store,
            Shipment::DOCTYPE,
            &self.base.name,
            &[("status", Value::from(status))],
        )
    }
}

fn validate_links(
    ctx: &mut Ctx<'_>,
    links: &[(&str, Option<&str>)],
    (kind, party): &(String, String),
) -> Result<()> {
    for (doctype, name) in links {
        let Some(name) = name else {
            continue;
        };
        if !is_linked(ctx, doctype, name, kind, party)? {
            return throw(format!(
                "{doctype} {} is not linked to {kind} {}",
                bold(name),
                bold(party)
            ));
        }
    }
    Ok(())
}

impl Controller for Shipment {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let previous = document::previous(ctx, self)?;
        self.validate_weight()?;
        self.validate_pickup_time(ctx, previous.as_ref())?;
        self.validate_parties(ctx, previous.as_ref())?;
        self.validate_delivery_notes(ctx)?;
        self.set_value_of_goods(ctx, previous.as_ref());
        self.total_weight = self
            .shipment_parcel
            .iter()
            .filter(|p| p.count > 0)
            .map(|p| p.weight * Decimal::from(p.count))
            .sum();
        if self.base.docstatus == DocStatus::Draft {
            self.status = Some("Draft".to_string());
        }
        Ok(())
    }

    fn before_update_after_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let previous = document::previous(ctx, self)?;
        self.validate_pickup_time(ctx, previous.as_ref())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.shipment_parcel.is_empty() {
            return throw("Please enter Shipment Parcel information");
        }
        if self.value_of_goods <= Decimal::ZERO {
            return throw("Value of goods must be greater than 0");
        }
        self.set_status(ctx, "Submitted")
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.set_status(ctx, "Cancelled")
    }
}

/// Argumen `get_address_name` dan `get_contact_name`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct PartyArgs {
    /// DocType party.
    pub ref_doctype: String,
    /// Nama party.
    pub docname: String,
}

fn require_select(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<()> {
    let row = store::get(ctx.store, doctype, name)?.ok_or_else(|| Error::not_found(doctype, name))?;
    if permissions::has_permission(ctx, doctype, Perm::Select, Some(&row))?
        || permissions::has_permission(ctx, doctype, Perm::Read, Some(&row))?
    {
        return Ok(());
    }
    Err(Error::PermissionDenied("Insufficient Permission".into()))
}

/// Dokumen `doctype` (Address atau Contact) yang tertaut ke party.
pub(crate) fn linked_to(ctx: &mut Ctx<'_>, doctype: &str, kind: &str, party: &str) -> Result<Vec<Row>> {
    if !ctx.registry.has("Dynamic Link") || !ctx.registry.has(doctype) {
        return Ok(Vec::new());
    }
    let filters = [
        ("parenttype", Value::from(doctype)),
        ("link_doctype", Value::from(kind)),
        ("link_name", Value::from(party)),
    ];
    let names: Vec<String> = ctx
        .store
        .find("Dynamic Link", &filters)?
        .iter()
        .map(|r| text(r, "parent").to_string())
        .collect();
    let mut found = Vec::new();
    for name in names {
        if let Some(row) = store::get(ctx.store, doctype, &name)? {
            found.push(row);
        }
    }
    Ok(found)
}

/// `get_party_shipping_address`: alamat kirim utama, atau satu-satunya alamat bertipe Shipping.
pub fn get_address_name(ctx: &mut Ctx<'_>, args: PartyArgs) -> Result<Option<String>> {
    require_select(ctx, &args.ref_doctype, &args.docname)?;
    let mut found = linked_to(ctx, "Address", &args.ref_doctype, &args.docname)?;
    found.retain(|a| {
        !flag(a, "disabled") && (flag(a, "is_shipping_address") || text(a, "address_type") == "Shipping")
    });
    found.sort_by_key(|a| !flag(a, "is_shipping_address"));
    let chosen = found
        .first()
        .filter(|a| flag(a, "is_shipping_address") || found.len() == 1);
    Ok(chosen.map(|a| text(a, "name").to_string()))
}

/// `get_default_contact`: kontak utama party, atau kontak pertamanya.
pub fn get_contact_name(ctx: &mut Ctx<'_>, args: PartyArgs) -> Result<Option<String>> {
    require_select(ctx, &args.ref_doctype, &args.docname)?;
    let mut found = linked_to(ctx, "Contact", &args.ref_doctype, &args.docname)?;
    found.sort_by_key(|c| !flag(c, "is_primary_contact"));
    Ok(found.first().map(|c| text(c, "name").to_string()))
}

/// Argumen `get_company_contact`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct UserArgs {
    /// Nama User.
    pub user: String,
}

/// `get_company_contact`: nama dan kontak User untuk sisi Company.
pub fn get_company_contact(ctx: &mut Ctx<'_>, args: UserArgs) -> Result<Value> {
    if !permissions::has_permission(ctx, Shipment::DOCTYPE, Perm::Write, None)? {
        return Err(Error::PermissionDenied("Insufficient Permission".into()));
    }
    let user = row_of(ctx, "User", &args.user)?;
    let field = |name: &str| user.get(name).cloned().unwrap_or(Value::Null);
    let phone = if text(&user, "phone").is_empty() {
        field("mobile_no")
    } else {
        field("phone")
    };
    Ok(json!({
        "first_name": field("first_name"),
        "last_name": field("last_name"),
        "full_name": field("full_name"),
        "email": field("email"),
        "phone": phone,
        "mobile_no": field("mobile_no"),
    }))
}

/// Mendaftarkan fungsi whitelist Shipment.
pub(crate) fn register(reg: &mut Registry) {
    const BASE: &str = "erpnext.stock.doctype.shipment.shipment";
    reg.whitelist(&format!("{BASE}.get_address_name"), Method::new(get_address_name))
        .whitelist(&format!("{BASE}.get_contact_name"), Method::new(get_contact_name))
        .whitelist(
            &format!("{BASE}.get_company_contact"),
            Method::new(get_company_contact),
        );
}
