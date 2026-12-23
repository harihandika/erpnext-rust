//! Sinkronisasi dari Frappe CRM (CRM-04-002, CRM-09-008), port `crm/frappe_crm_api.py`: Prospect dan Customer dari
//! CRM Deal beserta Contact dan Address-nya.
//!
//! App "crm" tidak pernah terpasang di sini, jadi pemanggil harus ada di CRM Settings `allowed_users` dan Contact
//! disimpan tanpa cek izin. Beda dengan Python: galat tidak ditelan dan dicatat, tetapi membatalkan permintaan.

use frappe_core::document;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Registry, Result, resource};

use crate::util::{find, get_row, single_flag, text, throw};

/// `CUSTOMER_ALLOWED_FIELDS`.
const CUSTOMER_FIELDS: [&str; 8] = [
    "customer_name",
    "customer_group",
    "customer_type",
    "territory",
    "default_currency",
    "industry",
    "website",
    "crm_deal",
];

/// `validate_frappe_crm_sync`.
fn validate_sync(ctx: &mut Ctx<'_>) -> Result<()> {
    if !single_flag(ctx, "CRM Settings", "enable_frappe_crm_data_synchronization")? {
        return throw(
            "Frappe CRM data synchronization is not enabled on ERPNext. Contact System Manager of ERPNext.",
        );
    }
    let user = ctx.user.clone();
    let allowed = find(
        ctx,
        "Frappe CRM Allowed User",
        &[("parent", Value::from("CRM Settings"))],
    )?;
    if allowed.iter().any(|row| text(row, "user") == user) {
        return Ok(());
    }
    Err(Error::PermissionDenied(
        "User not allowed to synchronize data from Frappe CRM on ERPNext. Contact System Manager of ERPNext."
            .into(),
    ))
}

/// Nilai JSON yang boleh dikirim sebagai teks.
fn parsed(value: Option<&Value>) -> Result<Value> {
    match value {
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(serde_json::from_str(s)?),
        Some(Value::String(_)) | None => Ok(Value::Null),
        Some(other) => Ok(other.clone()),
    }
}

/// Hanya field yang ada di meta `doctype` dan berisi.
fn known_fields(ctx: &Ctx<'_>, doctype: &str, values: &[(&str, Value)]) -> Result<Row> {
    let meta = ctx.doctype(doctype)?;
    Ok(values
        .iter()
        .filter(|(key, value)| !value.is_null() && meta.field(key).is_some())
        .map(|(key, value)| ((*key).to_string(), value.clone()))
        .collect())
}

fn created_name(row: &Row) -> String {
    text(row, "name").to_string()
}

/// `contact_exists`: induk Contact Email atau Contact Phone yang cocok (email didahulukan).
fn existing_contact(ctx: &mut Ctx<'_>, email: &str, mobile: &str) -> Result<Option<String>> {
    for (doctype, field, value) in [
        ("Contact Email", "email_id", email),
        ("Contact Phone", "phone", mobile),
    ] {
        if value.is_empty() {
            continue;
        }
        if let Some(row) = find(ctx, doctype, &[(field, Value::from(value))])?.first() {
            return Ok(Some(text(row, "parent").to_string()).filter(|p| !p.is_empty()));
        }
    }
    Ok(None)
}

/// `link_doc`: tambahkan tautan ke dokumen `doctype`/`docname` bila belum ada; `None` bila sudah tertaut.
fn linked(ctx: &mut Ctx<'_>, owner: &str, name: &str, doctype: &str, docname: &str) -> Result<Option<Row>> {
    let meta = ctx.doctype(owner)?;
    let doc = document::load(ctx, meta, name)?.ok_or_else(|| Error::not_found(owner, name.to_string()))?;
    let mut links = doc
        .get("links")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let already = links
        .iter()
        .filter_map(Value::as_object)
        .any(|l| text(l, "link_doctype") == doctype && text(l, "link_name") == docname);
    if already {
        return Ok(None);
    }
    links.push(json!({"link_doctype": doctype, "link_name": docname, "link_title": docname}));
    let mut change = Row::new();
    change.insert("links".into(), Value::Array(links));
    Ok(Some(change))
}

fn save_link(ctx: &mut Ctx<'_>, owner: &str, name: &str, doctype: &str, docname: &str) -> Result<()> {
    if let Some(change) = linked(ctx, owner, name, doctype, docname)? {
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| resource::update_doc(ctx, owner, name, change),
        )?;
    }
    Ok(())
}

/// `create_contacts`.
fn create_contacts(
    ctx: &mut Ctx<'_>,
    contacts: &Value,
    organization: &str,
    doctype: &str,
    docname: &str,
) -> Result<()> {
    let Some(contacts) = contacts.as_array() else {
        return Ok(());
    };
    for contact in contacts.iter().filter_map(Value::as_object) {
        let (email, mobile) = (text(contact, "email"), text(contact, "mobile_no"));
        if let Some(name) = existing_contact(ctx, email, mobile)? {
            save_link(ctx, "Contact", &name, doctype, docname)?;
            continue;
        }
        let pick = |key: &str| contact.get(key).cloned().unwrap_or(Value::Null);
        let mut row = known_fields(
            ctx,
            "Contact",
            &[
                ("first_name", pick("full_name")),
                ("gender", pick("gender")),
                ("company_name", Value::from(organization)),
            ],
        )?;
        if !email.is_empty() {
            row.insert("email_ids".into(), json!([{"email_id": email, "is_primary": 1}]));
        }
        if !mobile.is_empty() {
            row.insert(
                "phone_nos".into(),
                json!([{"phone": mobile, "is_primary_mobile_no": 1}]),
            );
        }
        row.insert(
            "links".into(),
            json!([{"link_doctype": doctype, "link_name": docname, "link_title": docname}]),
        );
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| resource::create_doc(ctx, "Contact", row),
        )?;
    }
    Ok(())
}

/// `create_address`: Address baru, atau yang sudah ada ditautkan ke dokumen.
fn create_address(ctx: &mut Ctx<'_>, doctype: &str, docname: &str, address: &Value) -> Result<()> {
    let Some(address) = address.as_object() else {
        return Ok(());
    };
    let name = text(address, "name");
    if get_row(ctx, "Address", name)?.is_some() {
        return save_link(ctx, "Address", name, doctype, docname);
    }
    let values: Vec<(&str, Value)> = [
        "address_title",
        "address_type",
        "address_line1",
        "address_line2",
        "city",
        "county",
        "state",
        "pincode",
        "country",
    ]
    .into_iter()
    .filter(|key| !text(address, key).is_empty())
    .map(|key| (key, Value::from(text(address, key))))
    .collect();
    let mut row = known_fields(ctx, "Address", &values)?;
    row.insert(
        "links".into(),
        json!([{"link_doctype": doctype, "link_name": docname}]),
    );
    ctx.with_flags(
        |f| f.ignore_mandatory = true,
        |ctx| resource::create_doc(ctx, "Address", row),
    )?;
    Ok(())
}

/// `create_prospect_against_crm_deal`: nama Prospect untuk organisasi deal (dibuat bila belum ada).
pub fn create_prospect_against_crm_deal(ctx: &mut Ctx<'_>, args: Row) -> Result<String> {
    validate_sync(ctx)?;
    let pick = |key: &str| args.get(key).cloned().unwrap_or(Value::Null);
    let company_name = Some(text(&args, "organization"))
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| text(&args, "lead_name"))
        .to_string();
    let deal_owner = text(&args, "deal_owner").to_string();
    let owner = find(ctx, "User", &[("email", Value::from(deal_owner.as_str()))])?
        .first()
        .map(|r| text(r, "name").to_string())
        .filter(|_| !deal_owner.is_empty())
        .unwrap_or(deal_owner);
    let existing = find(
        ctx,
        "Prospect",
        &[("company_name", Value::from(company_name.as_str()))],
    )?
    .first()
    .map(created_name);
    let name = match existing {
        Some(name) => name,
        None => {
            let row = known_fields(
                ctx,
                "Prospect",
                &[
                    ("company_name", Value::from(company_name.as_str())),
                    ("no_of_employees", pick("no_of_employees")),
                    ("prospect_owner", Value::from(owner)),
                    ("company", pick("erpnext_company")),
                    ("crm_deal", pick("crm_deal")),
                    ("territory", pick("territory")),
                    ("industry", pick("industry")),
                    ("website", pick("website")),
                    ("annual_revenue", pick("annual_revenue")),
                ],
            )?;
            created_name(&resource::create_doc(ctx, "Prospect", row)?)
        }
    };
    let contacts = parsed(args.get("contacts"))?;
    create_contacts(ctx, &contacts, &company_name, "Prospect", &name)?;
    let address = parsed(args.get("address"))?;
    create_address(ctx, "Prospect", &name, &address)?;
    Ok(name)
}

/// `create_customer`: nama Customer (dibuat bila belum ada), lalu Contact dan Address ditautkan.
pub fn create_customer(ctx: &mut Ctx<'_>, args: Row) -> Result<String> {
    validate_sync(ctx)?;
    let data = match args.get("customer_data") {
        Some(Value::Object(data)) => data.clone(),
        _ => args,
    };
    let customer_name = text(&data, "customer_name");
    let existing = find(ctx, "Customer", &[("customer_name", Value::from(customer_name))])?
        .first()
        .map(created_name);
    let name = match existing {
        Some(name) => name,
        None => {
            let values: Vec<(&str, Value)> = CUSTOMER_FIELDS
                .into_iter()
                .map(|key| (key, data.get(key).cloned().unwrap_or(Value::Null)))
                .collect();
            let row = known_fields(ctx, "Customer", &values)?;
            let created = ctx.with_flags(
                |f| f.ignore_permissions = true,
                |ctx| resource::create_doc(ctx, "Customer", row),
            )?;
            created_name(&created)
        }
    };
    let contacts = parsed(data.get("contacts"))?;
    create_contacts(ctx, &contacts, &name, "Customer", &name)?;
    let address = parsed(data.get("address"))?;
    create_address(ctx, "Customer", &name, &address)?;
    Ok(name)
}

/// Mendaftarkan fungsi whitelist `crm/frappe_crm_api.py`.
pub fn register(reg: &mut Registry) {
    reg.whitelist(
        "erpnext.crm.frappe_crm_api.create_prospect_against_crm_deal",
        Method::new(create_prospect_against_crm_deal),
    );
    reg.whitelist(
        "erpnext.crm.frappe_crm_api.create_customer",
        Method::new(create_customer),
    );
}
