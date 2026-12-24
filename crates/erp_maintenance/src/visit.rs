//! Maintenance Visit (MNT-05-002), port `maintenance/doctype/maintenance_visit/maintenance_visit.py`:
//! validasi Serial No, baris jadwal, dan Warranty Claim; status klaim dan baris jadwal saat submit/batal.
//!
//! Termasuk `make_maintenance_visit` dari Warranty Claim (SUP-06-002). Warranty Claim ada di erp_support,
//! jadi diakses lewat barisnya dan dilewati bila modul itu tidak dimuat.

use erp_support::customer::set_customer_details;
use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::store;
use frappe_core::{Ctx, Result};

use crate::util::{
    bold, date, datetime, find, fmt_date, get_row, int, s, split_serial_nos, text, throw,
    user_of_sales_person, validate_serial_no_for_customer, value,
};
use crate::{MaintenanceSchedule, MaintenanceScheduleDetail, MaintenanceVisit, MaintenanceVisitPurpose};

const WARRANTY_CLAIM: &str = "Warranty Claim";
const FULLY_COMPLETED: &str = "Fully Completed";

erp_support::has_customer!(MaintenanceVisit);

impl Controller for MaintenanceVisit {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        set_customer_details(ctx, self)?;
        self.validate_serial_no(ctx)?;
        self.validate_schedule_details(ctx)?;
        self.validate_warranty_claims(ctx)?;
        self.validate_maintenance_date(ctx)?;
        if self.purposes.is_empty() {
            return throw("Add Items in the Purpose Table");
        }
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.update_customer_issue(ctx, true)?;
        self.set_status(ctx, "Submitted")?;
        self.update_status_and_actual_date(ctx)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.check_if_last_visit(ctx)?;
        self.set_status(ctx, "Cancelled")?;
        self.update_status_and_actual_date(ctx)
    }
}

impl MaintenanceVisit {
    fn set_status(&mut self, ctx: &mut Ctx<'_>, status: &str) -> Result<()> {
        self.status = Some(status.into());
        store::set_value(
            ctx.store,
            Self::DOCTYPE,
            &self.base.name,
            &[("status", Value::from(status))],
        )
    }

    fn schedule_details(&self) -> Vec<String> {
        let header = s(&self.maintenance_schedule_detail);
        if !header.is_empty() {
            return vec![header.to_string()];
        }
        self.purposes
            .iter()
            .map(|p| s(&p.maintenance_schedule_detail))
            .filter(|d| !d.is_empty())
            .map(String::from)
            .collect()
    }

    /// Warranty Claim yang dirujuk baris tujuan.
    fn warranty_claims(&self) -> Vec<String> {
        let mut claims: Vec<String> = self
            .purposes
            .iter()
            .filter(|p| s(&p.prevdoc_doctype) == WARRANTY_CLAIM && !s(&p.prevdoc_docname).is_empty())
            .map(|p| s(&p.prevdoc_docname).to_string())
            .collect();
        claims.sort_unstable();
        claims.dedup();
        claims
    }

    fn validate_serial_no(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for d in &self.purposes {
            let serial_no = s(&d.serial_no);
            if serial_no.is_empty() {
                continue;
            }
            let Some(serial) = get_row(ctx, "Serial No", serial_no)? else {
                return throw(format!(
                    "Row #{}: Selected Serial No no longer exists.",
                    d.base.idx
                ));
            };
            if text(&serial, "item_code") != s(&d.item_code) {
                return throw(format!(
                    "Serial No {} does not belong to Item {}",
                    text(&serial, "serial_no"),
                    s(&d.item_code)
                ));
            }
            if !text(&serial, "warehouse").is_empty()
                && was_delivered_to(ctx, serial_no, s(&d.item_code), s(&self.customer))?
            {
                continue;
            }
            validate_serial_no_for_customer(&serial)?;
        }
        Ok(())
    }

    fn validate_schedule_details(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let details = self.schedule_details();
        if details.is_empty() {
            return Ok(());
        }
        let schedule_name = s(&self.maintenance_schedule);
        let schedule =
            get_row(ctx, MaintenanceSchedule::DOCTYPE, schedule_name)?.filter(|r| int(r, "docstatus") == 1);
        let Some(schedule) = schedule else {
            return throw("Select a submitted Maintenance Schedule for the scheduled visits");
        };
        if text(&schedule, "customer") != s(&self.customer) {
            return throw(format!(
                "Customer {} does not match the customer of Maintenance Schedule {}",
                bold(s(&self.customer)),
                bold(schedule_name)
            ));
        }
        if text(&schedule, "company") != s(&self.company) {
            return throw(format!(
                "Company {} does not match the company of Maintenance Schedule {}",
                bold(s(&self.company)),
                bold(schedule_name)
            ));
        }
        let mut items: Vec<(String, String)> = Vec::new();
        let mut missing = Vec::new();
        for detail in &details {
            let row = get_row(ctx, MaintenanceScheduleDetail::DOCTYPE, detail)?
                .filter(|r| text(r, "parent") == schedule_name);
            match row {
                Some(r) => items.push((detail.clone(), text(&r, "item_code").to_string())),
                None => missing.push(detail.clone()),
            }
        }
        if !missing.is_empty() {
            return throw(format!(
                "Schedule rows {} do not belong to Maintenance Schedule {}",
                missing.join(", "),
                bold(schedule_name)
            ));
        }
        for purpose in &self.purposes {
            let detail = match s(&self.maintenance_schedule_detail) {
                "" => s(&purpose.maintenance_schedule_detail),
                header => header,
            };
            let row_item = items.iter().find(|(d, _)| d == detail).map(|(_, i)| i.as_str());
            if row_item.is_some_and(|i| !i.is_empty() && i != s(&purpose.item_code)) {
                return throw(format!(
                    "Row #{}: Item {} does not match the item of its schedule row",
                    purpose.base.idx,
                    bold(s(&purpose.item_code))
                ));
            }
        }
        Ok(())
    }

    fn validate_warranty_claims(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let claims = self.warranty_claims();
        if claims.is_empty() || !ctx.registry.has(WARRANTY_CLAIM) {
            return Ok(());
        }
        let mut other = Vec::new();
        for claim in claims {
            let matching = get_row(ctx, WARRANTY_CLAIM, &claim)?.is_some_and(|r| {
                text(&r, "customer") == s(&self.customer) && text(&r, "company") == s(&self.company)
            });
            if !matching {
                other.push(claim);
            }
        }
        if !other.is_empty() {
            return throw(format!(
                "Warranty Claims {} do not belong to Customer {} and Company {}",
                other.join(", "),
                bold(s(&self.customer)),
                bold(s(&self.company))
            ));
        }
        Ok(())
    }

    fn validate_maintenance_date(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for detail in self.schedule_details() {
            let item_ref = value(ctx, MaintenanceScheduleDetail::DOCTYPE, &detail, "item_reference")?;
            let Some(item) = get_row(ctx, "Maintenance Schedule Item", &item_ref)? else {
                continue;
            };
            let (start, end) = (date(&item, "start_date"), date(&item, "end_date"));
            let visit = self.mntc_date;
            let outside = visit.is_some_and(|v| start.is_some_and(|d| v < d) || end.is_some_and(|d| v > d));
            if outside {
                return throw(format!(
                    "Date must be between {} and {}",
                    fmt_date(start),
                    fmt_date(end)
                ));
            }
        }
        Ok(())
    }

    /// Kunjungan tersubmit lain yang merujuk Warranty Claim ini.
    fn other_visits_of_claim(&self, ctx: &mut Ctx<'_>, claim: &str) -> Result<Vec<VisitRow>> {
        let mut out: Vec<VisitRow> = Vec::new();
        for purpose in find(
            ctx,
            MaintenanceVisitPurpose::DOCTYPE,
            &[("prevdoc_docname", Value::from(claim))],
        )? {
            let parent = text(&purpose, "parent").to_string();
            if parent == self.base.name || out.iter().any(|v| v.name == parent) {
                continue;
            }
            let Some(visit) = get_row(ctx, Self::DOCTYPE, &parent)? else {
                continue;
            };
            if int(&visit, "docstatus") != 1 {
                continue;
            }
            out.push(VisitRow {
                name: parent,
                mntc_date: date(&visit, "mntc_date"),
                mntc_time: time(text(&visit, "mntc_time")),
                completion_status: text(&visit, "completion_status").to_string(),
                service_person: text(&purpose, "service_person").to_string(),
                work_done: text(&purpose, "work_done").to_string(),
            });
        }
        Ok(out)
    }

    /// `update_customer_issue`: status, tanggal, dan petugas penyelesaian pada Warranty Claim.
    fn update_customer_issue(&self, ctx: &mut Ctx<'_>, submitting: bool) -> Result<()> {
        if !s(&self.maintenance_schedule).is_empty() || !ctx.registry.has(WARRANTY_CLAIM) {
            return Ok(());
        }
        for d in &self.purposes {
            let claim = s(&d.prevdoc_docname);
            if claim.is_empty() || s(&d.prevdoc_doctype) != WARRANTY_CLAIM {
                continue;
            }
            let others = self.other_visits_of_claim(ctx, claim)?;
            // Kunjungan yang belum tuntas tidak boleh membuka klaim yang sudah ditutup kunjungan tuntas.
            if s(&self.completion_status) != FULLY_COMPLETED
                && others.iter().any(|v| v.completion_status == FULLY_COMPLETED)
            {
                continue;
            }
            let (date, person, work, status) = if submitting {
                (
                    self.mntc_date,
                    s(&d.service_person).to_string(),
                    s(&d.work_done).to_string(),
                    claim_status(s(&self.completion_status)),
                )
            } else {
                match others.into_iter().max_by(|a, b| a.name.cmp(&b.name)) {
                    Some(v) => (
                        v.mntc_date,
                        v.service_person,
                        v.work_done,
                        claim_status(&v.completion_status),
                    ),
                    None => (None, String::new(), String::new(), "Open"),
                }
            };
            if get_row(ctx, WARRANTY_CLAIM, claim)?.is_none() {
                continue;
            }
            let resolved_by = user_of_sales_person(ctx, &person)?;
            let optional = |v: String| if v.is_empty() { Value::Null } else { Value::from(v) };
            store::set_value(
                ctx.store,
                WARRANTY_CLAIM,
                claim,
                &[
                    (
                        "resolution_date",
                        optional(date.map(|d| format!("{d} 00:00:00")).unwrap_or_default()),
                    ),
                    ("resolved_by", optional(resolved_by.unwrap_or_default())),
                    ("resolution_details", optional(work)),
                    ("status", Value::from(status)),
                ],
            )?;
        }
        Ok(())
    }

    /// `check_if_last_visit`: hanya kunjungan terakhir sebuah klaim yang boleh dibatalkan.
    fn check_if_last_visit(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(claim) = self
            .purposes
            .iter()
            .filter(|p| s(&p.prevdoc_doctype) == WARRANTY_CLAIM && !s(&p.prevdoc_docname).is_empty())
            .map(|p| s(&p.prevdoc_docname).to_string())
            .next_back()
        else {
            return Ok(());
        };
        let later: Vec<String> = self
            .other_visits_of_claim(ctx, &claim)?
            .into_iter()
            .filter(|v| {
                let after_date = matches!((v.mntc_date, self.mntc_date), (Some(a), Some(b)) if a > b);
                let later_time = v.mntc_date == self.mntc_date
                    && matches!((v.mntc_time, self.mntc_time), (Some(a), Some(b)) if a > b);
                after_date || later_time
            })
            .map(|v| v.name)
            .collect();
        if !later.is_empty() {
            return throw(format!(
                "Cancel Maintenance Visits {} before cancelling this Maintenance Visit",
                later.join(",")
            ));
        }
        self.update_customer_issue(ctx, false)
    }

    /// `update_status_and_actual_date`: status dan tanggal aktual baris jadwal dari kunjungan tersubmit.
    fn update_status_and_actual_date(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for detail in self.schedule_details() {
            let visits = submitted_visits_of_row(ctx, &detail)?;
            let latest = visits
                .iter()
                .find(|v| v.0 == FULLY_COMPLETED)
                .or_else(|| visits.first());
            let status = latest.map_or("Pending", |v| v.0.as_str()).to_string();
            let actual = latest
                .and_then(|v| v.1)
                .map_or(Value::Null, |d| Value::from(d.to_string()));
            if get_row(ctx, MaintenanceScheduleDetail::DOCTYPE, &detail)?.is_some() {
                store::set_value(
                    ctx.store,
                    MaintenanceScheduleDetail::DOCTYPE,
                    &detail,
                    &[
                        ("completion_status", Value::from(status)),
                        ("actual_date", actual),
                    ],
                )?;
            }
        }
        Ok(())
    }
}

/// `was_delivered_to`: Serial No pernah dikirim ke pelanggan ini (misalnya kembali untuk diperbaiki). Delivery
/// Note dan Sales Invoice ada di lapisan lain; bila tidak dimuat, dianggap belum pernah dikirim.
fn was_delivered_to(ctx: &mut Ctx<'_>, serial_no: &str, item_code: &str, customer: &str) -> Result<bool> {
    let mut vouchers: Vec<(String, String)> = Vec::new();
    for entry in find(
        ctx,
        "Serial and Batch Entry",
        &[("serial_no", Value::from(serial_no))],
    )? {
        if int(&entry, "docstatus") == 1
            && int(&entry, "is_cancelled") == 0
            && text(&entry, "type_of_transaction") == "Outward"
        {
            vouchers.push((
                text(&entry, "voucher_type").to_string(),
                text(&entry, "voucher_no").to_string(),
            ));
        }
    }
    // Pengiriman lama yang tercatat langsung di Stock Ledger Entry.
    for entry in find(
        ctx,
        "Stock Ledger Entry",
        &[("item_code", Value::from(item_code))],
    )? {
        let outward =
            frappe_core::num::flt(entry.get("actual_qty").unwrap_or(&Value::Null)).is_sign_negative();
        if outward
            && int(&entry, "is_cancelled") == 0
            && split_serial_nos(text(&entry, "serial_no"))
                .iter()
                .any(|n| n == serial_no)
        {
            vouchers.push((
                text(&entry, "voucher_type").to_string(),
                text(&entry, "voucher_no").to_string(),
            ));
        }
    }
    for (doctype, name) in vouchers {
        if matches!(doctype.as_str(), "Delivery Note" | "Sales Invoice")
            && get_row(ctx, &doctype, &name)?.is_some_and(|r| text(&r, "customer") == customer)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

struct VisitRow {
    name: String,
    mntc_date: Option<NaiveDate>,
    mntc_time: Option<NaiveTime>,
    completion_status: String,
    service_person: String,
    work_done: String,
}

fn claim_status(completion: &str) -> &'static str {
    match completion {
        FULLY_COMPLETED => "Closed",
        "Partially Completed" => "Work In Progress",
        _ => "Open",
    }
}

fn time(raw: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(raw, "%H:%M:%S%.f").ok()
}

/// (completion_status, mntc_date) kunjungan tersubmit yang merujuk baris jadwal, terbaru dulu.
fn submitted_visits_of_row(ctx: &mut Ctx<'_>, detail: &str) -> Result<Vec<(String, Option<NaiveDate>)>> {
    let mut parents: Vec<String> = find(
        ctx,
        MaintenanceVisit::DOCTYPE,
        &[("maintenance_schedule_detail", Value::from(detail))],
    )?
    .iter()
    .map(|r| text(r, "name").to_string())
    .collect();
    for purpose in find(
        ctx,
        MaintenanceVisitPurpose::DOCTYPE,
        &[("maintenance_schedule_detail", Value::from(detail))],
    )? {
        parents.push(text(&purpose, "parent").to_string());
    }
    parents.sort_unstable();
    parents.dedup();
    let mut visits: Vec<(Option<NaiveDate>, Option<NaiveDateTime>, String)> = Vec::new();
    for parent in parents {
        let Some(row) = get_row(ctx, MaintenanceVisit::DOCTYPE, &parent)? else {
            continue;
        };
        // Baris jadwal di header mengalahkan yang ada di baris tujuan.
        let header = text(&row, "maintenance_schedule_detail");
        if int(&row, "docstatus") != 1 || (!header.is_empty() && header != detail) {
            continue;
        }
        visits.push((
            date(&row, "mntc_date"),
            datetime(&row, "creation"),
            text(&row, "completion_status").to_string(),
        ));
    }
    visits.sort_by_key(|v| std::cmp::Reverse((v.0, v.1)));
    Ok(visits.into_iter().map(|(d, _, status)| (status, d)).collect())
}

/// `support/doctype/warranty_claim.make_maintenance_visit`: kunjungan baru (belum disimpan) untuk klaim;
/// `None` bila klaim sudah punya kunjungan tuntas.
pub fn make_visit_from_warranty_claim(
    ctx: &mut Ctx<'_>,
    source_name: &str,
) -> Result<Option<MaintenanceVisit>> {
    for purpose in find(
        ctx,
        MaintenanceVisitPurpose::DOCTYPE,
        &[("prevdoc_docname", Value::from(source_name))],
    )? {
        let parent = text(&purpose, "parent").to_string();
        if get_row(ctx, MaintenanceVisit::DOCTYPE, &parent)?
            .is_some_and(|v| int(&v, "docstatus") == 1 && text(&v, "completion_status") == FULLY_COMPLETED)
        {
            return Ok(None);
        }
    }
    let Some(claim) = get_row(ctx, WARRANTY_CLAIM, source_name)? else {
        return throw(format!("Warranty Claim {source_name} not found"));
    };
    let mut visit: MaintenanceVisit = document::new_doc(ctx)?;
    let field = |key: &str| Some(text(&claim, key).to_string()).filter(|v| !v.is_empty());
    visit.customer = field("customer");
    visit.customer_name = field("customer_name");
    visit.company = field("company");
    visit.contact_person = field("contact_person");
    visit.contact_mobile = field("contact_mobile");
    visit.contact_email = field("contact_email");
    visit.contact_display = field("contact_display");
    visit.customer_address = field("customer_address");
    visit.address_display = field("address_display");
    visit.territory = field("territory");
    visit.customer_group = field("customer_group");
    if field("item_code").is_some() {
        visit.purposes.push(serde_json::from_value(json!({
            "item_code": field("item_code"),
            "item_name": field("item_name"),
            "description": field("description"),
            "serial_no": field("serial_no"),
            "prevdoc_doctype": WARRANTY_CLAIM,
            "prevdoc_docname": source_name,
        }))?);
    }
    Ok(Some(visit))
}
