//! Daftar transaksi portal (`erpnext/controllers/website_list_for_contact.py`, TRX-04-015): pihak (Customer atau
//! Supplier) milik pengguna portal, daftar transaksinya, permission website, role pengguna portal, dan tautan
//! Contact.
//!
//! Belum: konteks daftar Web Form (`get_list_context`, `get_webform_list_context`, butuh Web Form yang belum ada di
//! Rust), `set_indicator` per DocType (`indicator_color`/`indicator_title` kosong), dan pencarian `txt` selain nama
//! item.

use std::collections::BTreeSet;

use frappe_core::doctypes::Contact;
use frappe_core::meta::serde_json::{Map, Value, json};
use frappe_core::permissions::{self, Perm};
use frappe_core::query::{Filter, ListQuery, get_all, get_list};
use frappe_core::{Ctx, Result, document, store, users};

use crate::value::{float, record, round, rows, text};

/// Field yang ikut di baris daftar portal.
pub const PORTAL_ROW_FIELDS: [&str; 8] = [
    "name",
    "docstatus",
    "status",
    "modified",
    "currency",
    "grand_total",
    "rounded_total",
    "disable_rounded_total",
];

const RFQ: &str = "Request for Quotation";

fn strings(values: &[String]) -> Value {
    Value::Array(values.iter().map(|v| Value::from(v.as_str())).collect())
}

/// `get_customer_field_name`.
fn customer_field(doctype: &str) -> &'static str {
    if doctype == "Quotation" {
        "party_name"
    } else {
        "customer"
    }
}

fn has_field(ctx: &Ctx<'_>, doctype: &str, field: &str) -> bool {
    ctx.doctype(doctype).is_ok_and(|m| m.field(field).is_some())
}

/// `get_parents_for_user`: Customer/Supplier yang memuat `user` di tabel Portal User.
pub fn get_parents_for_user(ctx: &mut Ctx<'_>, parenttype: &str, user: &str) -> Result<Vec<String>> {
    let found = ctx.store.find(
        "Portal User",
        &[
            ("user", Value::from(user)),
            ("parenttype", Value::from(parenttype)),
        ],
    )?;
    Ok(found
        .iter()
        .filter_map(|r| r.get("parent").and_then(Value::as_str).map(str::to_string))
        .collect())
}

/// Pihak pengguna sesi untuk satu DocType; `None` bila DocType tidak punya field pihak itu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parties {
    /// Customer milik pengguna.
    pub customers: Option<Vec<String>>,
    /// Supplier milik pengguna.
    pub suppliers: Option<Vec<String>>,
}

impl Parties {
    fn customers(&self) -> &[String] {
        self.customers.as_deref().unwrap_or_default()
    }

    fn suppliers(&self) -> &[String] {
        self.suppliers.as_deref().unwrap_or_default()
    }
}

/// `get_customers_suppliers` untuk pengguna sesi.
pub fn get_customers_suppliers(ctx: &mut Ctx<'_>, doctype: &str) -> Result<Parties> {
    let has_supplier = has_field(ctx, doctype, "supplier");
    let has_customer = has_field(ctx, doctype, customer_field(doctype)) && !has_supplier;
    let user = ctx.user.clone();
    let roles = permissions::roles(ctx, &user)?;
    let (mut customers, mut suppliers) = (Vec::new(), Vec::new());
    if roles.iter().any(|r| r == "Supplier" || r == "Customer") {
        suppliers = get_parents_for_user(ctx, "Supplier", &user)?;
        customers = get_parents_for_user(ctx, "Customer", &user)?;
    } else if permissions::has_permission(ctx, doctype, Perm::Read, None)?
        && permissions::has_permission(ctx, "Customer", Perm::Read, None)?
    {
        customers = get_list(ctx, "Customer", &ListQuery::default())?
            .iter()
            .filter_map(|r| r.get("name").and_then(Value::as_str).map(str::to_string))
            .collect();
        suppliers = customers.clone();
    }
    Ok(Parties {
        customers: has_customer.then_some(customers),
        suppliers: has_supplier.then_some(suppliers),
    })
}

/// `has_website_permission`: pengguna portal hanya melihat dokumen pihaknya. Pengguna lain memakai permission biasa,
/// jadi hasilnya `false`.
pub fn has_website_permission(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<bool> {
    let user = ctx.user.clone();
    let roles = permissions::roles(ctx, &user)?;
    if !roles.iter().any(|r| r == "Supplier" || r == "Customer") {
        return Ok(false);
    }
    let parties = get_customers_suppliers(ctx, doctype)?;
    let Some(doc) = record(ctx, doctype, name)? else {
        return Ok(false);
    };
    let owns = |list: &[String], field: &str| list.iter().any(|p| p == text(&doc, field));
    if !parties.customers().is_empty()
        && owns(parties.customers(), customer_field(doctype))
        && (doctype != "Quotation" || text(&doc, "quotation_to") == "Customer")
    {
        return Ok(true);
    }
    Ok(!parties.suppliers().is_empty() && owns(parties.suppliers(), "supplier"))
}

/// Argumen [`get_transaction_list`].
#[derive(Debug, Clone)]
pub struct TransactionList {
    /// Filter tambahan.
    pub filters: Vec<Filter>,
    /// Baris yang dilewati.
    pub limit_start: usize,
    /// Banyaknya baris.
    pub limit_page_length: usize,
    /// Pencarian nama item.
    pub txt: Option<String>,
    /// Hanya nama dokumen (dipakai Web Form).
    pub custom: bool,
}

impl Default for TransactionList {
    fn default() -> Self {
        TransactionList {
            filters: Vec::new(),
            limit_start: 0,
            limit_page_length: 20,
            txt: None,
            custom: false,
        }
    }
}

/// `is_website_user`.
fn is_website_user(ctx: &mut Ctx<'_>) -> Result<bool> {
    let user = ctx.user.clone();
    if user == permissions::ADMINISTRATOR {
        return Ok(false);
    }
    Ok(store::get(ctx.store, "User", &user)?
        .is_some_and(|u| u.get("user_type").and_then(Value::as_str) == Some("Website User")))
}

fn list(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    query: &ListQuery,
    ignore_permissions: bool,
) -> Result<Vec<String>> {
    let found = if ignore_permissions {
        get_all(ctx, doctype, query)?
    } else {
        get_list(ctx, doctype, query)?
    };
    Ok(found
        .iter()
        .filter_map(|r| r.get("name").and_then(Value::as_str).map(str::to_string))
        .collect())
}

/// `get_list_for_transactions`: nama transaksi terbaru, ditambah hasil pencarian nama item.
fn names_for_transactions(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    request: &TransactionList,
    filters: Vec<Filter>,
    ignore_permissions: bool,
) -> Result<Vec<String>> {
    let mut query = ListQuery::filtered(filters).order_by("creation desc");
    query.limit_start = request.limit_start;
    query.limit = Some(request.limit_page_length);
    let mut names = list(ctx, doctype, &query, ignore_permissions)?;
    let Some(txt) = request.txt.as_deref().filter(|t| !t.is_empty()) else {
        return Ok(names);
    };
    let child = ctx
        .doctype(doctype)?
        .field("items")
        .and_then(|f| f.options.clone());
    let Some(child) = child else {
        return Ok(names);
    };
    let search =
        ListQuery::filtered(vec![Filter::new("item_name", "like", format!("%{txt}%"))]).fields(&["parent"]);
    let parents: BTreeSet<String> = get_all(ctx, &child, &search)?
        .iter()
        .filter_map(|r| r.get("parent").and_then(Value::as_str).map(str::to_string))
        .collect();
    if !parents.is_empty() {
        let parents: Vec<String> = parents.into_iter().collect();
        query.or_filters = vec![Filter::new("name", "in", strings(&parents))];
        names.extend(list(ctx, doctype, &query, ignore_permissions)?);
    }
    Ok(names)
}

/// `rfq_transaction_list`: RFQ yang dikirim ke salah satu `parties`, terbaru dulu.
fn rfq_names(ctx: &mut Ctx<'_>, parties: &[String], request: &TransactionList) -> Result<Vec<String>> {
    let query = ListQuery::filtered(vec![
        Filter::new("supplier", "in", strings(parties)),
        Filter::eq("docstatus", 1),
    ])
    .fields(&["parent"])
    .order_by("creation desc");
    let mut seen = BTreeSet::new();
    let mut names = Vec::new();
    for row in get_all(ctx, "Request for Quotation Supplier", &query)? {
        let parent = row.get("parent").and_then(Value::as_str).unwrap_or_default();
        if seen.insert(parent.to_string()) {
            names.push(parent.to_string());
        }
    }
    Ok(names
        .into_iter()
        .skip(request.limit_start)
        .take(request.limit_page_length)
        .collect())
}

/// `"{0}% Billed"` atau label penuh.
fn progress(value: f64, done: &str) -> String {
    if value == 100.0 {
        done.to_string()
    } else {
        format!("{}% {done}", frappe_core::float::py_repr(value))
    }
}

/// `post_process` dan `get_portal_row`: hanya field yang ditampilkan, supaya biaya dan margin tidak ikut.
fn portal_rows(ctx: &mut Ctx<'_>, doctype: &str, names: &[String]) -> Result<Vec<Value>> {
    let mut result = Vec::new();
    for name in names {
        let Some(doc) = crate::value::document(ctx, doctype, name)? else {
            continue;
        };
        let mut percent = 0.0;
        let mut status = Vec::new();
        let billed = float(&doc, "per_billed");
        if billed != 0.0 {
            percent += billed;
            status.push(progress(billed, "Billed"));
        }
        let delivered = float(&doc, "per_delivered");
        if delivered != 0.0 {
            let delivered = round(ctx, delivered, 2);
            percent += delivered;
            status.push(progress(delivered, "Delivered"));
        }
        let preview: Vec<&str> = rows(&doc, "items")
            .iter()
            .map(|i| text(i, "item_name"))
            .filter(|n| !n.is_empty())
            .collect();
        let mut row = Map::new();
        row.insert("doctype".into(), Value::from(doctype));
        for field in PORTAL_ROW_FIELDS {
            row.insert(field.into(), doc.get(field).cloned().unwrap_or(Value::Null));
        }
        row.insert("status_percent".into(), json!(percent));
        row.insert("status_display".into(), Value::from(status.join(", ")));
        row.insert("items_preview".into(), Value::from(preview.join(", ")));
        result.push(Value::Object(row));
    }
    Ok(result)
}

/// `get_transaction_list`: baris portal transaksi pengguna sesi, atau `{name}` bila `custom`.
pub fn get_transaction_list(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    request: &TransactionList,
) -> Result<Vec<Value>> {
    let mut filters = request.filters.clone();
    filters.push(if matches!(doctype, "Supplier Quotation" | "Purchase Invoice") {
        Filter::new("docstatus", "<", 2)
    } else {
        Filter::eq("docstatus", 1)
    });
    let mut ignore_permissions = false;
    if (ctx.user != permissions::GUEST && is_website_user(ctx)?) || doctype == RFQ {
        let parties_doctype = if doctype == RFQ {
            "Request for Quotation Supplier"
        } else {
            doctype
        };
        let parties = get_customers_suppliers(ctx, parties_doctype)?;
        let (customers, suppliers) = (parties.customers(), parties.suppliers());
        if !customers.is_empty() {
            if doctype == "Quotation" {
                filters.push(Filter::eq("quotation_to", "Customer"));
                filters.push(Filter::new("party_name", "in", strings(customers)));
            } else {
                filters.push(Filter::new("customer", "in", strings(customers)));
            }
        } else if !suppliers.is_empty() {
            filters.push(Filter::new("supplier", "in", strings(suppliers)));
        } else if !request.custom {
            return Ok(Vec::new());
        }
        if doctype == RFQ {
            let list = if customers.is_empty() {
                suppliers
            } else {
                customers
            };
            let names = rfq_names(ctx, list, request)?;
            return portal_rows(ctx, doctype, &names);
        }
        // Customer dan supplier tidak punya akses langsung ke DocType internal.
        ignore_permissions = true;
        if customers.is_empty() && suppliers.is_empty() && request.custom {
            ignore_permissions = false;
            filters.clear();
        }
    }
    let names = names_for_transactions(ctx, doctype, request, filters, ignore_permissions)?;
    if request.custom {
        return Ok(names.iter().map(|n| json!({"name": n})).collect());
    }
    portal_rows(ctx, doctype, &names)
}

/// `add_role_for_portal_user`: dipanggil untuk baris Portal User baru di Customer/Supplier.
pub fn add_role_for_portal_user(ctx: &mut Ctx<'_>, user: &str, role: &str) -> Result<()> {
    let filters = [("parent", Value::from(user)), ("role", Value::from(role))];
    if !ctx.store.find("Has Role", &filters)?.is_empty() {
        return Ok(());
    }
    let email = record(ctx, "User", user)?.map_or_else(String::new, |u| text(&u, "email").to_string());
    let session = ctx.user.clone();
    if !permissions::roles(ctx, &session)?
        .iter()
        .any(|r| r == "System Manager")
    {
        ctx.msgprint(format!("Please add {role} role to user {email}."));
        return Ok(());
    }
    users::add_roles(ctx, user, &[role])?;
    ctx.msgprint(format!("Added {role} role to user {email}."));
    Ok(())
}

/// Nama Contact yang `field`-nya (tanpa membedakan huruf) salah satu `emails`; hasilnya nilai `name_field`.
fn contacts_by_email(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    name_field: &str,
    emails: &[String],
) -> Result<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    for email in emails {
        let query = ListQuery::filtered(vec![Filter::new("email_id", "like", email.as_str())])
            .fields(&[name_field, "email_id"]);
        for row in get_all(ctx, doctype, &query)? {
            let value = row.get("email_id").and_then(Value::as_str).unwrap_or_default();
            if value.to_lowercase() == email.to_lowercase() {
                if let Some(name) = row.get(name_field).and_then(Value::as_str) {
                    found.insert(name.to_string());
                }
            }
        }
    }
    Ok(found)
}

/// Pengguna di tabel `portal_users`.
fn portal_users(doc: &Value) -> BTreeSet<String> {
    rows(doc, "portal_users")
        .iter()
        .filter(|p| !text(p, "user").is_empty())
        .map(|p| text(p, "user").to_string())
        .collect()
}

/// `link_portal_users_to_contacts`: Contact milik pengguna portal ditautkan ke pihak (`doc`). `before` adalah
/// dokumen sebelum disimpan.
pub fn link_portal_users_to_contacts(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    before: Option<&Value>,
) -> Result<()> {
    let linked = portal_users(doc);
    if linked.is_empty() || before.is_some_and(|b| portal_users(b) == linked) {
        return Ok(());
    }
    let mut emails = Vec::new();
    let mut contacts = BTreeSet::new();
    for user in &linked {
        if let Some(email) = record(ctx, "User", user)?.map(|u| text(&u, "email").to_string()) {
            if !email.is_empty() {
                emails.push(email);
            }
        }
        for row in ctx
            .store
            .find("Contact", &[("user", Value::from(user.as_str()))])?
        {
            if let Some(name) = row.get("name").and_then(Value::as_str) {
                contacts.insert(name.to_string());
            }
        }
    }
    contacts.extend(contacts_by_email(ctx, "Contact", "name", &emails)?);
    contacts.extend(contacts_by_email(ctx, "Contact Email", "parent", &emails)?);

    let party = text(doc, "name");
    for name in contacts {
        let Some(mut contact) = crate::value::document(ctx, "Contact", &name)? else {
            continue;
        };
        let exists = rows(&contact, "links")
            .iter()
            .any(|l| text(l, "link_doctype") == doctype && text(l, "link_name") == party);
        if exists {
            continue;
        }
        let mut link = Map::new();
        link.insert("link_doctype".into(), Value::from(doctype));
        link.insert("link_name".into(), Value::from(party));
        crate::value::append(&mut contact, "links", link);
        let mut typed: Contact = document::from_row(contact.as_object().cloned().unwrap_or_default())?;
        ctx.with_flags(
            |f| f.ignore_permissions = true,
            |ctx| document::save(ctx, &mut typed),
        )?;
    }
    Ok(())
}
