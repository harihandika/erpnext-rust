//! `TransactionBase.set_customer_details` (`utilities/transaction_base.py`): nama, wilayah, grup, alamat, dan
//! kontak bawaan pelanggan. Dipakai Warranty Claim, Maintenance Schedule, dan Maintenance Visit.
//!
//! Inti tidak memberi tahu field mana yang dikirim klien, jadi field dianggap tidak dikirim bila kosong atau sama
//! dengan nilai tersimpan. Belum: `address_display` (render template alamat).

use frappe_core::document::{self, Controller};
use frappe_core::meta::serde_json::Value;
use frappe_core::permissions::{self, Perm};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use crate::util::{find, get_row, int, text};

/// Field pelanggan pada dokumen.
#[derive(Debug, Clone, Default)]
pub struct CustomerDetails {
    /// Pelanggan.
    pub customer: Option<String>,
    /// Nama pelanggan.
    pub customer_name: Option<String>,
    /// Wilayah.
    pub territory: Option<String>,
    /// Grup pelanggan.
    pub customer_group: Option<String>,
    /// Alamat.
    pub customer_address: Option<String>,
    /// Kontak.
    pub contact_person: Option<String>,
    /// Nama kontak.
    pub contact_display: Option<String>,
    /// Ponsel kontak.
    pub contact_mobile: Option<String>,
    /// Email kontak.
    pub contact_email: Option<String>,
}

/// Dokumen yang punya field [`CustomerDetails`].
pub trait HasCustomer {
    /// Nilai saat ini.
    fn customer_details(&self) -> CustomerDetails;
    /// Menulis kembali nilainya (tanpa `customer`).
    fn set_details(&mut self, details: CustomerDetails);
}

/// Implementasi [`HasCustomer`] untuk struct hasil codegen.
#[macro_export]
macro_rules! has_customer {
    ($type:ty) => {
        impl $crate::customer::HasCustomer for $type {
            fn customer_details(&self) -> $crate::customer::CustomerDetails {
                $crate::customer::CustomerDetails {
                    customer: self.customer.clone(),
                    customer_name: self.customer_name.clone(),
                    territory: self.territory.clone(),
                    customer_group: self.customer_group.clone(),
                    customer_address: self.customer_address.clone(),
                    contact_person: self.contact_person.clone(),
                    contact_display: self.contact_display.clone(),
                    contact_mobile: self.contact_mobile.clone(),
                    contact_email: self.contact_email.clone(),
                }
            }

            fn set_details(&mut self, details: $crate::customer::CustomerDetails) {
                self.customer_name = details.customer_name;
                self.territory = details.territory;
                self.customer_group = details.customer_group;
                self.customer_address = details.customer_address;
                self.contact_person = details.contact_person;
                self.contact_display = details.contact_display;
                self.contact_mobile = details.contact_mobile;
                self.contact_email = details.contact_email;
            }
        }
    };
}

fn filled(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

/// `set_values_not_sent`: isi `field` bila kosong atau tidak diubah sejak tersimpan.
fn set_unsent(field: &mut Option<String>, saved: Option<&Option<String>>, value: Option<String>) {
    if filled(field).is_empty() || saved.is_some_and(|s| filled(s) == filled(field)) {
        *field = value.filter(|v| !v.is_empty());
    }
}

/// Dokumen `doctype` (Address atau Contact) yang tertaut ke pihak `(party_type, party)`.
fn linked(ctx: &mut Ctx<'_>, doctype: &str, (party_type, party): (&str, &str)) -> Result<Vec<Row>> {
    let links = find(
        ctx,
        "Dynamic Link",
        &[
            ("parenttype", Value::from(doctype)),
            ("link_doctype", Value::from(party_type)),
            ("link_name", Value::from(party)),
        ],
    )?;
    let mut rows = Vec::new();
    for link in links {
        if let Some(row) = get_row(ctx, doctype, text(&link, "parent"))? {
            rows.push(row);
        }
    }
    Ok(rows)
}

/// Alamat utama (atau alamat aktif pertama) yang boleh dibaca pengguna.
pub fn default_address(ctx: &mut Ctx<'_>, party: (&str, &str)) -> Result<Option<String>> {
    let mut rows = linked(ctx, "Address", party)?;
    rows.retain(|r| int(r, "disabled") == 0);
    rows.sort_by_key(|r| std::cmp::Reverse(int(r, "is_primary_address")));
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    if !ctx.flags.ignore_permissions && !permissions::has_permission(ctx, "Address", Perm::Read, Some(row))? {
        return Ok(None);
    }
    Ok(Some(text(row, "name").to_string()))
}

/// `get_default_contact`: kontak utama atau penagihan.
pub fn default_contact(ctx: &mut Ctx<'_>, party: (&str, &str)) -> Result<Option<String>> {
    let mut rows = linked(ctx, "Contact", party)?;
    rows.retain(|r| int(r, "is_primary_contact") == 1 || int(r, "is_billing_contact") == 1);
    rows.sort_by_key(|r| std::cmp::Reverse((int(r, "is_primary_contact"), int(r, "is_billing_contact"))));
    Ok(rows.first().map(|r| text(r, "name").to_string()))
}

/// `set_customer_details`, dijalankan di `validate`.
pub fn set_customer_details<T: Controller + HasCustomer>(ctx: &mut Ctx<'_>, doc: &mut T) -> Result<()> {
    let saved = document::previous(ctx, doc)?.map(|p| p.customer_details());
    let saved = saved.as_ref();
    let mut details = doc.customer_details();
    let customer = filled(&details.customer).to_string();
    if !customer.is_empty() && saved.is_none_or(|s| filled(&s.customer) != customer) {
        let row = get_row(ctx, "Customer", &customer)?.unwrap_or_default();
        let value = |key: &str| Some(text(&row, key).to_string());
        set_unsent(
            &mut details.customer_name,
            saved.map(|s| &s.customer_name),
            value("customer_name"),
        );
        set_unsent(
            &mut details.territory,
            saved.map(|s| &s.territory),
            value("territory"),
        );
        set_unsent(
            &mut details.customer_group,
            saved.map(|s| &s.customer_group),
            value("customer_group"),
        );
        let address = default_address(ctx, ("Customer", &customer))?;
        set_unsent(
            &mut details.customer_address,
            saved.map(|s| &s.customer_address),
            address,
        );
        let contact = default_contact(ctx, ("Customer", &customer))?;
        set_unsent(
            &mut details.contact_person,
            saved.map(|s| &s.contact_person),
            contact,
        );
    }
    let person = filled(&details.contact_person).to_string();
    let changed = match saved {
        Some(s) => filled(&s.contact_person) != person,
        None => !person.is_empty(),
    };
    if changed {
        let row = get_row(ctx, "Contact", &person)?.unwrap_or_default();
        let value = |key: &str| Some(text(&row, key).to_string());
        set_unsent(
            &mut details.contact_display,
            saved.map(|s| &s.contact_display),
            value("full_name"),
        );
        set_unsent(
            &mut details.contact_mobile,
            saved.map(|s| &s.contact_mobile),
            value("mobile_no"),
        );
        set_unsent(
            &mut details.contact_email,
            saved.map(|s| &s.contact_email),
            value("email_id"),
        );
    }
    doc.set_details(details);
    Ok(())
}
