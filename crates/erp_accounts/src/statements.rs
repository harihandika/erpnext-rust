//! Bagian Process Statement Of Accounts yang tidak butuh PDF atau surel: pilih pelanggan dan alamat surelnya.
//!
//! Belum: render PDF, kirim surel, dan job otomatisnya.

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::method::Method;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Registry, Result, permissions};

use crate::common::{flag, require, row_of, text, throw};

/// Email kontak penagihan terbaru milik pelanggan (`""` bila tidak ada).
fn billing_email(ctx: &mut Ctx<'_>, customer: &str) -> Result<String> {
    let filters = [
        ("parenttype", Value::from("Contact")),
        ("link_doctype", Value::from("Customer")),
        ("link_name", Value::from(customer)),
    ];
    let mut contacts = Vec::new();
    for link in ctx.store.find("Dynamic Link", &filters)? {
        let contact = row_of(ctx, "Contact", text(&link, "parent"))?;
        if flag(&contact, "is_billing_contact") {
            contacts.push(contact);
        }
    }
    contacts.sort_by(|a, b| text(b, "creation").cmp(text(a, "creation")));
    for contact in contacts {
        let filters = [("parent", Value::from(text(&contact, "name")))];
        if let Some(row) = ctx.store.find("Contact Email", &filters)?.first() {
            return Ok(text(row, "email_id").to_string());
        }
    }
    Ok(String::new())
}

/// Nama grup beserta turunannya.
fn group_members(ctx: &mut Ctx<'_>, doctype: &str, parent_field: &str, name: &str) -> Result<Vec<String>> {
    let mut out = vec![name.to_string()];
    let mut next = 0;
    while next < out.len() {
        let filters = [(parent_field, Value::from(out[next].as_str()))];
        for child in ctx.store.find(doctype, &filters)? {
            let name = text(&child, "name").to_string();
            if !out.contains(&name) {
                out.push(name);
            }
        }
        next += 1;
    }
    Ok(out)
}

/// `fetch_customers`.
fn fetch_customers(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let collection = text(args, "customer_collection");
    let name = text(args, "collection_name");
    let mandatory = flag(args, "primary_mandatory");
    let customers = permissions::get_list(ctx, "Customer", &[])?;
    let selected: Vec<Row> = match collection {
        "Sales Person" => {
            let people = group_members(ctx, "Sales Person", "parent_sales_person", name)?;
            let mut wanted = Vec::new();
            for person in people {
                let filters = [
                    ("parenttype", Value::from("Customer")),
                    ("sales_person", Value::from(person.as_str())),
                ];
                for row in ctx.store.find("Sales Team", &filters)? {
                    wanted.push(text(&row, "parent").to_string());
                }
            }
            let out: Vec<Row> = customers
                .into_iter()
                .filter(|c| wanted.iter().any(|w| w == text(c, "name")))
                .collect();
            if out.is_empty() {
                return throw("No Customers found with selected options.");
            }
            out
        }
        "Sales Partner" => customers
            .into_iter()
            .filter(|c| text(c, "default_sales_partner") == name)
            .collect(),
        "Customer Group" | "Territory" => {
            let (parent, field) = if collection == "Territory" {
                ("parent_territory", "territory")
            } else {
                ("parent_customer_group", "customer_group")
            };
            let members = group_members(ctx, collection, parent, name)?;
            customers
                .into_iter()
                .filter(|c| !flag(c, "disabled") && members.iter().any(|m| m == text(c, field)))
                .collect()
        }
        _ => return throw(format!("Invalid collection {collection}")),
    };
    let mut out = Vec::new();
    for customer in selected {
        let primary = text(&customer, "email_id").to_string();
        if mandatory && primary.is_empty() {
            continue;
        }
        let billing = billing_email(ctx, text(&customer, "name"))?;
        out.push(json!({
            "name": customer.get("name"), "customer_name": customer.get("customer_name"),
            "primary_email": primary, "billing_email": billing,
        }));
    }
    Ok(Value::from(out))
}

/// `get_customer_emails`.
fn customer_emails(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let name = text(args, "customer_name");
    require(ctx, "Customer", Perm::Read, name)?;
    let both = args
        .get("billing_and_primary")
        .is_none_or(|v| frappe_core::num::cint(v, 1) != 0 && v != &Value::Bool(false));
    let billing = billing_email(ctx, name)?;
    if billing.is_empty() {
        if both {
            return throw(format!("No billing email found for customer: {name}"));
        }
        return Ok(Value::from(""));
    }
    if !both {
        return Ok(Value::from(billing));
    }
    let primary = text(&row_of(ctx, "Customer", name)?, "email_id").to_string();
    if primary.is_empty() && flag(args, "primary_mandatory") {
        return throw(format!("No primary email found for customer: {name}"));
    }
    Ok(json!([primary, billing]))
}

pub fn register(reg: &mut Registry) {
    let path = |name: &str| {
        format!("erpnext.accounts.doctype.process_statement_of_accounts.process_statement_of_accounts.{name}")
    };
    reg.whitelist(
        &path("fetch_customers"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, "Process Statement Of Accounts", Perm::Read, "")?;
            fetch_customers(ctx, &args)
        }),
    );
    reg.whitelist(
        &path("get_customer_emails"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| customer_emails(ctx, &args)),
    );
}
