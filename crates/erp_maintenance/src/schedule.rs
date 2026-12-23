//! Maintenance Schedule (MNT-05-001), port `maintenance/doctype/maintenance_schedule/maintenance_schedule.py`:
//! jadwal kunjungan per item, pemeriksaan Serial No dan masa AMC, Event kalender, dan penghapusannya.
//!
//! Termasuk `make_maintenance_visit` (MNT-06-001) dan endpoint pendamping (MNT-09-001).
//! Belum: `set_customer_details` (alamat/kontak bawaan dari TransactionBase).

use erp_support::customer::set_customer_details;
use frappe_core::document::{self, Controller};
use frappe_core::meta::chrono::{Duration, NaiveDate};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::permissions::{self, Perm};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result, doctypes::Event};

use crate::util::{
    bold, date, datetime, delete_events, find, fmt_date, get_row, int, s, serial_nos_of, text, throw,
    validate_serial_no_for_customer, value,
};
use crate::{MaintenanceSchedule, MaintenanceScheduleDetail, MaintenanceScheduleItem, MaintenanceVisit};

erp_support::has_customer!(MaintenanceSchedule);

impl Controller for MaintenanceSchedule {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        set_customer_details(ctx, self)?;
        self.validate_end_date_visits()?;
        self.validate_maintenance_detail()?;
        self.validate_sales_order(ctx)?;
        self.validate_serial_no_bundle(ctx)?;
        if self.schedules.is_empty() || self.validate_items_table_change(ctx)? || self.validate_no_of_visits()
        {
            self.generate_schedule(ctx)?;
        }
        Ok(())
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.set_status(ctx, "Draft")
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.schedules.is_empty() {
            return throw("Please click on 'Generate Schedule' to get schedule");
        }
        self.check_serial_no_added()?;
        self.validate_schedule()?;
        for d in self.items.clone() {
            let item_code = s(&d.item_code).to_string();
            let serial_nos = serial_nos_of(ctx, &item_code, &d.serial_and_batch_bundle, &d.serial_no)?;
            if !serial_nos.is_empty() {
                self.validate_serial_no(ctx, &item_code, &serial_nos, d.start_date)?;
                update_amc_date(ctx, &serial_nos, d.end_date)?;
            }
            self.make_events(ctx, &d)?;
        }
        self.set_status(ctx, "Submitted")
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        for d in self.items.clone() {
            let serial_nos = serial_nos_with_row_amc_date(ctx, &d)?;
            if serial_nos.is_empty() {
                continue;
            }
            let item_code = s(&d.item_code).to_string();
            let expiry = self.other_amc_expiry_dates(ctx, &item_code, &serial_nos)?;
            for serial_no in &serial_nos {
                let date = expiry.iter().find(|(n, _)| n == serial_no).map(|(_, d)| *d);
                update_amc_date(ctx, std::slice::from_ref(serial_no), date)?;
            }
        }
        self.set_status(ctx, "Cancelled")?;
        delete_events(ctx, Self::DOCTYPE, &self.base.name)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        delete_events(ctx, Self::DOCTYPE, &self.base.name)
    }
}

impl MaintenanceSchedule {
    fn set_status(&mut self, ctx: &mut Ctx<'_>, status: &str) -> Result<()> {
        self.status = Some(status.into());
        store::set_value(
            ctx.store,
            Self::DOCTYPE,
            &self.base.name,
            &[("status", Value::from(status))],
        )
    }

    /// `generate_schedule`: susun ulang tabel `schedules` dari `items` (hanya draf).
    pub fn generate_schedule(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.base.docstatus != DocStatus::Draft {
            return Ok(());
        }
        self.validate_serial_no_bundle(ctx)?;
        self.schedules.clear();
        let mut count = 1;
        for d in self.items.clone() {
            self.validate_maintenance_detail()?;
            let serial_text = if s(&d.serial_and_batch_bundle).is_empty() {
                d.serial_no.clone()
            } else {
                let item_code = s(&d.item_code).to_string();
                let ids = serial_nos_of(ctx, &item_code, &d.serial_and_batch_bundle, &d.serial_no)?;
                Some(serial_numbers(ctx, &ids)?.join("\n"))
            };
            let dates = self.create_schedule_list(ctx, &d)?;
            for scheduled in dates {
                let mut child = MaintenanceScheduleDetail {
                    item_code: d.item_code.clone(),
                    item_name: d.item_name.clone(),
                    scheduled_date: Some(scheduled),
                    serial_no: serial_text.clone(),
                    sales_person: d.sales_person.clone(),
                    completion_status: Some("Pending".into()),
                    item_reference: Some(d.base.name.clone()),
                    ..MaintenanceScheduleDetail::default()
                };
                child.base.idx = count;
                self.schedules.push(child);
                count += 1;
            }
        }
        Ok(())
    }

    /// `validate_end_date_visits`: isi/periksa tanggal akhir dan jumlah kunjungan menurut periodisitas.
    pub fn validate_end_date_visits(&mut self) -> Result<()> {
        for item in &mut self.items {
            let days = match s(&item.periodicity) {
                "Weekly" => 7,
                "Monthly" => 30,
                "Quarterly" => 91,
                "Half Yearly" => 182,
                "Yearly" => 365,
                _ => continue,
            };
            let Some(start) = item.start_date else {
                continue;
            };
            let end = *item
                .end_date
                .get_or_insert_with(|| start + Duration::days(item.no_of_visits.max(1) * days));
            let visits = (((end - start).num_days() + 1) as f64 / days as f64).round_ties_even() as i64;
            if item.no_of_visits == 0 {
                item.no_of_visits = visits;
            } else if item.no_of_visits != visits {
                return throw(format!(
                    "Row {}: {} {} visits need an End Date of {}. Change the End Date or the Number of \
                     Visits.",
                    item.base.idx,
                    item.no_of_visits,
                    s(&item.periodicity),
                    fmt_date(Some(start + Duration::days(item.no_of_visits * days)))
                ));
            }
        }
        Ok(())
    }

    fn validate_maintenance_detail(&self) -> Result<()> {
        if self.items.is_empty() {
            return throw("Please enter Maintenance Details first");
        }
        for d in &self.items {
            let item_code = s(&d.item_code);
            if item_code.is_empty() {
                return throw("Please select item code");
            }
            let (Some(start), Some(end)) = (d.start_date, d.end_date) else {
                return throw(format!(
                    "Please select Start Date and End Date for Item {item_code}"
                ));
            };
            if d.no_of_visits == 0 {
                return throw("Please mention no of visits required");
            }
            if start >= end {
                return throw(format!(
                    "Start date should be less than end date for Item {item_code}"
                ));
            }
            let days = (end - start).num_days();
            if d.no_of_visits > days {
                return throw(format!(
                    "Row {}: Number of visits can not be more than the {days} days between Start and End Date",
                    d.base.idx
                ));
            }
        }
        Ok(())
    }

    fn validate_sales_order(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for d in &self.items {
            let sales_order = s(&d.sales_order);
            if sales_order.is_empty() {
                continue;
            }
            for row in find(
                ctx,
                MaintenanceScheduleItem::DOCTYPE,
                &[("sales_order", Value::from(sales_order))],
            )? {
                let parent = text(&row, "parent").to_string();
                if get_row(ctx, Self::DOCTYPE, &parent)?.is_some_and(|p| int(&p, "docstatus") == 1) {
                    return throw(format!(
                        "Maintenance Schedule {parent} exists against {sales_order}"
                    ));
                }
            }
        }
        Ok(())
    }

    fn validate_serial_no_bundle(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        for item in &self.items {
            let id = s(&item.serial_and_batch_bundle);
            let Some(bundle) = get_row(ctx, "Serial and Batch Bundle", id)? else {
                continue;
            };
            if text(&bundle, "voucher_type") != Self::DOCTYPE {
                return throw(format!(
                    "Serial and Batch Bundle {id} should have voucher type as 'Maintenance Schedule'"
                ));
            }
            if s(&item.item_code) != text(&bundle, "item_code") {
                return throw(format!(
                    "Row #{}: Serial and Batch Bundle does not belong to Item {}",
                    item.base.idx,
                    s(&item.item_code)
                ));
            }
        }
        Ok(())
    }

    /// `validate_items_table_change`: ada baris item yang berubah dibanding versi tersimpan.
    fn validate_items_table_change(&self, ctx: &Ctx<'_>) -> Result<bool> {
        let Some(before) = document::previous::<Self>(ctx, self)? else {
            return Ok(false);
        };
        Ok(before.items.iter().zip(&self.items).any(|(a, b)| {
            s(&a.item_code) != s(&b.item_code)
                || a.start_date != b.start_date
                || a.end_date != b.end_date
                || s(&a.periodicity) != s(&b.periodicity)
                || s(&a.sales_person) != s(&b.sales_person)
                || a.no_of_visits != b.no_of_visits
                || s(&a.serial_no) != s(&b.serial_no)
                || s(&a.serial_and_batch_bundle) != s(&b.serial_and_batch_bundle)
        }))
    }

    fn validate_no_of_visits(&self) -> bool {
        self.schedules.len() as i64 != self.items.iter().map(|d| d.no_of_visits).sum::<i64>()
    }

    fn create_schedule_list(
        &self,
        ctx: &mut Ctx<'_>,
        item: &MaintenanceScheduleItem,
    ) -> Result<Vec<NaiveDate>> {
        let (Some(start), Some(end)) = (item.start_date, item.end_date) else {
            return Ok(Vec::new());
        };
        let visits = item.no_of_visits.max(1);
        // `add_days` Python membuang pecahan hari pada setiap langkah.
        let step = (end - start).num_days() / visits;
        let sales_person = s(&item.sales_person).to_string();
        let holidays = self.holidays(ctx, &sales_person)?;
        let mut list = Vec::new();
        let mut current = start;
        for _ in 0..item.no_of_visits {
            if current >= end {
                continue;
            }
            current += Duration::days(step);
            if (list.len() as i64) < item.no_of_visits {
                let mut scheduled = shift_from_holidays(current, &holidays, start);
                if scheduled > end {
                    if scheduled != current {
                        return throw(format!(
                            "Every day from {} to {} is a holiday for Sales Person {sales_person}.",
                            fmt_date(Some(start)),
                            fmt_date(Some(end))
                        ));
                    }
                    scheduled = end;
                }
                list.push(scheduled);
            }
        }
        Ok(list)
    }

    /// Hari libur Sales Person (lewat Employee) atau bawaan Company.
    fn holidays(&self, ctx: &mut Ctx<'_>, sales_person: &str) -> Result<Vec<NaiveDate>> {
        let employee = value(ctx, "Sales Person", sales_person, "employee")?;
        let mut list = String::new();
        let mut company = s(&self.company).to_string();
        if !employee.is_empty() {
            if let Some(row) = get_row(ctx, "Employee", &employee)? {
                list = text(&row, "holiday_list").to_string();
                company = text(&row, "company").to_string();
            }
        }
        if list.is_empty() {
            list = value(ctx, "Company", &company, "default_holiday_list")?;
        }
        if list.is_empty() {
            return Ok(Vec::new());
        }
        Ok(find(ctx, "Holiday", &[("parent", Value::from(list.as_str()))])?
            .iter()
            .filter_map(|r| date(r, "holiday_date"))
            .collect())
    }

    fn check_serial_no_added(&self) -> Result<()> {
        let with_serial: Vec<&str> = self
            .items
            .iter()
            .filter(|d| !s(&d.serial_no).is_empty())
            .map(|d| s(&d.item_code))
            .collect();
        for m in &self.schedules {
            let item_code = s(&m.item_code);
            if with_serial.contains(&item_code) && s(&m.serial_no).is_empty() {
                return throw(format!(
                    "Please click on 'Generate Schedule' to fetch Serial No added for Item {item_code}"
                ));
            }
        }
        Ok(())
    }

    fn validate_schedule(&self) -> Result<()> {
        let mut items: Vec<&str> = self.items.iter().map(|d| s(&d.item_code)).collect();
        items.sort_unstable();
        items.dedup();
        let mut scheduled: Vec<&str> = self.schedules.iter().map(|d| s(&d.item_code)).collect();
        scheduled.sort_unstable();
        scheduled.dedup();
        if items.len() != scheduled.len() {
            return throw(
                "Maintenance Schedule is not generated for all the items. Please click on 'Generate Schedule'",
            );
        }
        if items.iter().any(|i| !scheduled.contains(i)) {
            return throw("Please click on 'Generate Schedule'");
        }
        Ok(())
    }

    fn validate_serial_no(
        &self,
        ctx: &mut Ctx<'_>,
        item_code: &str,
        serial_nos: &[String],
        amc_start: Option<NaiveDate>,
    ) -> Result<()> {
        for serial_no in serial_nos {
            let Some(serial) = get_row(ctx, "Serial No", serial_no)? else {
                return throw("A selected Serial No no longer exists. Please select it again.");
            };
            let number = match text(&serial, "serial_no") {
                "" => serial_no.clone(),
                n => n.to_string(),
            };
            if text(&serial, "item_code") != item_code {
                return throw(format!(
                    "Serial No {} does not belong to Item {}",
                    bold(&number),
                    bold(item_code)
                ));
            }
            if let Some(until) = date(&serial, "warranty_expiry_date") {
                if amc_start.is_some_and(|start| until >= start) {
                    return throw(format!("Serial No {number} is under warranty until {until}"));
                }
            }
            if let Some(until) = date(&serial, "amc_expiry_date") {
                if amc_start.is_some_and(|start| until >= start) {
                    return throw(format!(
                        "Serial No {number} is under maintenance contract until {until}"
                    ));
                }
            }
            validate_serial_no_for_customer(&serial)?;
            if let Some(delivered) = delivery_date(ctx, item_code, serial_no)? {
                if amc_start.is_some_and(|start| delivered >= start) {
                    return throw(format!(
                        "Maintenance start date can not be before delivery date for Serial No {number}"
                    ));
                }
            }
        }
        Ok(())
    }

    /// Satu Event per baris jadwal item ini, pukul 10:00, dengan peserta dokumen dan Sales Person.
    fn make_events(&self, ctx: &mut Ctx<'_>, item: &MaintenanceScheduleItem) -> Result<()> {
        let sales_person = s(&item.sales_person);
        let email = sales_person_email(ctx, sales_person)?;
        let description = format!(
            "Reference: {}, Item Code: {} and Customer: {}",
            self.base.name,
            s(&item.item_code),
            s(&self.customer)
        );
        let rows = self
            .schedules
            .iter()
            .filter(|r| s(&r.item_reference) == item.base.name);
        for row in rows {
            let Some(day) = row.scheduled_date else {
                continue;
            };
            let mut participants = vec![json!({"reference_doctype": Self::DOCTYPE,
                "reference_docname": self.base.name})];
            if let Some(email) = &email {
                participants.push(json!({"reference_doctype": "Sales Person",
                    "reference_docname": sales_person, "email": email}));
            }
            let mut event: Event = serde_json::from_value(json!({
                "subject": description,
                "description": description,
                "starts_on": format!("{day} 10:00:00"),
                "event_type": "Private",
                "event_participants": participants,
            }))?;
            ctx.with_flags(
                |f| f.ignore_permissions = true,
                |ctx| document::insert(ctx, &mut event),
            )?;
        }
        Ok(())
    }

    /// `get_other_amc_expiry_dates`: tanggal akhir terbaru tiap Serial No dari jadwal tersubmit lain.
    fn other_amc_expiry_dates(
        &self,
        ctx: &mut Ctx<'_>,
        item_code: &str,
        serial_nos: &[String],
    ) -> Result<Vec<(String, NaiveDate)>> {
        let mut out: Vec<(String, NaiveDate)> = Vec::new();
        let rows = find(
            ctx,
            MaintenanceScheduleItem::DOCTYPE,
            &[("item_code", Value::from(item_code))],
        )?;
        for row in rows {
            let parent = text(&row, "parent").to_string();
            if parent == self.base.name || int(&row, "docstatus") != 1 {
                continue;
            }
            let Some(end) = date(&row, "end_date") else {
                continue;
            };
            let bundle = Some(text(&row, "serial_and_batch_bundle").to_string());
            let serial_text = Some(text(&row, "serial_no").to_string());
            for name in serial_nos_of(ctx, item_code, &bundle, &serial_text)? {
                if !serial_nos.contains(&name) {
                    continue;
                }
                match out.iter_mut().find(|(n, _)| *n == name) {
                    Some((_, d)) => *d = (*d).max(end),
                    None => out.push((name, end)),
                }
            }
        }
        Ok(out)
    }

    /// `get_pending_data`: tanggal (`date`), item (`items`), atau nama baris (`id`) yang masih Pending.
    pub fn get_pending_data(
        &self,
        data_type: &str,
        s_date: Option<&str>,
        item_name: Option<&str>,
    ) -> Result<String> {
        let pending = |r: &&MaintenanceScheduleDetail| s(&r.completion_status) == "Pending";
        match data_type {
            "date" => {
                let Some(item_name) = item_name else {
                    return throw("Item Name is required.");
                };
                Ok(self
                    .schedules
                    .iter()
                    .filter(pending)
                    .filter(|r| s(&r.item_name) == item_name)
                    .map(|r| format!("\n{}", fmt_date(r.scheduled_date)))
                    .collect())
            }
            "items" => Ok(self
                .items
                .iter()
                .filter(|i| {
                    self.schedules
                        .iter()
                        .filter(pending)
                        .any(|r| r.item_name == i.item_name)
                })
                .map(|i| format!("\n{}", s(&i.item_name)))
                .collect()),
            "id" => {
                let Some(s_date) = s_date else {
                    return throw("Scheduled Date is required.");
                };
                Ok(self
                    .schedules
                    .iter()
                    .filter(pending)
                    .find(|r| Some(s(&r.item_name)) == item_name && fmt_date(r.scheduled_date) == s_date)
                    .map(|r| r.base.name.clone())
                    .unwrap_or_default())
            }
            _ => Ok(String::new()),
        }
    }
}

fn shift_from_holidays(day: NaiveDate, holidays: &[NaiveDate], start: NaiveDate) -> NaiveDate {
    let mut working = day;
    while holidays.contains(&working) {
        working -= Duration::days(1);
    }
    if working < start {
        working = day;
        while holidays.contains(&working) {
            working += Duration::days(1);
        }
    }
    working
}

/// Nomor seri (bukan nama dokumen) dari daftar Serial No.
fn serial_numbers(ctx: &mut Ctx<'_>, names: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for name in names {
        let number = value(ctx, "Serial No", name, "serial_no")?;
        out.push(if number.is_empty() { name.clone() } else { number });
    }
    Ok(out)
}

/// `Sales Person.get_email_id`: email User dari Employee. Tanpa User ID hanya diperingatkan (tanpa email).
fn sales_person_email(ctx: &mut Ctx<'_>, sales_person: &str) -> Result<Option<String>> {
    let employee = value(ctx, "Sales Person", sales_person, "employee")?;
    if employee.is_empty() {
        return Ok(None);
    }
    let user = value(ctx, "Employee", &employee, "user_id")?;
    if user.is_empty() {
        return Ok(None);
    }
    let email = value(ctx, "User", &user, "email")?;
    Ok(Some(if email.is_empty() { user } else { email }))
}

/// Tulis `amc_expiry_date` Serial No.
fn update_amc_date(ctx: &mut Ctx<'_>, serial_nos: &[String], until: Option<NaiveDate>) -> Result<()> {
    let value = until.map_or(Value::Null, |d| Value::from(d.to_string()));
    for serial_no in serial_nos {
        if get_row(ctx, "Serial No", serial_no)?.is_some() {
            store::set_value(
                ctx.store,
                "Serial No",
                serial_no,
                &[("amc_expiry_date", value.clone())],
            )?;
        }
    }
    Ok(())
}

/// Serial No yang masih memakai tanggal AMC yang ditulis baris ini saat submit.
fn serial_nos_with_row_amc_date(ctx: &mut Ctx<'_>, item: &MaintenanceScheduleItem) -> Result<Vec<String>> {
    let item_code = s(&item.item_code).to_string();
    let serial_nos = serial_nos_of(ctx, &item_code, &item.serial_and_batch_bundle, &item.serial_no)?;
    let Some(end) = item.end_date else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for name in serial_nos {
        if get_row(ctx, "Serial No", &name)?.is_some_and(|r| date(&r, "amc_expiry_date") == Some(end)) {
            out.push(name);
        }
    }
    Ok(out)
}

/// Pengiriman keluar terakhir (Delivery Note/Sales Invoice) dari bundle atau Stock Ledger Entry lama.
fn delivery_date(ctx: &mut Ctx<'_>, item_code: &str, serial_no: &str) -> Result<Option<NaiveDate>> {
    let delivery = |r: &Row| matches!(text(r, "voucher_type"), "Delivery Note" | "Sales Invoice");
    let entries = find(
        ctx,
        "Serial and Batch Entry",
        &[
            ("serial_no", Value::from(serial_no)),
            ("item_code", Value::from(item_code)),
        ],
    )?;
    let latest = entries
        .iter()
        .filter(|r| {
            delivery(r)
                && int(r, "docstatus") == 1
                && int(r, "is_cancelled") == 0
                && text(r, "type_of_transaction") == "Outward"
        })
        .filter_map(|r| datetime(r, "posting_datetime"))
        .max();
    if let Some(latest) = latest {
        return Ok(Some(latest.date()));
    }
    let entries = find(
        ctx,
        "Stock Ledger Entry",
        &[("item_code", Value::from(item_code))],
    )?;
    Ok(entries
        .iter()
        .filter(|r| {
            delivery(r)
                && int(r, "is_cancelled") == 0
                && frappe_core::num::flt(r.get("actual_qty").unwrap_or(&Value::Null)).is_sign_negative()
                && crate::util::split_serial_nos(text(r, "serial_no"))
                    .iter()
                    .any(|n| n == serial_no)
        })
        .filter_map(|r| datetime(r, "posting_datetime"))
        .max()
        .map(|d| d.date()))
}

/// `get_serial_nos_from_schedule`: Serial No baris jadwal untuk satu item.
pub fn get_serial_nos_from_schedule(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    schedule: &str,
) -> Result<Vec<String>> {
    let row = get_row(ctx, MaintenanceSchedule::DOCTYPE, schedule)?;
    permissions::check(ctx, MaintenanceSchedule::DOCTYPE, Perm::Read, row.as_ref())?;
    let mut out: Vec<String> = Vec::new();
    let rows = find(
        ctx,
        MaintenanceScheduleItem::DOCTYPE,
        &[
            ("parent", Value::from(schedule)),
            ("item_code", Value::from(item_code)),
        ],
    )?;
    for row in rows {
        let bundle = Some(text(&row, "serial_and_batch_bundle").to_string());
        let serial_text = Some(text(&row, "serial_no").to_string());
        for name in serial_nos_of(ctx, item_code, &bundle, &serial_text)? {
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    Ok(out)
}

/// `get_serial_no_query`: pasangan (nama, nomor seri) untuk pilihan di kunjungan.
pub fn get_serial_no_query(
    ctx: &mut Ctx<'_>,
    txt: &str,
    start: usize,
    page_len: usize,
    item_code: &str,
    schedule: Option<&str>,
) -> Result<Vec<(String, String)>> {
    if item_code.is_empty() {
        return Ok(Vec::new());
    }
    let limit_to = match schedule {
        Some(schedule) => get_serial_nos_from_schedule(ctx, item_code, schedule)?,
        None => Vec::new(),
    };
    permissions::check(ctx, "Serial No", Perm::Read, None)?;
    let txt = txt.to_lowercase();
    let mut out: Vec<(String, String)> = find(ctx, "Serial No", &[("item_code", Value::from(item_code))])?
        .iter()
        .map(|r| (text(r, "name").to_string(), text(r, "serial_no").to_string()))
        .filter(|(name, number)| {
            (limit_to.is_empty() || limit_to.contains(name))
                && (name.to_lowercase().contains(&txt) || number.to_lowercase().contains(&txt))
        })
        .collect();
    out.sort_by(|a, b| (&a.1, &a.0).cmp(&(&b.1, &b.0)));
    Ok(out.into_iter().skip(start).take(page_len).collect())
}

/// `make_maintenance_visit`: kunjungan terjadwal (belum disimpan) dari jadwal yang sudah disubmit.
pub fn make_maintenance_visit(
    ctx: &mut Ctx<'_>,
    source_name: &str,
    item_name: Option<&str>,
    s_id: Option<&str>,
) -> Result<MaintenanceVisit> {
    let source: MaintenanceSchedule = document::get(ctx, source_name)?;
    if source.base.docstatus != DocStatus::Submitted {
        return throw(format!("Maintenance Schedule {source_name} must be submitted"));
    }
    let mut visit: MaintenanceVisit = document::new_doc(ctx)?;
    visit.maintenance_schedule = Some(source_name.into());
    visit.maintenance_type = Some("Scheduled".into());
    visit.customer = source.customer.clone();
    visit.customer_name = source.customer_name.clone();
    visit.company = source.company.clone();
    visit.contact_person = source.contact_person.clone();
    visit.contact_mobile = source.contact_mobile.clone();
    visit.contact_email = source.contact_email.clone();
    visit.contact_display = source.contact_display.clone();
    visit.customer_address = source.customer_address.clone();
    visit.address_display = source.address_display.clone();
    visit.territory = source.territory.clone();
    visit.customer_group = source.customer_group.clone();
    for row in &source.schedules {
        let wanted = match s_id {
            Some(id) => row.base.name == id,
            None => {
                item_name.is_none_or(|n| s(&row.item_name) == n)
                    && s(&row.completion_status) != "Fully Completed"
            }
        };
        if !wanted {
            continue;
        }
        let item_code = s(&row.item_code).to_string();
        let item = source
            .items
            .iter()
            .find(|i| i.base.name == s(&row.item_reference));
        let serial_ids = match item {
            Some(i) => serial_nos_of(ctx, &item_code, &i.serial_and_batch_bundle, &i.serial_no)?,
            None => serial_nos_of(ctx, &item_code, &None, &row.serial_no)?,
        };
        let serial_no = match serial_ids.as_slice() {
            [only] => Some(only.clone()),
            _ => None,
        };
        visit.purposes.push(serde_json::from_value(json!({
            "item_code": row.item_code,
            "item_name": row.item_name,
            "service_person": row.sales_person,
            "serial_no": serial_no,
            "maintenance_schedule_detail": row.base.name,
        }))?);
    }
    Ok(visit)
}
