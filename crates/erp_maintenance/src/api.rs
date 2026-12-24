//! Fungsi whitelist Maintenance (MNT-09) dan `make_maintenance_visit` dari Warranty Claim.
//!
//! Method dokumen (`generate_schedule`, `validate_end_date_visits`, `get_pending_data`) menunggu
//! `run_doc_method` di inti.

use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::method::Method;
use frappe_core::num::cint;
use frappe_core::{Ctx, Registry, Result};

use crate::MaintenanceVisit;
use crate::schedule::{get_serial_no_query, get_serial_nos_from_schedule, make_maintenance_visit};
use crate::visit::make_visit_from_warranty_claim;

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct SerialArgs {
    item_code: String,
    schedule: String,
}

fn serial_nos(ctx: &mut Ctx<'_>, args: SerialArgs) -> Result<Vec<String>> {
    get_serial_nos_from_schedule(ctx, &args.item_code, &args.schedule)
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct QueryArgs {
    txt: String,
    start: Value,
    page_len: Value,
    filters: Value,
}

fn serial_no_query(ctx: &mut Ctx<'_>, args: QueryArgs) -> Result<Vec<(String, String)>> {
    let filters = match args.filters {
        Value::String(text) => serde_json::from_str::<Value>(&text)?,
        other => other,
    };
    let value = |key: &str| filters.get(key).and_then(Value::as_str).filter(|v| !v.is_empty());
    let number = |v: &Value| usize::try_from(cint(v, 0)).unwrap_or(0);
    let page_len = match number(&args.page_len) {
        0 => 20,
        n => n,
    };
    get_serial_no_query(
        ctx,
        &args.txt,
        number(&args.start),
        page_len,
        value("item_code").unwrap_or(""),
        value("schedule"),
    )
}

#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
struct VisitArgs {
    source_name: String,
    item_name: Option<String>,
    s_id: Option<String>,
}

fn visit_from_schedule(ctx: &mut Ctx<'_>, args: VisitArgs) -> Result<MaintenanceVisit> {
    make_maintenance_visit(
        ctx,
        &args.source_name,
        args.item_name.as_deref().filter(|v| !v.is_empty()),
        args.s_id.as_deref().filter(|v| !v.is_empty()),
    )
}

fn visit_from_claim(ctx: &mut Ctx<'_>, args: VisitArgs) -> Result<Option<MaintenanceVisit>> {
    make_visit_from_warranty_claim(ctx, &args.source_name)
}

const SCHEDULE: &str = "erpnext.maintenance.doctype.maintenance_schedule.maintenance_schedule";

/// Mendaftarkan fungsi whitelist Maintenance.
pub fn register(reg: &mut Registry) {
    reg.whitelist(
        &format!("{SCHEDULE}.get_serial_nos_from_schedule"),
        Method::new(serial_nos),
    );
    reg.whitelist(
        &format!("{SCHEDULE}.get_serial_no_query"),
        Method::new(serial_no_query),
    );
    reg.whitelist(
        &format!("{SCHEDULE}.make_maintenance_visit"),
        Method::new(visit_from_schedule),
    );
    reg.whitelist(
        "erpnext.support.doctype.warranty_claim.warranty_claim.make_maintenance_visit",
        Method::new(visit_from_claim),
    );
}
