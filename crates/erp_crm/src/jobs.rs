//! Job terjadwal CRM yang tidak terikat satu DocType: `open_leads_opportunities_based_on_todays_event`
//! (CRM-08-006, port `crm/utils.py`).

use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Result, store};

use crate::util::{find, get_row, text};

/// Method Python yang digantikan [`open_leads_opportunities_based_on_todays_event`].
pub const OPEN_BY_EVENT_JOB: &str = "erpnext.crm.utils.open_leads_opportunities_based_on_todays_event";

/// `STATUSES_REOPENED_BY_EVENT`: status pra-penjualan yang dibuka lagi oleh Event hari ini.
fn reopened_by_event(doctype: &str) -> &'static [&'static str] {
    match doctype {
        "Lead" => &["Lead", "Replied", "Interested"],
        "Opportunity" => &["Replied"],
        _ => &[],
    }
}

/// Lead/Opportunity yang punya Event terbuka hari ini menjadi `Open` (status lain seperti Converted tetap).
pub fn open_leads_opportunities_based_on_todays_event(ctx: &mut Ctx<'_>) -> Result<()> {
    let today = ctx.now().date().format("%Y-%m-%d").to_string();
    for event in find(ctx, "Event", &[("status", Value::from("Open"))])? {
        if !text(&event, "starts_on").starts_with(&today) {
            continue;
        }
        let participants = find(
            ctx,
            "Event Participants",
            &[("parent", Value::from(text(&event, "name")))],
        )?;
        for p in participants {
            let doctype = text(&p, "reference_doctype");
            let name = text(&p, "reference_docname");
            let allowed = reopened_by_event(doctype);
            if allowed.is_empty() {
                continue;
            }
            let Some(doc) = get_row(ctx, doctype, name)? else {
                continue;
            };
            if allowed.contains(&text(&doc, "status")) {
                store::set_value(ctx.store, doctype, name, &[("status", Value::from("Open"))])?;
            }
        }
    }
    Ok(())
}
