//! Fungsi whitelist Support untuk `/api/method` (SUP-09) dan mapper Issue -> Task (SUP-06-001).
//!
//! Belum: `split_issue` dan `make_issue_from_communication` (perlu Communication). `get_user_time` memakai waktu
//! sistem: zona waktu pengguna belum ada di inti.

use std::collections::BTreeSet;

use frappe_core::document;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::permissions::{self, Perm};
use frappe_core::{Ctx, Error, Registry, Result, Row, collab, single};

use crate::sla::{sla_entities, tracking};
use crate::util::{find, get_row, int, text, throw};
use crate::{Issue, ServiceLevelAgreement, issue};

/// `make_task`: Task baru (belum disimpan) dari Issue; field bernama sama disalin seperti `get_mapped_doc`.
pub fn make_task(ctx: &mut Ctx<'_>, source_name: &str) -> Result<Row> {
    let source = get_row(ctx, Issue::DOCTYPE, source_name)?
        .ok_or_else(|| Error::not_found(Issue::DOCTYPE, source_name.to_string()))?;
    permissions::check(ctx, Issue::DOCTYPE, Perm::Read, Some(&source))?;
    permissions::check(ctx, "Task", Perm::Create, None)?;
    let from = ctx.doctype(Issue::DOCTYPE)?;
    let to = ctx.doctype("Task")?;
    let mut target = Row::new();
    target.insert("doctype".into(), Value::from("Task"));
    target.insert("docstatus".into(), Value::from(0));
    for field in from.value_fields().filter(|f| !f.no_copy) {
        let name = field.fieldname.as_str();
        let value = source
            .get(name)
            .filter(|v| !v.is_null() && v.as_str() != Some(""));
        let wanted = to.field(name).is_some_and(|f| f.fieldtype.stores_value());
        if let Some(value) = value.filter(|_| wanted) {
            target.insert(name.to_string(), value.clone());
        }
    }
    Ok(target)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct StatusArgs {
    name: String,
    status: String,
}

fn set_status(ctx: &mut Ctx<'_>, args: StatusArgs) -> Result<()> {
    issue::set_status(ctx, &args.name, &args.status)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct MultipleStatusArgs {
    names: Value,
    status: String,
}

fn set_multiple_status(ctx: &mut Ctx<'_>, args: MultipleStatusArgs) -> Result<()> {
    let names = match args.names {
        Value::String(text) => serde_json::from_str::<Value>(&text)?,
        other => other,
    };
    let Value::Array(names) = names else {
        return throw("Invalid name");
    };
    let mut checked = Vec::new();
    for name in &names {
        let Some(name) = name.as_str() else {
            return Err(Error::PermissionDenied("Invalid name".into()));
        };
        checked.push(name);
    }
    issue::set_multiple_status(ctx, &checked, &args.status)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct SourceArgs {
    source_name: String,
}

fn make_task_method(ctx: &mut Ctx<'_>, args: SourceArgs) -> Result<Row> {
    make_task(ctx, &args.source_name)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct FilterArgs {
    doctype: String,
    name: String,
    customer: Option<String>,
}

/// `get_service_level_agreement_filters`: prioritas perjanjian `name` dan perjanjian yang boleh dipilih.
fn get_service_level_agreement_filters(ctx: &mut Ctx<'_>, args: FilterArgs) -> Result<Value> {
    permissions::check(ctx, &args.doctype, Perm::Read, None)?;
    if !tracking(ctx)? {
        return Ok(Value::Null);
    }
    let customer = args.customer.as_deref().filter(|c| !c.is_empty());
    let entities = match customer {
        Some(customer) => {
            let mut entities = sla_entities(ctx, customer)?;
            entities.push(String::new());
            entities
        }
        None => Vec::new(),
    };
    let agreements: Vec<Value> = find(
        ctx,
        ServiceLevelAgreement::DOCTYPE,
        &[
            ("document_type", Value::from(args.doctype.as_str())),
            ("enabled", Value::from(1)),
        ],
    )?
    .iter()
    .filter(|row| {
        int(row, "default_service_level_agreement") == 1 || entities.iter().any(|e| e == text(row, "entity"))
    })
    .map(|row| Value::from(text(row, "name")))
    .collect();
    let priorities: Vec<Value> = find(
        ctx,
        "Service Level Priority",
        &[("parent", Value::from(args.name.as_str()))],
    )?
    .iter()
    .map(|row| Value::from(text(row, "priority")))
    .collect();
    Ok(json!({"priority": priorities, "service_level_agreements": agreements}))
}

/// `get_sla_doctypes`: DocType yang punya perjanjian aktif.
fn get_sla_doctypes(ctx: &mut Ctx<'_>, _args: Row) -> Result<Vec<String>> {
    let doctypes: BTreeSet<String> = find(
        ctx,
        ServiceLevelAgreement::DOCTYPE,
        &[("enabled", Value::from(1))],
    )?
    .iter()
    .map(|row| text(row, "document_type").to_string())
    .filter(|d| !d.is_empty())
    .collect();
    Ok(doctypes.into_iter().collect())
}

fn get_user_time(ctx: &mut Ctx<'_>, _args: Row) -> Result<String> {
    Ok(ctx.now().format("%Y-%m-%d %H:%M:%S%.6f").to_string())
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct ResetArgs {
    doctype: String,
    docname: String,
    reason: String,
}

/// `reset_service_level_agreement`: tenggat dihitung ulang dari sekarang (hanya Issue yang punya field SLA).
fn reset_service_level_agreement(ctx: &mut Ctx<'_>, args: ResetArgs) -> Result<()> {
    let allowed = single::get_value(ctx, "Support Settings", "allow_resetting_service_level_agreement")?;
    if frappe_core::num::cint(&allowed, 0) == 0 {
        return throw("Allow Resetting Service Level Agreement from Support Settings.");
    }
    if args.doctype != Issue::DOCTYPE {
        return throw(format!("{} has no Service Level Agreement", args.doctype));
    }
    let mut doc: Issue = document::get(ctx, &args.docname)?;
    permissions::check_doc(ctx, &doc, Perm::Write)?;
    let message = format!(" resetted Service Level Agreement - {}", args.reason);
    ctx.with_flags(
        |f| f.ignore_permissions = true,
        |ctx| collab::add_comment(ctx, Issue::DOCTYPE, &args.docname, "Info", &message),
    )?;
    doc.service_level_agreement_creation = Some(ctx.now());
    document::save(ctx, &mut doc)
}

const ISSUE: &str = "erpnext.support.doctype.issue.issue";
const SLA: &str = "erpnext.support.doctype.service_level_agreement.service_level_agreement";

/// Mendaftarkan fungsi whitelist Support.
pub fn register(reg: &mut Registry) {
    let post = |m: Method| m.methods(&["POST"]);
    reg.whitelist(&format!("{ISSUE}.set_status"), post(Method::new(set_status)));
    reg.whitelist(
        &format!("{ISSUE}.set_multiple_status"),
        post(Method::new(set_multiple_status)),
    );
    reg.whitelist(&format!("{ISSUE}.make_task"), Method::new(make_task_method));
    reg.whitelist(
        &format!("{SLA}.get_service_level_agreement_filters"),
        Method::new(get_service_level_agreement_filters),
    );
    reg.whitelist(&format!("{SLA}.get_sla_doctypes"), Method::new(get_sla_doctypes));
    reg.whitelist(&format!("{SLA}.get_user_time"), Method::new(get_user_time));
    reg.whitelist(
        &format!("{SLA}.reset_service_level_agreement"),
        post(Method::new(reset_service_level_agreement)),
    );
}
