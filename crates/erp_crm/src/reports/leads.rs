//! Laporan atas Lead: Campaign Efficiency, Lead Owner Efficiency (CRM-07-001, 07-005), Lead Details (07-004),
//! dan Prospects Engaged But Not Converted (07-008).

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use frappe_core::meta::chrono::Duration;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::query::Filter;
use frappe_core::report::ReportResult;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Result, nestedset, permissions};

use super::*;

type Parties = HashMap<(&'static str, String), String>;

fn parties(map: &Parties, party_type: &str) -> Vec<String> {
    map.keys()
        .filter(|(t, _)| *t == party_type)
        .map(|(_, name)| name.clone())
        .collect()
}

/// Jumlah dokumen `doctype` milik Lead (atau Customer hasil konversinya) per nilai kelompok.
fn count_by_party(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    type_field: &str,
    map: &Parties,
    extra: &[Filter],
) -> Result<HashMap<String, i64>> {
    let mut counts = HashMap::new();
    for party_type in ["Lead", "Customer"] {
        let names = parties(map, party_type);
        if names.is_empty() {
            continue;
        }
        let mut filters = extra.to_vec();
        filters.push(Filter::eq(type_field, party_type));
        filters.push(within("party_name", &names));
        for row in all(ctx, doctype, filters, None)? {
            let key = (party_type, text(&row, "party_name").to_string());
            if let Some(group) = map.get(&key) {
                *counts.entry(group.clone()).or_insert(0) += 1;
            }
        }
    }
    Ok(counts)
}

/// Jumlah `base_net_amount` baris Sales Order submit yang berasal dari Quotation pihak tersebut.
fn order_amounts(ctx: &mut Ctx<'_>, map: &Parties) -> Result<HashMap<String, f64>> {
    let mut quotation_group: HashMap<String, String> = HashMap::new();
    for party_type in ["Lead", "Customer"] {
        let names = parties(map, party_type);
        if names.is_empty() {
            continue;
        }
        let filters = vec![
            Filter::eq("quotation_to", party_type),
            within("party_name", &names),
        ];
        for row in all(ctx, "Quotation", filters, None)? {
            let key = (party_type, text(&row, "party_name").to_string());
            if let Some(group) = map.get(&key) {
                quotation_group.insert(text(&row, "name").to_string(), group.clone());
            }
        }
    }
    let mut amounts = HashMap::new();
    if quotation_group.is_empty() {
        return Ok(amounts);
    }
    let names: Vec<String> = quotation_group.keys().cloned().collect();
    let filters = vec![Filter::eq("docstatus", 1), within("prevdoc_docname", &names)];
    for row in all(ctx, "Sales Order Item", filters, None)? {
        if let Some(group) = quotation_group.get(text(&row, "prevdoc_docname")) {
            *amounts.entry(group.clone()).or_insert(0.0) += number(&row, "base_net_amount");
        }
    }
    Ok(amounts)
}

/// `get_lead_data`: Lead dikelompokkan menurut `field`, dengan jumlah Opportunity, Quotation, dan order.
fn lead_data(ctx: &mut Ctx<'_>, filters: &Row, field: &str) -> Result<Vec<Row>> {
    let mut lead_filters = vec![Filter::new(field, "is", "set")];
    lead_filters.extend(creation_range(filters));
    let leads = visible(ctx, "Lead", lead_filters, None)?;
    if leads.is_empty() {
        return Ok(Vec::new());
    }
    let mut map = Parties::new();
    let names: Vec<String> = leads.iter().map(|r| text(r, "name").to_string()).collect();
    for lead in &leads {
        map.insert(
            ("Lead", text(lead, "name").to_string()),
            text(lead, field).to_string(),
        );
    }
    for customer in visible(ctx, "Customer", vec![within("lead_name", &names)], None)? {
        let key = ("Lead", text(&customer, "lead_name").to_string());
        if let Some(group) = map.get(&key).cloned() {
            map.insert(("Customer", text(&customer, "name").to_string()), group);
        }
    }
    let quotations = count_by_party(
        ctx,
        "Quotation",
        "quotation_to",
        &map,
        &[Filter::eq("docstatus", 1)],
    )?;
    let opportunities = count_by_party(ctx, "Opportunity", "opportunity_from", &map, &[])?;
    let ordered_filter = [within(
        "status",
        &["Ordered".to_string(), "Partially Ordered".to_string()],
    )];
    let ordered = count_by_party(ctx, "Quotation", "quotation_to", &map, &ordered_filter)?;
    let amounts = order_amounts(ctx, &map)?;

    let mut data = Vec::new();
    for (value, leads) in group_by(leads, field) {
        let lead_count = leads.len() as i64;
        let quot = quotations.get(&value).copied().unwrap_or(0);
        let opp = opportunities.get(&value).copied().unwrap_or(0);
        let orders = ordered.get(&value).copied().unwrap_or(0);
        let per = |part: i64, whole: i64| part as f64 / whole.max(1) as f64 * 100.0;
        let mut row = Row::new();
        row.insert(field.to_string(), Value::from(value.as_str()));
        row.insert("lead_count".into(), Value::from(lead_count));
        row.insert("opp_count".into(), Value::from(opp));
        row.insert("quot_count".into(), Value::from(quot));
        row.insert("order_count".into(), Value::from(orders));
        row.insert(
            "order_value".into(),
            Value::from(amounts.get(&value).copied().unwrap_or(0.0)),
        );
        row.insert("opp_lead".into(), Value::from(per(opp, lead_count)));
        row.insert("quot_lead".into(), Value::from(per(quot, lead_count)));
        row.insert("order_quot".into(), Value::from(per(orders, quot)));
        data.push(row);
    }
    Ok(data)
}

fn efficiency_columns(first: Column) -> Vec<Column> {
    vec![
        first,
        column("lead_count", "Lead Count", "Int", None, 80),
        column("opp_count", "Opp Count", "Int", None, 80),
        column("quot_count", "Quot Count", "Int", None, 80),
        column("order_count", "Order Count", "Int", None, 100),
        column("order_value", "Order Value", "Float", None, 100),
        column("opp_lead", "Opp/Lead %", "Float", None, 100),
        column("quot_lead", "Quot/Lead %", "Float", None, 100),
        column("order_quot", "Order/Quot %", "Float", None, 100),
    ]
}

/// Campaign Efficiency.
pub fn campaign_efficiency(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    Ok(ReportResult {
        columns: efficiency_columns(column("utm_campaign", "utm_campaign", "Data", None, 150)),
        result: lead_data(ctx, filters, "utm_campaign")?,
        ..ReportResult::default()
    })
}

/// Lead Owner Efficiency.
pub fn lead_owner_efficiency(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    Ok(ReportResult {
        columns: efficiency_columns(column("lead_owner", "Lead Owner", "Link", Some("User"), 130)),
        result: lead_data(ctx, filters, "lead_owner")?,
        ..ReportResult::default()
    })
}

/// Alamat utama Lead (atau yang tertua) yang tidak dinonaktifkan.
fn lead_address(ctx: &mut Ctx<'_>, lead: &str) -> Result<Option<Row>> {
    let links = all(
        ctx,
        "Dynamic Link",
        vec![
            Filter::eq("parenttype", "Address"),
            Filter::eq("link_doctype", "Lead"),
            Filter::eq("link_name", lead),
        ],
        None,
    )?;
    let names: Vec<String> = links.iter().map(|r| text(r, "parent").to_string()).collect();
    if names.is_empty() {
        return Ok(None);
    }
    let mut addresses = all(ctx, "Address", vec![within("name", &names)], None)?;
    addresses.retain(|a| number(a, "disabled") == 0.0);
    addresses.sort_by_key(|a| {
        (
            Reverse(number(a, "is_primary_address") != 0.0),
            text(a, "creation").to_string(),
        )
    });
    Ok(addresses.into_iter().next())
}

/// Lead Details.
pub fn lead_details(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let mut query = creation_range(filters);
    let territory = text(filters, "territory");
    if !territory.is_empty() {
        let mut territories = vec![territory.to_string()];
        territories.extend(nestedset::descendants_of(ctx, "Territory", territory)?);
        query.push(within("territory", &territories));
    }
    let status = text(filters, "status");
    if !status.is_empty() {
        query.push(Filter::eq("status", status));
    }
    let company = text(filters, "company");
    let mut result = Vec::new();
    for lead in all(ctx, "Lead", query, None)? {
        let own = text(&lead, "company");
        if !own.is_empty() && own != company {
            continue;
        }
        let mut row = Row::new();
        for key in [
            "name",
            "lead_name",
            "job_title",
            "status",
            "lead_owner",
            "territory",
            "utm_source",
            "email_id",
            "mobile_no",
            "phone",
            "owner",
            "company",
        ] {
            row.insert(key.into(), lead.get(key).cloned().unwrap_or(Value::Null));
        }
        let address = lead_address(ctx, text(&lead, "name"))?.unwrap_or_default();
        let line: Vec<&str> = ["address_line1", "address_line2"]
            .iter()
            .map(|k| text(&address, k))
            .filter(|v| !v.is_empty())
            .collect();
        row.insert("address".into(), Value::from(line.join(", ")));
        for key in ["pincode", "city", "state", "country"] {
            row.insert(key.into(), address.get(key).cloned().unwrap_or(Value::Null));
        }
        result.push(row);
    }
    let columns = vec![
        column("name", "Lead", "Link", Some("Lead"), 150),
        column("lead_name", "Lead Name", "Data", None, 120),
        column("job_title", "Designation", "Data", None, 120),
        column("status", "Status", "Data", None, 100),
        column("lead_owner", "Lead Owner", "Link", Some("User"), 100),
        column("territory", "Territory", "Link", Some("Territory"), 100),
        column("utm_source", "Source", "Data", None, 120),
        column("email_id", "Email", "Data", None, 120),
        column("mobile_no", "Mobile", "Data", None, 120),
        column("phone", "Phone", "Data", None, 120),
        column("owner", "Owner", "Link", Some("User"), 120),
        column("company", "Company", "Link", Some("Company"), 120),
        column("address", "Address", "Data", None, 130),
        column("pincode", "Postal Code", "Data", None, 90),
        column("city", "City", "Data", None, 100),
        column("state", "State/Province", "Data", None, 100),
        column("country", "Country", "Link", Some("Country"), 100),
    ];
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}

/// Lead -> (DocType, nama) dirinya dan dokumen terkait yang boleh dibaca pengguna.
fn references(ctx: &mut Ctx<'_>, leads: &[String]) -> Result<HashMap<(String, String), String>> {
    let mut out: HashMap<(String, String), String> = leads
        .iter()
        .map(|l| (("Lead".to_string(), l.clone()), l.clone()))
        .collect();
    let sources = [
        (
            "Opportunity",
            "party_name",
            Filter::eq("opportunity_from", "Lead"),
        ),
        ("Quotation", "party_name", Filter::eq("quotation_to", "Lead")),
        ("Issue", "lead", Filter::new("status", "!=", "Closed")),
    ];
    for (doctype, field, filter) in sources {
        if !ctx.registry.has(doctype) || !permissions::has_permission(ctx, doctype, Perm::Read, None)? {
            continue;
        }
        for row in visible(ctx, doctype, vec![filter, within(field, leads)], None)? {
            out.insert(
                (doctype.to_string(), text(&row, "name").to_string()),
                text(&row, field).to_string(),
            );
        }
    }
    Ok(out)
}

/// Prospects Engaged But Not Converted: komunikasi masuk terakhir per Lead lama yang belum menjadi Customer.
pub fn prospects_engaged(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let limit = filters.get("no_of_interaction").map_or(0, |v| cint(v, 0)).max(0);
    let limit = if limit == 0 { 1 } else { limit as usize };
    let age = filters.get("lead_age").map_or(0, |v| cint(v, 0));
    let age = if age == 0 { 60 } else { age };
    let created_before = ctx.now() - Duration::days(age);
    let mut lead_filters = vec![
        Filter::new("status", "!=", "Converted"),
        Filter::new(
            "creation",
            "<=",
            created_before.format("%Y-%m-%d %H:%M:%S%.6f").to_string(),
        ),
    ];
    if !text(filters, "lead").is_empty() {
        lead_filters.push(Filter::eq("name", text(filters, "lead")));
    }
    let leads = visible(ctx, "Lead", lead_filters, None)?;
    let names: Vec<String> = leads.iter().map(|r| text(r, "name").to_string()).collect();
    let mut latest: HashMap<String, Vec<Row>> = HashMap::new();
    if !names.is_empty() {
        let references = references(ctx, &names)?;
        let docnames: Vec<String> = references
            .keys()
            .map(|(_, n)| n.clone())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let communications = all(
            ctx,
            "Communication",
            vec![
                Filter::eq("sent_or_received", "Received"),
                within("reference_name", &docnames),
            ],
            Some("creation desc"),
        )?;
        for communication in communications {
            let key = (
                text(&communication, "reference_doctype").to_string(),
                text(&communication, "reference_name").to_string(),
            );
            if let Some(lead) = references.get(&key) {
                let list = latest.entry(lead.clone()).or_default();
                if list.len() < limit {
                    list.push(communication);
                }
            }
        }
    }
    let mut result = Vec::new();
    for lead in &leads {
        for communication in latest.get(text(lead, "name")).into_iter().flatten() {
            let mut row = Row::new();
            let value = |r: &Row, k: &str| r.get(k).cloned().unwrap_or(Value::Null);
            row.insert("lead".into(), value(lead, "name"));
            row.insert("name".into(), value(lead, "lead_name"));
            row.insert("organization".into(), value(lead, "company_name"));
            row.insert(
                "reference_document_type".into(),
                value(communication, "reference_doctype"),
            );
            row.insert("reference_name".into(), value(communication, "reference_name"));
            row.insert("last_communication".into(), value(communication, "content"));
            row.insert(
                "last_communication_date".into(),
                value(communication, "communication_date"),
            );
            result.push(row);
        }
    }
    let columns = vec![
        column("lead", "Lead", "Link", Some("Lead"), 130),
        column("name", "Name", "Data", None, 120),
        column("organization", "Organization", "Data", None, 120),
        column(
            "reference_document_type",
            "Reference Document Type",
            "Link",
            Some("DocType"),
            100,
        ),
        column(
            "reference_name",
            "Reference Name",
            "Dynamic Link",
            Some("reference_document_type"),
            140,
        ),
        column("last_communication", "Last Communication", "Data", None, 200),
        column(
            "last_communication_date",
            "Last Communication Date",
            "Date",
            None,
            100,
        ),
    ];
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}
