//! Contract (CRM-05-001) dengan Contract Fulfilment Checklist (CRM-05-002), Contract Template (CRM-02-004), dan
//! job `update_status_for_contracts` (CRM-08-003). Port `crm/doctype/contract/contract.py` dan
//! `contract_template/contract_template.py`.
//!
//! Template kontrak di Python dirender dengan Jinja; di sini hanya penggantian variabel `{{ field }}` dan
//! `{{ doc.field }}`, serta cek pasangan `{{ }}`/`{% %}` sebagai pengganti `validate_template`. Pembatasan akses
//! per jenis pihak (`ContractPartyAccess`) belum diport.

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::permissions::{self, Perm};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

use crate::util::{bold, find, get_row, int, opt, s, text, throw};
use crate::{Contract, ContractFulfilmentChecklist, ContractTemplate};

impl Controller for ContractTemplate {
    fn validate(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        validate_template(s(&self.contract_terms))
    }
}

/// Pengganti `frappe.utils.jinja.validate_template`: tanda pembuka dan penutup harus berpasangan.
pub fn validate_template(terms: &str) -> Result<()> {
    for (open, close) in [("{{", "}}"), ("{%", "%}")] {
        let mut depth = 0i64;
        let mut rest = terms;
        while let Some(i) = rest.find(['{', '}', '%']) {
            let tail = &rest[i..];
            if tail.starts_with(open) {
                depth += 1;
                if depth > 1 {
                    return Err(Error::validation_kind(
                        "TemplateSyntaxError",
                        "Syntax error in template",
                    ));
                }
                rest = &tail[2..];
            } else if tail.starts_with(close) {
                depth -= 1;
                if depth < 0 {
                    return Err(Error::validation_kind(
                        "TemplateSyntaxError",
                        "Syntax error in template",
                    ));
                }
                rest = &tail[2..];
            } else {
                rest = &tail[1..];
            }
        }
        if depth != 0 {
            return Err(Error::validation_kind(
                "TemplateSyntaxError",
                "Syntax error in template",
            ));
        }
    }
    Ok(())
}

/// `render_contract_terms` dengan konteks `get_render_context`: `{{ field }}` diganti nilai field dokumen (kosong
/// bila tidak ada).
pub fn render_contract_terms(terms: &str, doc: &Row) -> String {
    let mut out = String::new();
    let mut rest = terms;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let Some(len) = rest[start..].find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let key = rest[start + 2..start + len].trim();
        let key = key.strip_prefix("doc.").unwrap_or(key);
        match doc.get(key) {
            Some(Value::String(v)) => out.push_str(v),
            Some(Value::Null) | None => {}
            Some(v) => out.push_str(&v.to_string()),
        }
        rest = &rest[start + len + 2..];
    }
    out.push_str(rest);
    out
}

/// `get_status`: `Active` bila hari ini di antara tanggal mulai dan selesai, selain itu `Inactive`.
pub fn get_status(start: Option<NaiveDate>, end: Option<NaiveDate>, today: NaiveDate) -> &'static str {
    if start.is_some_and(|d| d > today) || end.is_some_and(|d| d < today) {
        "Inactive"
    } else {
        "Active"
    }
}

fn update_after_submit_error<T>(message: &str) -> Result<T> {
    Err(Error::validation_kind("UpdateAfterSubmitError", message))
}

impl Controller for Contract {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.set_missing_values(ctx)?;
        if let (Some(start), Some(end)) = (self.start_date, self.end_date) {
            if end < start {
                return throw("End Date cannot be before Start Date.");
            }
        }
        self.validate_signature()?;
        self.validate_document_party(ctx)?;
        self.update_contract_status(ctx);
        self.update_fulfilment_status(ctx);
        Ok(())
    }

    fn before_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.signed_by_company = Some(ctx.user.clone());
        Ok(())
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.status = Some("Cancelled".into());
        store::set_value(
            ctx.store,
            Self::DOCTYPE,
            &self.base.name,
            &[("status", Value::from("Cancelled"))],
        )
    }

    fn before_update_after_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.validate_signature()?;
        if let Some(previous) = document::previous(ctx, self)? {
            if previous.is_signed
                && (!self.is_signed
                    || (previous.signee.is_some() && self.signee != previous.signee)
                    || (previous.signed_on.is_some() && self.signed_on != previous.signed_on))
            {
                return update_after_submit_error(
                    "The signature of a signed contract cannot be changed. Amend the contract instead.",
                );
            }
            let names = |rows: &[ContractFulfilmentChecklist]| {
                let mut v: Vec<String> = rows.iter().map(|r| r.base.name.clone()).collect();
                v.sort();
                v.dedup();
                v
            };
            if names(&previous.fulfilment_terms) != names(&self.fulfilment_terms) {
                return update_after_submit_error(
                    "Fulfilment terms cannot be added or removed after submission.",
                );
            }
        }
        self.update_contract_status(ctx);
        self.update_fulfilment_status(ctx);
        Ok(())
    }
}

impl Contract {
    fn set_missing_values(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let party_changed = document::has_value_changed(ctx, self, "party_name")?
            || document::has_value_changed(ctx, self, "party_type")?;
        if self.party_full_name.is_none() || party_changed {
            let party_type = s(&self.party_type).to_string();
            let field = format!("{}_name", party_type.to_lowercase());
            if let Some(row) = get_row(ctx, &party_type, s(&self.party_name))? {
                if let Some(name) = opt(text(&row, &field)) {
                    self.party_full_name = Some(name);
                }
            }
        }
        if self.contract_template.is_some() && s(&self.contract_terms).is_empty() {
            self.set_template_details(ctx)?;
        }
        Ok(())
    }

    fn set_template_details(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let template: ContractTemplate = document::get(ctx, s(&self.contract_template))?;
        if !ctx.flags.ignore_permissions {
            let row = match serde_json::to_value(&template)? {
                Value::Object(r) => r,
                _ => Row::new(),
            };
            permissions::check(ctx, ContractTemplate::DOCTYPE, Perm::Read, Some(&row))?;
        }
        if !self.requires_fulfilment {
            self.requires_fulfilment = template.requires_fulfilment;
        }
        if self.requires_fulfilment && self.fulfilment_terms.is_empty() {
            for term in &template.fulfilment_terms {
                self.fulfilment_terms.push(ContractFulfilmentChecklist {
                    requirement: term.requirement.clone(),
                    ..ContractFulfilmentChecklist::default()
                });
            }
        }
        if let Some(terms) = opt(s(&template.contract_terms)) {
            let row = match serde_json::to_value(&*self)? {
                Value::Object(r) => r,
                _ => Row::new(),
            };
            self.contract_terms = Some(render_contract_terms(&terms, &row));
        }
        Ok(())
    }

    fn validate_signature(&self) -> Result<()> {
        if self.is_signed && (self.signee.is_none() || self.signed_on.is_none()) {
            return throw("Signee and Signed On are required for a signed contract.");
        }
        Ok(())
    }

    fn validate_document_party(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let (doctype, name) = (s(&self.document_type), s(&self.document_name));
        let party_type = s(&self.party_type);
        if doctype.is_empty() || name.is_empty() || party_type == "Employee" {
            return Ok(());
        }
        let Some(doc) = get_row(ctx, doctype, name)? else {
            return Ok(());
        };
        let party = if doctype == "Quotation" {
            (text(&doc, "quotation_to") == party_type).then(|| text(&doc, "party_name").to_string())
        } else {
            let field = party_type.to_lowercase();
            let has = ctx.doctype(doctype).is_ok_and(|m| m.field(&field).is_some());
            has.then(|| text(&doc, &field).to_string())
        };
        if let Some(party) = party.filter(|p| !p.is_empty()) {
            if party != s(&self.party_name) {
                return throw(format!(
                    "{doctype} {} is for {party_type} {}, not {}",
                    bold(name),
                    bold(&party),
                    bold(s(&self.party_name))
                ));
            }
        }
        Ok(())
    }

    fn update_contract_status(&mut self, ctx: &Ctx<'_>) {
        self.status = Some(if self.is_signed {
            get_status(self.start_date, self.end_date, ctx.now().date()).to_string()
        } else {
            "Unsigned".to_string()
        });
    }

    fn update_fulfilment_status(&mut self, ctx: &Ctx<'_>) {
        let mut status = "N/A";
        if self.requires_fulfilment {
            let done = self.fulfilment_terms.iter().filter(|t| t.fulfilled).count();
            status = if done == 0 {
                "Unfulfilled"
            } else if done < self.fulfilment_terms.len() {
                "Partially Fulfilled"
            } else {
                "Fulfilled"
            };
            if status != "Fulfilled" && self.fulfilment_deadline.is_some_and(|d| ctx.now().date() > d) {
                status = "Lapsed";
            }
        }
        self.fulfilment_status = Some(status.to_string());
    }
}

/// `get_contract_template`: template dan isi kontrak yang sudah dirender untuk `doc`.
pub fn get_contract_template(
    ctx: &mut Ctx<'_>,
    template: &str,
    doc: &Row,
) -> Result<(ContractTemplate, Option<String>)> {
    let tpl: ContractTemplate = document::get(ctx, template)?;
    let row = match serde_json::to_value(&tpl)? {
        Value::Object(r) => r,
        _ => Row::new(),
    };
    permissions::check(ctx, ContractTemplate::DOCTYPE, Perm::Read, Some(&row))?;
    let terms = opt(s(&tpl.contract_terms)).map(|t| render_contract_terms(&t, doc));
    Ok((tpl, terms))
}

/// Method Python yang digantikan [`update_status_for_contracts`].
pub const CONTRACT_STATUS_JOB: &str = "erpnext.crm.doctype.contract.contract.update_status_for_contracts";

/// `update_status_for_contracts`: status kontrak tersubmit yang ditandatangani mengikuti tanggal hari ini, lalu
/// kontrak yang tenggat pemenuhannya lewat tanpa terpenuhi menjadi `Lapsed`.
pub fn update_status_for_contracts(ctx: &mut Ctx<'_>) -> Result<()> {
    let today = ctx.now().date();
    let date = |row: &Row, key: &str| NaiveDate::parse_from_str(text(row, key), "%Y-%m-%d").ok();
    for row in find(ctx, Contract::DOCTYPE, &[("docstatus", Value::from(1))])? {
        let name = text(&row, "name").to_string();
        if int(&row, "is_signed") != 0 {
            let status = get_status(date(&row, "start_date"), date(&row, "end_date"), today);
            if status != text(&row, "status") {
                store::set_value(
                    ctx.store,
                    Contract::DOCTYPE,
                    &name,
                    &[("status", Value::from(status))],
                )?;
            }
        }
        let lapsed = int(&row, "requires_fulfilment") != 0
            && date(&row, "fulfilment_deadline").is_some_and(|d| d < today)
            && !matches!(text(&row, "fulfilment_status"), "Fulfilled" | "Lapsed");
        if lapsed {
            store::set_value(
                ctx.store,
                Contract::DOCTYPE,
                &name,
                &[("fulfilment_status", Value::from("Lapsed"))],
            )?;
        }
    }
    Ok(())
}
