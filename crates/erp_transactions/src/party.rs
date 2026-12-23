//! Akun dan mata uang pihak (port bagian `erpnext/accounts/party.py` yang dipakai controller transaksi).
//!
//! Belum: cek permission akun (`check_account_permission`), akun uang muka, cache `frappe.local_cache`.

use frappe_core::meta::serde_json::Value;
use frappe_core::query::{Filter, ListQuery, get_all};
use frappe_core::{Ctx, Result};

use crate::value::{record, set, text, throw};

/// Company field akun bawaan piutang/hutang menurut jenis pihak.
fn default_account_field(party_type: &str) -> &'static str {
    if party_type == "Customer" {
        "default_receivable_account"
    } else {
        "default_payable_account"
    }
}

fn company_default(ctx: &mut Ctx<'_>, company: &str, field: &str) -> Result<Option<String>> {
    Ok(record(ctx, "Company", company)?.and_then(|c| set(&c, field).map(str::to_string)))
}

/// `get_party_account_from_settings`: `account` (atau `fieldname` lain) di tabel Party Account milik pihak.
pub fn party_account_from_settings(
    ctx: &mut Ctx<'_>,
    party_type: &str,
    party: &str,
    company: &str,
    fieldname: &str,
) -> Result<Option<String>> {
    if party.is_empty() || !ctx.registry.has("Party Account") {
        return Ok(None);
    }
    let rows = ctx.store.find(
        "Party Account",
        &[
            ("parenttype", Value::from(party_type)),
            ("parent", Value::from(party)),
            ("company", Value::from(company)),
        ],
    )?;
    Ok(rows
        .first()
        .and_then(|r| r.get(fieldname))
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .map(str::to_string))
}

/// Kolom baris GL pertama pihak di company (`get_party_gle_currency` / `get_party_gle_account`).
fn party_gle_field(
    ctx: &mut Ctx<'_>,
    party_type: &str,
    party: &str,
    company: &str,
    field: &str,
) -> Result<Option<String>> {
    if party.is_empty() || !ctx.registry.has("GL Entry") {
        return Ok(None);
    }
    let query = ListQuery::filtered(vec![
        Filter::eq("docstatus", 1),
        Filter::eq("company", company),
        Filter::eq("party_type", party_type),
        Filter::eq("party", party),
        Filter::eq("is_cancelled", 0),
    ])
    .fields(&[field])
    .limit(1);
    Ok(get_all(ctx, "GL Entry", &query)?
        .first()
        .and_then(|r| r.get(field))
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .map(str::to_string))
}

/// `get_party_gle_currency`: mata uang akun di GL pihak yang sudah ada.
pub fn party_gle_currency(
    ctx: &mut Ctx<'_>,
    party_type: &str,
    party: &str,
    company: &str,
) -> Result<Option<String>> {
    party_gle_field(ctx, party_type, party, company, "account_currency")
}

/// `find_party_account`: akun piutang/hutang pihak: dari pihak, dari grupnya, lalu bawaan Company. Bila pihak
/// sudah punya GL dengan mata uang lain, akun GL itu yang dipakai.
pub fn find_party_account(
    ctx: &mut Ctx<'_>,
    party_type: &str,
    party: &str,
    company: &str,
) -> Result<Option<String>> {
    if party_type.is_empty() {
        return throw("Party Type is mandatory");
    }
    if company.is_empty() {
        return throw("Please select a Company");
    }
    let trade = matches!(party_type, "Customer" | "Supplier");
    if party.is_empty() && trade {
        return company_default(ctx, company, default_account_field(party_type));
    }
    let mut account = party_account_from_settings(ctx, party_type, party, company, "account")?;
    if account.is_none() && trade {
        let (group_doctype, group_field) = if party_type == "Customer" {
            ("Customer Group", "customer_group")
        } else {
            ("Supplier Group", "supplier_group")
        };
        let group = record(ctx, party_type, party)?.map(|p| text(&p, group_field).to_string());
        if let Some(group) = group.filter(|g| !g.is_empty()) {
            account = party_account_from_settings(ctx, group_doctype, &group, company, "account")?;
        }
    }
    if account.is_none() && trade {
        account = company_default(ctx, company, default_account_field(party_type))?;
    }
    if let Some(existing) = party_gle_currency(ctx, party_type, party, company)? {
        let currency = match &account {
            Some(a) => record(ctx, "Account", a)?.map(|r| text(&r, "account_currency").to_string()),
            None => None,
        };
        if account.is_none() || currency.as_deref() != Some(existing.as_str()) {
            account = party_gle_field(ctx, party_type, party, company, "account")?;
        }
    }
    if account.is_none() {
        let account_type = record(ctx, "Party Type", party_type)?
            .map(|r| text(&r, "account_type").to_string())
            .unwrap_or_default();
        let field = if account_type == "Receivable" {
            "default_receivable_account"
        } else {
            "default_payable_account"
        };
        account = company_default(ctx, company, field)?;
    }
    Ok(account)
}

/// `get_party_account_currency`: mata uang akun piutang/hutang pihak.
pub fn party_account_currency(
    ctx: &mut Ctx<'_>,
    party_type: &str,
    party: &str,
    company: &str,
) -> Result<Option<String>> {
    let Some(account) = find_party_account(ctx, party_type, party, company)? else {
        return Ok(None);
    };
    Ok(record(ctx, "Account", &account)?.and_then(|r| set(&r, "account_currency").map(str::to_string)))
}

/// `doc.get_party()` (`PartyValidator.get_party`): jenis pihak menurut DocType, dan nama pihaknya (kosong bila
/// belum diisi).
pub fn get_party<'v>(ctx: &Ctx<'_>, doctype: &str, doc: &'v Value) -> Option<(&'static str, &'v str)> {
    let has_field = |field: &str| ctx.doctype(doctype).is_ok_and(|m| m.field(field).is_some());
    let party_type = match doctype {
        "Opportunity" | "Quotation" | "Sales Order" | "Delivery Note" | "Sales Invoice" => "Customer",
        "Supplier Quotation" | "Purchase Order" | "Purchase Receipt" | "Purchase Invoice" => "Supplier",
        _ if has_field("customer") => "Customer",
        _ if has_field("supplier") => "Supplier",
        _ => return None,
    };
    Some((party_type, text(doc, &party_type.to_ascii_lowercase())))
}

fn user_has_role(ctx: &mut Ctx<'_>, role: &str) -> Result<bool> {
    if role.is_empty() {
        return Ok(false);
    }
    let user = ctx.user.clone();
    Ok(frappe_core::permissions::roles(ctx, &user)?
        .iter()
        .any(|r| r == role))
}

/// `validate_party_frozen_disabled`: pihak nonaktif ditolak; pihak beku hanya untuk role di
/// `Company.role_allowed_for_frozen_entries`.
pub fn validate_party_frozen_disabled(
    ctx: &mut Ctx<'_>,
    company: &str,
    party_type: &str,
    party_name: &str,
) -> Result<()> {
    if party_type.is_empty() || party_name.is_empty() || !matches!(party_type, "Customer" | "Supplier") {
        return Ok(());
    }
    let Some(party) = record(ctx, party_type, party_name)? else {
        return Ok(());
    };
    if crate::value::flag(&party, "disabled") {
        return Err(frappe_core::Error::validation_kind(
            "PartyDisabled",
            format!("{party_type} {party_name} is disabled"),
        ));
    }
    if crate::value::flag(&party, "is_frozen") {
        let role = record(ctx, "Company", company)?
            .map(|c| text(&c, "role_allowed_for_frozen_entries").to_string())
            .unwrap_or_default();
        if !user_has_role(ctx, &role)? {
            return Err(frappe_core::Error::validation_kind(
                "PartyFrozen",
                format!("{party_type} {party_name} is frozen"),
            ));
        }
    }
    Ok(())
}

fn unscrub(field: &str) -> String {
    field
        .split('_')
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn dynamic_links(
    ctx: &mut Ctx<'_>,
    parenttype: &str,
    link_doctype: &str,
    link_name: &str,
) -> Result<Vec<String>> {
    if !ctx.registry.has("Dynamic Link") {
        return Ok(Vec::new());
    }
    Ok(ctx
        .store
        .find(
            "Dynamic Link",
            &[
                ("link_doctype", Value::from(link_doctype)),
                ("link_name", Value::from(link_name)),
                ("parenttype", Value::from(parenttype)),
            ],
        )?
        .iter()
        .filter_map(|r| r.get("parent").and_then(Value::as_str).map(str::to_string))
        .collect())
}

/// `PartyValidator.validate`: pihak aktif, akun pihak berbeda dari akun baris, mata uang dokumen cocok dengan
/// akun pihak, dan alamat/kontak milik pihak dan company. `company_currency` mata uang Company dokumen.
///
/// Belum: `validate_party_specific_items` (Party Specific Item).
pub fn validate_party(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value, company_currency: &str) -> Result<()> {
    let company = text(doc, "company").to_string();
    let party = get_party(ctx, doctype, doc).map(|(t, p)| (t, p.to_string()));
    if let Some((party_type, party)) = &party {
        validate_party_frozen_disabled(ctx, &company, party_type, party)?;
    }
    // validate_party_accounts
    if let Some((account_field, item_field)) = match doctype {
        "Sales Invoice" => Some(("debit_to", "income_account")),
        "Purchase Invoice" => Some(("credit_to", "expense_account")),
        _ => None,
    } {
        let account = text(doc, account_field);
        for item in crate::value::rows(doc, "items") {
            if text(item, item_field) == account {
                return throw(format!(
                    "Row {}: {} {} cannot be same as {} (Party Account) {}",
                    crate::value::int(item, "idx"),
                    unscrub(item_field),
                    text(item, item_field),
                    unscrub(account_field),
                    account
                ));
            }
        }
    }
    // validate_currency
    if let Some((party_type, party)) = party.as_ref().filter(|(_, p)| !p.is_empty()) {
        if let Some(currency) = set(doc, "currency") {
            if let Some(account_currency) = party_account_currency(ctx, party_type, party, &company)? {
                if account_currency != company_currency && currency != account_currency {
                    return Err(frappe_core::Error::validation_kind(
                        "InvalidCurrency",
                        format!(
                            "Accounting Entry for {party_type}: {party} can only be made in currency: {account_currency}"
                        ),
                    ));
                }
            }
        }
    }
    // validate_party_account_currency
    if matches!(doctype, "Sales Invoice" | "Purchase Invoice") && text(doc, "is_opening") != "Yes" {
        let (party_type, party_name) = party.clone().unwrap_or_default();
        let gle_currency = party_gle_currency(ctx, party_type, &party_name, &company)?;
        let account = text(
            doc,
            if doctype == "Sales Invoice" {
                "debit_to"
            } else {
                "credit_to"
            },
        );
        let account_currency = match record(ctx, "Account", account)? {
            Some(row) => set(&row, "account_currency")
                .map(str::to_string)
                .unwrap_or_else(|| company_currency.to_string()),
            None => company_currency.to_string(),
        };
        let allow_multi = crate::value::setting_flag(
            ctx,
            "Accounts Settings",
            "allow_multi_currency_invoices_against_single_party_account",
        )?;
        if gle_currency.is_none() && account_currency != text(doc, "currency") && !allow_multi {
            return throw(format!(
                "Party Account {account} currency ({account_currency}) and document currency ({}) should be same",
                text(doc, "currency")
            ));
        }
    }
    // validate_address_and_contact
    if let Some((party_type, party)) = party.as_ref().filter(|(_, p)| !p.is_empty()) {
        let (billing, shipping) = match *party_type {
            "Customer" => (text(doc, "customer_address"), text(doc, "shipping_address_name")),
            _ => (text(doc, "supplier_address"), ""),
        };
        if !billing.is_empty() || !shipping.is_empty() {
            let addresses = dynamic_links(ctx, "Address", party_type, party)?;
            if !billing.is_empty() && !addresses.iter().any(|a| a == billing) {
                return throw(format!("Billing Address does not belong to the {party}"));
            }
            if billing.is_empty() && !shipping.is_empty() && !addresses.iter().any(|a| a == shipping) {
                return throw(format!("Shipping Address does not belong to the {party}"));
            }
        }
        if let Some(contact) = set(doc, "contact_person") {
            let contacts = dynamic_links(ctx, "Contact", party_type, party)?;
            if !contacts.iter().any(|c| c == contact) {
                return throw(format!("Contact Person does not belong to the {party}"));
            }
        }
    }
    // validate_company_linked_addresses
    let fields: &[&str] = match doctype {
        "Quotation" | "Sales Order" | "Delivery Note" | "Sales Invoice" => {
            &["dispatch_address_name", "company_address"]
        }
        "Purchase Order" | "Purchase Receipt" | "Purchase Invoice" | "Supplier Quotation" => {
            &["billing_address", "shipping_address"]
        }
        _ => &[],
    };
    let drop_ship = matches!(
        doctype,
        "Purchase Order" | "Purchase Invoice" | "Sales Order" | "Sales Invoice"
    ) && crate::value::rows(doc, "items")
        .iter()
        .any(|i| crate::value::flag(i, "delivered_by_supplier"));
    for field in fields {
        if drop_ship && matches!(*field, "dispatch_address_name" | "shipping_address") {
            continue;
        }
        if let Some(address) = set(doc, field) {
            let linked = dynamic_links(ctx, "Address", "Company", &company)?;
            if !linked.iter().any(|a| a == address) {
                let label = ctx
                    .doctype(doctype)
                    .ok()
                    .and_then(|m| m.field(field))
                    .and_then(|f| f.label.clone())
                    .unwrap_or_else(|| unscrub(field));
                return throw(format!("{label} does not belong to the Company {company}."));
            }
        }
    }
    Ok(())
}
