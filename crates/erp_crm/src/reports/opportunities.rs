//! Laporan atas Opportunity: First Response Time (CRM-07-002), Lead Conversion Time (07-003), dan
//! Lost Opportunity (07-006).

use std::collections::{BTreeMap, HashMap, HashSet};

use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::Value;
use frappe_core::query::Filter;
use frappe_core::report::ReportResult;
use frappe_core::store::Row;
use frappe_core::{Ctx, Result, nestedset};

use super::*;

/// First Response Time for Opportunity: rata-rata per tanggal dibuat, terbaru dulu.
pub fn first_response_time(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let columns = vec![
        column("creation_date", "Date", "Date", None, 300),
        column(
            "first_response_time",
            "First Response Time",
            "Duration",
            None,
            300,
        ),
    ];
    let mut result = Vec::new();
    // Python: `creation_date BETWEEN from AND to`; tanpa salah satu tanggal hasilnya kosong.
    if date(text(filters, "from_date")).is_some() && date(text(filters, "to_date")).is_some() {
        let mut query = creation_range(filters);
        query.push(Filter::new("first_response_time", ">", 0));
        if !text(filters, "company").is_empty() {
            query.push(Filter::eq("company", text(filters, "company")));
        }
        let mut by_day: BTreeMap<NaiveDate, (f64, usize)> = BTreeMap::new();
        for row in visible(ctx, "Opportunity", query, None)? {
            if let Some(day) = date(text(&row, "creation")) {
                let entry = by_day.entry(day).or_insert((0.0, 0));
                entry.0 += number(&row, "first_response_time");
                entry.1 += 1;
            }
        }
        for (day, (sum, count)) in by_day.into_iter().rev() {
            let mut row = Row::new();
            row.insert("creation_date".into(), Value::from(day.to_string()));
            row.insert("first_response_time".into(), Value::from(sum / count as f64));
            result.push(row);
        }
    }
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}

/// Alamat email dari `Nama <a@b>` atau `a@b`.
fn address_of(recipient: &str) -> &str {
    match (recipient.rfind('<'), recipient.rfind('>')) {
        (Some(open), Some(close)) if open < close => recipient[open + 1..close].trim(),
        _ => recipient.trim(),
    }
}

fn is_recipient(email: &str, recipients: &str) -> bool {
    recipients
        .split(',')
        .any(|r| address_of(r).eq_ignore_ascii_case(email))
}

/// Tanggal invoice submit pertama dalam periode per email kontak (huruf kecil).
fn first_invoice_dates(
    ctx: &mut Ctx<'_>,
    emails: Vec<String>,
    filters: &Row,
) -> Result<HashMap<String, NaiveDate>> {
    let mut out = HashMap::new();
    let (Some(from), Some(to)) = (date(text(filters, "from_date")), date(text(filters, "to_date"))) else {
        return Ok(out);
    };
    if emails.is_empty() {
        return Ok(out);
    }
    let query = vec![
        within("contact_email", &emails),
        Filter::new(
            "posting_date",
            "between",
            Value::from(vec![from.to_string(), to.to_string()]),
        ),
        Filter::eq("docstatus", 1),
    ];
    for row in all(ctx, "Sales Invoice", query, None)? {
        if let Some(posted) = date(text(&row, "posting_date")) {
            let key = text(&row, "contact_email").to_lowercase();
            let entry = out.entry(key).or_insert(posted);
            *entry = (*entry).min(posted);
        }
    }
    Ok(out)
}

/// Lead Conversion Time: interaksi dan lama dari komunikasi pertama sampai invoice pertama.
pub fn lead_conversion_time(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let columns = vec![
        column("customer", "Customer", "Link", Some("Customer"), 120),
        column("interactions", "No of Interactions", "Float", None, 120),
        column("duration", "Duration in Days", "Float", None, 120),
        column("support_tickets", "Support Tickets", "Float", None, 120),
    ];
    let opportunities = visible(
        ctx,
        "Opportunity",
        vec![Filter::eq("opportunity_from", "Lead")],
        Some("creation asc"),
    )?;
    let emails: Vec<String> = opportunities
        .iter()
        .map(|o| text(o, "contact_email").to_string())
        .filter(|e| !e.is_empty())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let invoice_dates = first_invoice_dates(ctx, emails, filters)?;
    let mut converted: HashSet<String> = HashSet::new();
    let mut rows: Vec<(String, f64, f64, f64)> = Vec::new();
    for opportunity in &opportunities {
        let email = text(opportunity, "contact_email");
        let party = text(opportunity, "party_name");
        if email.is_empty() || converted.contains(party) {
            continue;
        }
        let Some(invoiced) = invoice_dates.get(&email.to_lowercase()).copied() else {
            continue;
        };
        let sent = all(ctx, "Communication", vec![Filter::eq("sender", email)], None)?;
        let interactions = sent
            .iter()
            .filter(|c| date(text(c, "communication_date")).is_some_and(|d| d <= invoiced))
            .count();
        if interactions == 0 {
            continue;
        }
        let received = all(
            ctx,
            "Communication",
            vec![Filter::new("recipients", "like", format!("%{email}%"))],
            None,
        )?;
        let first = received
            .iter()
            .filter(|c| is_recipient(email, text(c, "recipients")))
            .filter_map(|c| date(text(c, "communication_date")))
            .min();
        let Some(first) = first else {
            continue;
        };
        let tickets = all(ctx, "Issue", vec![Filter::eq("raised_by", email)], None)?.len();
        converted.insert(party.to_string());
        rows.push((
            text(opportunity, "customer_name").to_string(),
            interactions as f64,
            (invoiced - first).num_days() as f64,
            tickets as f64,
        ));
    }
    let mut message = None;
    if rows.is_empty() {
        message = Some("No record found".to_string());
    } else {
        let count = rows.len() as f64;
        let average = |f: fn(&(String, f64, f64, f64)) -> f64| rows.iter().map(f).sum::<f64>() / count;
        let total = (
            "Average".to_string(),
            average(|r| r.1),
            average(|r| r.2),
            average(|r| r.3),
        );
        rows.push(total);
    }
    let result = rows
        .into_iter()
        .map(|(customer, interactions, duration, tickets)| {
            let mut row = Row::new();
            row.insert("customer".into(), Value::from(customer));
            row.insert("interactions".into(), Value::from(interactions));
            row.insert("duration".into(), Value::from(duration));
            row.insert("support_tickets".into(), Value::from(tickets));
            row
        })
        .collect();
    Ok(ReportResult {
        columns,
        result,
        message,
        ..ReportResult::default()
    })
}

fn lost_reasons(ctx: &mut Ctx<'_>, opportunity: &str) -> Result<Vec<String>> {
    Ok(all(
        ctx,
        "Opportunity Lost Reason Detail",
        vec![
            Filter::eq("parenttype", "Opportunity"),
            Filter::eq("parent", opportunity),
        ],
        Some("idx asc"),
    )?
    .iter()
    .map(|r| text(r, "lost_reason").to_string())
    .collect())
}

/// Lost Opportunity: peluang berstatus Lost beserta alasannya.
pub fn lost_opportunity(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let columns = vec![
        column("name", "Opportunity", "Link", Some("Opportunity"), 170),
        column(
            "opportunity_from",
            "Opportunity From",
            "Link",
            Some("DocType"),
            130,
        ),
        column(
            "party_name",
            "Party",
            "Dynamic Link",
            Some("opportunity_from"),
            160,
        ),
        column("customer_name", "Customer/Lead Name", "Data", None, 150),
        column("opportunity_type", "Opportunity Type", "Data", None, 130),
        column("lost_reason", "Lost Reasons", "Data", None, 220),
        column("sales_stage", "Sales Stage", "Link", Some("Sales Stage"), 150),
        column("territory", "Territory", "Link", Some("Territory"), 150),
    ];
    let mut query = vec![
        Filter::eq("status", "Lost"),
        Filter::eq("company", text(filters, "company")),
    ];
    let (from, to) = (date(text(filters, "from_date")), date(text(filters, "to_date")));
    let mut result = Vec::new();
    if let (Some(from), Some(to)) = (from, to) {
        query.push(Filter::new(
            "lost_on",
            "between",
            Value::from(vec![format!("{from} 00:00:00"), format!("{to} 23:59:59")]),
        ));
        let territory = text(filters, "territory");
        if !territory.is_empty() {
            let mut territories = vec![territory.to_string()];
            territories.extend(nestedset::descendants_of(ctx, "Territory", territory)?);
            query.push(within("territory", &territories));
        }
        for key in ["opportunity_from", "party_name"] {
            if !text(filters, key).is_empty() {
                query.push(Filter::eq(key, text(filters, key)));
            }
        }
        let wanted = text(filters, "lost_reason");
        for opportunity in all(ctx, "Opportunity", query, Some("creation asc"))? {
            let reasons = lost_reasons(ctx, text(&opportunity, "name"))?;
            if !wanted.is_empty() && !reasons.iter().any(|r| r == wanted) {
                continue;
            }
            let mut row = Row::new();
            for key in [
                "name",
                "opportunity_from",
                "party_name",
                "customer_name",
                "opportunity_type",
                "sales_stage",
                "territory",
            ] {
                row.insert(key.into(), opportunity.get(key).cloned().unwrap_or(Value::Null));
            }
            row.insert("lost_reason".into(), Value::from(reasons.join(", ")));
            result.push(row);
        }
    }
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}
