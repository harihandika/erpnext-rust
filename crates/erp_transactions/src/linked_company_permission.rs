//! User Permission Company untuk DocType yang hanya terkait company lewat link
//! (`erpnext/controllers/linked_company_permission.py`): dokumen yang menunjuk data company lain ditolak dan
//! disembunyikan dari list.

use frappe_core::meta::serde_json::Value;
use frappe_core::permissions::{DocHook, Perm, QueryHook, user_permissions};
use frappe_core::{Ctx, Registry, Result, Row, store};

#[derive(Debug, Clone, Copy)]
struct Link {
    field: &'static str,
    doctype: &'static str,
    /// Field penyimpan DocType bila `field` adalah Dynamic Link.
    doctype_field: Option<&'static str>,
}

const fn link(field: &'static str, doctype: &'static str) -> Link {
    Link {
        field,
        doctype,
        doctype_field: None,
    }
}

const fn reference(doctype: &'static str) -> Link {
    Link {
        field: "reference_docname",
        doctype,
        doctype_field: Some("reference_doctype"),
    }
}

/// `COMPANY_LINKS`.
const COMPANY_LINKS: [(&str, &[Link]); 10] = [
    ("Activity Cost", &[link("employee", "Employee")]),
    (
        "Asset Maintenance Log",
        &[link("asset_maintenance", "Asset Maintenance")],
    ),
    ("Asset Shift Allocation", &[link("asset", "Asset")]),
    (
        "Bank Guarantee",
        &[
            link("bank_account", "Bank Account"),
            link("account", "Account"),
            link("project", "Project"),
            reference("Sales Order"),
            reference("Purchase Order"),
        ],
    ),
    ("Delivery Schedule Item", &[link("sales_order", "Sales Order")]),
    ("Packing Slip", &[link("delivery_note", "Delivery Note")]),
    (
        "Process Payment Reconciliation Log",
        &[link("process_pr", "Process Payment Reconciliation")],
    ),
    (
        "Process Period Closing Voucher",
        &[link("parent_pcv", "Period Closing Voucher")],
    ),
    ("Process Subscription", &[link("subscription", "Subscription")]),
    ("Project Update", &[link("project", "Project")]),
];

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// `get_allowed_companies`: `None` bila pengguna tidak dibatasi company untuk `doctype`.
fn allowed_companies(ctx: &mut Ctx<'_>, doctype: &str) -> Result<Option<Vec<String>>> {
    let permissions = user_permissions(ctx)?;
    let allowed: Vec<String> = permissions
        .get("Company")
        .into_iter()
        .flatten()
        .filter(|p| p.applicable_for.is_empty() || p.applicable_for == doctype)
        .map(|p| p.doc.clone())
        .collect();
    Ok((!allowed.is_empty()).then_some(allowed))
}

fn permitted(ctx: &mut Ctx<'_>, index: usize, doc: &Row, ptype: Perm) -> Result<bool> {
    let (doctype, links) = COMPANY_LINKS[index];
    let Some(allowed) = allowed_companies(ctx, doctype)? else {
        return Ok(true);
    };
    // Link tersimpan ikut dicek untuk izin tulis, supaya dokumen company lain tidak bisa diambil alih dengan
    // mengarahkannya ke data company sendiri.
    let mut rows = vec![doc.clone()];
    if matches!(ptype, Perm::Write | Perm::Submit | Perm::Cancel) && !text(doc, "name").is_empty() {
        if let Some(stored) = store::get(ctx.store, doctype, text(doc, "name"))? {
            rows.push(stored);
        }
    }
    for row in &rows {
        for link in links {
            if link.doctype_field.is_some_and(|f| text(row, f) != link.doctype) {
                continue;
            }
            let name = text(row, link.field);
            if name.is_empty() || !ctx.registry.has(link.doctype) {
                continue;
            }
            let other = store::get(ctx.store, link.doctype, name)?.is_some_and(|r| {
                let company = text(&r, "company");
                !company.is_empty() && !allowed.iter().any(|a| a == company)
            });
            if other {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn check<const I: usize>(ctx: &mut Ctx<'_>, doc: &Row, ptype: Perm) -> Result<bool> {
    permitted(ctx, I, doc, ptype)
}

fn listed<const I: usize>(ctx: &mut Ctx<'_>, row: &Row) -> Result<bool> {
    permitted(ctx, I, row, Perm::Read)
}

const HOOKS: [(DocHook, QueryHook); 10] = [
    (check::<0>, listed::<0>),
    (check::<1>, listed::<1>),
    (check::<2>, listed::<2>),
    (check::<3>, listed::<3>),
    (check::<4>, listed::<4>),
    (check::<5>, listed::<5>),
    (check::<6>, listed::<6>),
    (check::<7>, listed::<7>),
    (check::<8>, listed::<8>),
    (check::<9>, listed::<9>),
];

/// Hook `has_permission` dan `permission_query_conditions` untuk DocType yang terdaftar.
pub fn register(reg: &mut Registry) -> &mut Registry {
    for ((doctype, _), (check, listed)) in COMPANY_LINKS.iter().zip(HOOKS) {
        if reg.has(doctype) {
            reg.has_permission_hook(doctype, check)
                .permission_query_hook(doctype, listed);
        }
    }
    reg
}
