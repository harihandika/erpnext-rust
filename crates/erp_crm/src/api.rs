//! Fungsi whitelist CRM untuk `/api/method` (CRM-09).
//!
//! Method dokumen Python (`run_doc_method`) didaftarkan dengan path modulnya dan menerima `docs` (dokumen form).
//! Belum: yang butuh Communication (`make_lead_from_communication`, `make_opportunity_from_communication`) dan
//! `frappe_crm_api`.

use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::num::cint;
use frappe_core::permissions::{self, Perm};
use frappe_core::{Ctx, Error, Registry, Result, Row, document};

use crate::util::{can, find, get_row, text, throw};
use crate::{CrmNote, Lead, Opportunity, Prospect};
use crate::{campaign, contract, lead, mapper, opportunity, prospect};

/// Nilai form sebagai JSON: teks diurai, nilai lain apa adanya.
fn parsed(value: Value) -> Result<Value> {
    match value {
        Value::String(s) if s.trim_start().starts_with(['{', '[']) => Ok(serde_json::from_str(&s)?),
        other => Ok(other),
    }
}

fn object(value: Value) -> Result<Row> {
    match parsed(value)? {
        Value::Object(row) => Ok(row),
        Value::Null => Ok(Row::new()),
        _ => throw("Expected an object"),
    }
}

fn items(value: Value) -> Result<Vec<Value>> {
    match parsed(value)? {
        Value::Array(list) => Ok(list),
        Value::Null => Ok(Vec::new()),
        Value::String(s) if s.is_empty() => Ok(Vec::new()),
        other => Ok(vec![other]),
    }
}

/// Teks dari daftar nilai atau daftar baris `{key: ...}`.
fn names_in(value: Value, key: &str) -> Result<Vec<String>> {
    Ok(items(value)?
        .iter()
        .filter_map(|v| v.as_str().or_else(|| v.get(key).and_then(Value::as_str)))
        .map(str::to_string)
        .collect())
}

/// Satu argumen teks `name`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
pub struct Source {
    /// Nama dokumen sumber.
    pub source_name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct CampaignArgs {
    campaign: String,
}

fn get_utm_campaign(ctx: &mut Ctx<'_>, args: CampaignArgs) -> Result<String> {
    campaign::get_utm_campaign(ctx, &args.campaign)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct TemplateArgs {
    template_name: String,
    doc: Value,
}

fn get_contract_template(ctx: &mut Ctx<'_>, args: TemplateArgs) -> Result<Value> {
    let doc = object(args.doc)?;
    let (template, terms) = contract::get_contract_template(ctx, &args.template_name, &doc)?;
    Ok(json!({"contract_template": template, "contract_terms": terms}))
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct LeadProspectArgs {
    lead: String,
    prospect: String,
}

fn add_lead_to_prospect(ctx: &mut Ctx<'_>, args: LeadProspectArgs) -> Result<()> {
    lead::add_lead_to_prospect(ctx, &args.lead, &args.prospect)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct ProspectContactArgs {
    docs: Value,
    data: Value,
}

fn flag(row: &Row, key: &str) -> bool {
    row.get(key)
        .is_some_and(|v| v.as_bool().unwrap_or_else(|| cint(v, 0) != 0))
}

fn create_prospect_and_contact(ctx: &mut Ctx<'_>, args: ProspectContactArgs) -> Result<()> {
    let docs = object(args.docs)?;
    let data = object(args.data)?;
    let data = lead::ProspectAndContact {
        create_contact: flag(&data, "create_contact"),
        create_prospect: flag(&data, "create_prospect"),
        prospect_name: data
            .get("prospect_name")
            .and_then(Value::as_str)
            .map(str::to_string),
    };
    lead::create_prospect_and_contact(ctx, text(&docs, "name"), &data)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct LeadArgs {
    lead: String,
}

fn get_lead_details(ctx: &mut Ctx<'_>, args: LeadArgs) -> Result<Row> {
    lead::get_lead_details(ctx, &args.lead)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct ItemArgs {
    item_code: String,
}

fn get_item_details(ctx: &mut Ctx<'_>, args: ItemArgs) -> Result<Value> {
    let item = get_row(ctx, "Item", &args.item_code)?;
    if item.is_some() && !can(ctx, "Item", Perm::Read, &args.item_code)? {
        return Err(Error::PermissionDenied(format!(
            "No permission for Item {}",
            args.item_code
        )));
    }
    let item = item.unwrap_or_default();
    Ok(json!({
        "item_name": text(&item, "item_name"), "uom": text(&item, "stock_uom"),
        "description": text(&item, "description"), "image": text(&item, "image"),
        "item_group": text(&item, "item_group"), "brand": text(&item, "brand")}))
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct StatusArgs {
    names: Value,
    status: String,
}

fn set_multiple_status(ctx: &mut Ctx<'_>, args: StatusArgs) -> Result<()> {
    let names = names_in(args.names, "name")?;
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    opportunity::set_multiple_status(ctx, &names, &args.status)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct LostArgs {
    docs: Value,
    lost_reasons_list: Value,
    competitors: Value,
    detailed_reason: Option<String>,
}

fn declare_enquiry_lost(ctx: &mut Ctx<'_>, args: LostArgs) -> Result<Opportunity> {
    let docs = object(args.docs)?;
    let reasons = names_in(args.lost_reasons_list, "lost_reason")?;
    let competitors = names_in(args.competitors, "competitor")?;
    let reasons: Vec<&str> = reasons.iter().map(String::as_str).collect();
    let competitors: Vec<&str> = competitors.iter().map(String::as_str).collect();
    opportunity::declare_enquiry_lost(
        ctx,
        text(&docs, "name"),
        &reasons,
        &competitors,
        args.detailed_reason.as_deref(),
    )
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct ProspectArgs {
    prospect: String,
}

fn get_opportunities(ctx: &mut Ctx<'_>, args: ProspectArgs) -> Result<Vec<Row>> {
    prospect::get_opportunities(ctx, &args.prospect)
}

fn lead_to_customer(ctx: &mut Ctx<'_>, args: Source) -> Result<Row> {
    mapper::lead_to_customer(ctx, &args.source_name)
}

fn lead_to_opportunity(ctx: &mut Ctx<'_>, args: Source) -> Result<Opportunity> {
    if !can(ctx, Lead::DOCTYPE, Perm::Read, &args.source_name)? {
        return Err(Error::PermissionDenied(format!(
            "No permission for Lead {}",
            args.source_name
        )));
    }
    permissions::check(ctx, Opportunity::DOCTYPE, Perm::Create, None)?;
    lead::make_opportunity(ctx, &args.source_name)
}

fn lead_to_quotation(ctx: &mut Ctx<'_>, args: Source) -> Result<Row> {
    mapper::lead_to_quotation(ctx, &args.source_name)
}

fn opportunity_to_quotation(ctx: &mut Ctx<'_>, args: Source) -> Result<Row> {
    mapper::opportunity_to_quotation(ctx, &args.source_name)
}

fn opportunity_to_rfq(ctx: &mut Ctx<'_>, args: Source) -> Result<Row> {
    mapper::opportunity_to_request_for_quotation(ctx, &args.source_name)
}

fn opportunity_to_supplier_quotation(ctx: &mut Ctx<'_>, args: Source) -> Result<Row> {
    mapper::opportunity_to_supplier_quotation(ctx, &args.source_name)
}

fn opportunity_to_customer(ctx: &mut Ctx<'_>, args: Source) -> Result<Row> {
    mapper::opportunity_to_customer(ctx, &args.source_name)
}

fn prospect_to_customer(ctx: &mut Ctx<'_>, args: Source) -> Result<Row> {
    mapper::prospect_to_customer(ctx, &args.source_name)
}

fn prospect_to_opportunity(ctx: &mut Ctx<'_>, args: Source) -> Result<Opportunity> {
    permissions::check(ctx, Opportunity::DOCTYPE, Perm::Create, None)?;
    prospect::make_opportunity(ctx, &args.source_name)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct NoteArgs {
    docs: Value,
    note: String,
    row_id: String,
}

/// Perubahan catatan pada Lead, Opportunity, atau Prospect (`CRMNote`).
fn change_notes(ctx: &mut Ctx<'_>, docs: Value, change: impl Fn(&mut Vec<CrmNote>)) -> Result<()> {
    let docs = object(docs)?;
    let name = text(&docs, "name");
    match text(&docs, "doctype") {
        "Lead" => {
            let mut doc: Lead = document::get(ctx, name)?;
            change(&mut doc.notes);
            document::save(ctx, &mut doc)
        }
        "Opportunity" => {
            let mut doc: Opportunity = document::get(ctx, name)?;
            change(&mut doc.notes);
            document::save(ctx, &mut doc)
        }
        "Prospect" => {
            let mut doc: Prospect = document::get(ctx, name)?;
            change(&mut doc.notes);
            document::save(ctx, &mut doc)
        }
        other => throw(format!("Notes are not supported for {other}")),
    }
}

fn add_note(ctx: &mut Ctx<'_>, args: NoteArgs) -> Result<()> {
    let note = args.note;
    change_notes(ctx, args.docs, |notes| {
        notes.push(CrmNote {
            note: Some(note.clone()),
            ..CrmNote::default()
        });
    })
}

fn edit_note(ctx: &mut Ctx<'_>, args: NoteArgs) -> Result<()> {
    let (note, row_id) = (args.note, args.row_id);
    change_notes(ctx, args.docs, |notes| {
        if let Some(row) = notes.iter_mut().find(|n| n.base.name == row_id) {
            row.note = Some(note.clone());
        }
    })
}

fn delete_note(ctx: &mut Ctx<'_>, args: NoteArgs) -> Result<()> {
    let row_id = args.row_id;
    change_notes(ctx, args.docs, |notes| notes.retain(|n| n.base.name != row_id))
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct ActivityArgs {
    ref_doctype: String,
    ref_docname: String,
}

fn pick(row: &Row, keys: &[&str]) -> Value {
    Value::Object(
        keys.iter()
            .map(|k| ((*k).to_string(), row.get(*k).cloned().unwrap_or(Value::Null)))
            .collect(),
    )
}

/// `get_open_activities`: ToDo dan Event dokumen, yang terbuka dan yang sudah selesai.
fn get_open_activities(ctx: &mut Ctx<'_>, args: ActivityArgs) -> Result<Value> {
    let (doctype, name) = (args.ref_doctype.as_str(), args.ref_docname.as_str());
    if !can(ctx, doctype, Perm::Read, name)? {
        return Err(Error::PermissionDenied(format!(
            "No permission for {doctype} {name}"
        )));
    }
    let mut todos = find(
        ctx,
        "ToDo",
        &[
            ("reference_type", Value::from(doctype)),
            ("reference_name", Value::from(name)),
        ],
    )?;
    todos.sort_by(|a, b| text(a, "date").cmp(text(b, "date")));
    let participants = find(
        ctx,
        "Event Participants",
        &[
            ("reference_doctype", Value::from(doctype)),
            ("reference_docname", Value::from(name)),
        ],
    )?;
    let mut events = Vec::new();
    for participant in participants {
        if let Some(event) = get_row(ctx, "Event", text(&participant, "parent"))? {
            events.push(event);
        }
    }
    events.sort_by(|a, b| text(a, "starts_on").cmp(text(b, "starts_on")));
    let todo_keys = ["name", "description", "allocated_to", "date"];
    let event_keys = [
        "name",
        "subject",
        "event_category",
        "starts_on",
        "ends_on",
        "description",
    ];
    let todos_of = |open: bool| -> Vec<Value> {
        todos
            .iter()
            .filter(|t| (text(t, "status") == "Open") == open)
            .map(|t| pick(t, &todo_keys))
            .collect()
    };
    let events_of = |open: bool| -> Vec<Value> {
        events
            .iter()
            .filter(|e| (text(e, "status") == "Open") == open)
            .map(|e| pick(e, &event_keys))
            .collect()
    };
    Ok(
        json!({"tasks": todos_of(true), "events": events_of(true), "tasks_history": todos_of(false),
        "events_history": events_of(false)}),
    )
}

const MODULE: &str = "erpnext.crm.doctype";

/// Mendaftarkan fungsi whitelist CRM.
pub fn register(reg: &mut Registry) {
    let post = |m: Method| m.methods(&["POST"]);
    let methods = [
        (
            "campaign.campaign.get_utm_campaign",
            Method::new(get_utm_campaign),
        ),
        (
            "contract_template.contract_template.get_contract_template",
            Method::new(get_contract_template),
        ),
        (
            "lead.lead.add_lead_to_prospect",
            post(Method::new(add_lead_to_prospect)),
        ),
        (
            "lead.lead.create_prospect_and_contact",
            post(Method::new(create_prospect_and_contact)),
        ),
        ("lead.lead.get_lead_details", Method::new(get_lead_details)),
        ("lead.mapper.make_customer", Method::new(lead_to_customer)),
        ("lead.mapper.make_opportunity", Method::new(lead_to_opportunity)),
        ("lead.mapper.make_quotation", Method::new(lead_to_quotation)),
        (
            "opportunity.opportunity.get_item_details",
            Method::new(get_item_details),
        ),
        (
            "opportunity.opportunity.set_multiple_status",
            post(Method::new(set_multiple_status)),
        ),
        (
            "opportunity.opportunity.declare_enquiry_lost",
            post(Method::new(declare_enquiry_lost)),
        ),
        (
            "opportunity.mapper.make_quotation",
            Method::new(opportunity_to_quotation),
        ),
        (
            "opportunity.mapper.make_request_for_quotation",
            Method::new(opportunity_to_rfq),
        ),
        (
            "opportunity.mapper.make_supplier_quotation",
            Method::new(opportunity_to_supplier_quotation),
        ),
        (
            "opportunity.mapper.make_customer",
            Method::new(opportunity_to_customer),
        ),
        (
            "prospect.prospect.get_opportunities",
            Method::new(get_opportunities),
        ),
        (
            "prospect.prospect.make_customer",
            Method::new(prospect_to_customer),
        ),
        (
            "prospect.prospect.make_opportunity",
            Method::new(prospect_to_opportunity),
        ),
    ];
    for (path, method) in methods {
        reg.whitelist(&format!("{MODULE}.{path}"), method);
    }
    for (path, method) in [
        ("erpnext.crm.utils.add_note", post(Method::new(add_note))),
        ("erpnext.crm.utils.edit_note", post(Method::new(edit_note))),
        ("erpnext.crm.utils.delete_note", post(Method::new(delete_note))),
        (
            "erpnext.crm.utils.get_open_activities",
            Method::new(get_open_activities),
        ),
    ] {
        reg.whitelist(path, method);
    }
}
