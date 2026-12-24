//! Company Restriction (STK-08-006, STK-08-007): master (Item, Customer, Supplier) yang dibatasi ke company
//! tertentu tidak bisa dipakai di dokumen company lain. Port `doctype/company_restriction/company_restriction.py`.
//!
//! Belum: `has_permission` dan `permission_query_conditions` master maupun dokumen turunannya.

use std::collections::BTreeSet;

use frappe_core::document::DocEvent;
use frappe_core::meta::FieldType;
use frappe_core::meta::serde_json::Value;
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Registry, Result, permissions};

use crate::common::{flag, text};

const RESTRICTABLE: [&str; 3] = ["Item", "Customer", "Supplier"];

/// `COMPANY_RESTRICTION_EXEMPT_DOCTYPES`, ditambah DocType `in_create` yang hanya dibuat oleh transaksi.
const EXEMPT: [&str; 16] = [
    "Asset",
    "Bank Transaction",
    "Communication",
    "Exchange Rate Revaluation",
    "Landed Cost Voucher",
    "POS Closing Entry",
    "POS Invoice Merge Log",
    "Payment Reconciliation",
    "Process Payment Reconciliation",
    "Repost Accounting Ledger",
    "Repost Item Valuation",
    "Repost Payment Ledger",
    "Serial No",
    "Serial and Batch Bundle",
    "Unreconcile Payment",
    "Stock Ledger Entry",
];

/// Referensi master per DocType, urut sesuai kemunculan.
type References = Vec<(&'static str, BTreeSet<String>)>;

/// Field Link/Dynamic Link `meta` yang menunjuk master: `(field, master, field pemilih DocType)`.
fn master_links(ctx: &Ctx<'_>, doctype: &str) -> Vec<(String, &'static str, Option<String>)> {
    let Ok(meta) = ctx.registry.get(doctype) else {
        return Vec::new();
    };
    let mut links = Vec::new();
    for field in &meta.fields {
        let options = field.options.as_deref().unwrap_or("");
        match field.fieldtype {
            FieldType::Link => {
                if let Some(master) = RESTRICTABLE.iter().find(|m| **m == options) {
                    links.push((field.fieldname.clone(), *master, None));
                }
            }
            FieldType::DynamicLink => {
                for master in RESTRICTABLE {
                    links.push((field.fieldname.clone(), master, Some(options.to_string())));
                }
            }
            _ => {}
        }
    }
    links
}

fn collect(ctx: &Ctx<'_>, doctype: &str, rows: &[&Row], references: &mut References) {
    let links = master_links(ctx, doctype);
    for row in rows {
        for (field, master, selector) in &links {
            if selector.as_ref().is_some_and(|s| text(row, s) != *master) {
                continue;
            }
            let value = text(row, field);
            if value.is_empty() {
                continue;
            }
            match references.iter_mut().find(|(m, _)| m == master) {
                Some((_, names)) => {
                    names.insert(value.to_string());
                }
                None => references.push((master, BTreeSet::from([value.to_string()]))),
            }
        }
    }
}

/// `get_blocked_masters`: nama di `names` yang dibatasi dan tidak mengizinkan `company`.
pub fn blocked_masters(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    names: &BTreeSet<String>,
    company: &str,
) -> Result<Vec<String>> {
    if !ctx.registry.has(doctype) || !ctx.registry.has("Company Restriction") {
        return Ok(Vec::new());
    }
    let restricted: Vec<String> = ctx
        .store
        .find(doctype, &[("restrict_to_companies", Value::from(1))])?
        .iter()
        .map(|r| text(r, "name").to_string())
        .filter(|n| names.contains(n))
        .collect();
    if restricted.is_empty() {
        return Ok(Vec::new());
    }
    let filters = [
        ("parenttype", Value::from(doctype)),
        ("parentfield", Value::from("allowed_companies")),
        ("company", Value::from(company)),
    ];
    let allowed: BTreeSet<String> = ctx
        .store
        .find("Company Restriction", &filters)?
        .iter()
        .map(|r| text(r, "parent").to_string())
        .collect();
    let mut blocked: Vec<String> = restricted.into_iter().filter(|n| !allowed.contains(n)).collect();
    blocked.sort();
    Ok(blocked)
}

/// `comma_and` tanpa tanda kutip.
fn comma_and(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// `validate_transaction_company` (`doc_events` `*`.validate).
pub fn validate_transaction_company(ctx: &mut Ctx<'_>, doctype: &str, row: &mut Row) -> Result<()> {
    if EXEMPT.contains(&doctype) {
        return Ok(());
    }
    let company = text(row, "company").to_string();
    if company.is_empty() {
        return Ok(());
    }
    let Ok(meta) = ctx.registry.get(doctype) else {
        return Ok(());
    };
    let is_company = meta.fields.iter().any(|f| {
        f.fieldname == "company" && f.fieldtype == FieldType::Link && f.options.as_deref() == Some("Company")
    });
    if !is_company {
        return Ok(());
    }
    let tables: Vec<(String, String)> = meta
        .fields
        .iter()
        .filter(|f| f.fieldtype.is_table())
        .filter_map(|f| Some((f.fieldname.clone(), f.options.clone()?)))
        .collect();
    let mut references = References::new();
    collect(ctx, doctype, &[&*row], &mut references);
    for (field, child) in tables {
        let rows: Vec<&Row> = row
            .get(&field)
            .and_then(Value::as_array)
            .map(|rows| rows.iter().filter_map(Value::as_object).collect())
            .unwrap_or_default();
        collect(ctx, &child, &rows, &mut references);
    }
    for (master, names) in references {
        let blocked = blocked_masters(ctx, master, &names, &company)?;
        if !blocked.is_empty() {
            let names: Vec<String> = blocked.iter().map(|n| format!("<strong>{n}</strong>")).collect();
            return Err(Error::validation(format!(
                "{master} {} cannot be used with Company <strong>{company}</strong> because of Company \
                 Restrictions",
                comma_and(&names)
            )));
        }
    }
    Ok(())
}

/// Company yang boleh diatur pengguna (`get_allowed_companies`); `None` = tanpa batas.
pub(crate) fn allowed_companies(ctx: &mut Ctx<'_>, doctype: &str) -> Result<Option<Vec<String>>> {
    let rules = permissions::user_permissions(ctx)?;
    let allowed: Vec<String> = rules
        .get("Company")
        .map(|rules| {
            rules
                .iter()
                .filter(|r| r.applicable_for.is_empty() || r.applicable_for == doctype)
                .map(|r| r.doc.clone())
                .collect()
        })
        .unwrap_or_default();
    Ok((!allowed.is_empty()).then_some(allowed))
}

fn company_set<'a>(rows: impl Iterator<Item = &'a Row>) -> BTreeSet<String> {
    rows.map(|r| text(r, "company").to_string()).collect()
}

/// `validate_allowed_companies` (`doc_events` validate Item, Customer, Supplier).
pub fn validate_allowed_companies(ctx: &mut Ctx<'_>, doctype: &str, row: &mut Row) -> Result<()> {
    let empty = row
        .get("allowed_companies")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty);
    if !flag(row, "restrict_to_companies") {
        if !empty {
            row.insert("allowed_companies".to_string(), Value::Array(Vec::new()));
        }
    } else if empty && !ctx.flags.ignore_mandatory {
        return Err(Error::validation(
            "Allowed Companies is required when Restrict to Companies is checked",
        ));
    }
    if ctx.flags.ignore_permissions || !ctx.registry.has("Company Restriction") {
        return Ok(());
    }
    let Some(allowed) = allowed_companies(ctx, doctype)? else {
        return Ok(());
    };
    let filters = [
        ("parenttype", Value::from(doctype)),
        ("parentfield", Value::from("allowed_companies")),
        ("parent", Value::from(text(row, "name"))),
    ];
    let stored = ctx.store.find("Company Restriction", &filters)?;
    let previous = company_set(stored.iter());
    let current = company_set(
        row.get("allowed_companies")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object),
    );
    if let Some(company) = current
        .symmetric_difference(&previous)
        .find(|c| !allowed.contains(c))
    {
        return Err(Error::PermissionDenied(format!(
            "You are not permitted to add or remove Company {company} in Allowed Companies"
        )));
    }
    Ok(())
}

/// Mendaftarkan `doc_events`.
pub fn register(reg: &mut Registry) {
    reg.doc_event("*", DocEvent::Validate, validate_transaction_company);
    for doctype in RESTRICTABLE {
        reg.doc_event(doctype, DocEvent::Validate, validate_allowed_companies);
    }
}
