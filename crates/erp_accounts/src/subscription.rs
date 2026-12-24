//! Subscription (`subscription.py`, `process_subscription.py`, `subscription_plan.py`): periode tagihan,
//! status, pembuatan invoice, pembatalan/mulai ulang, dan Process Subscription.
//!
//! `Subscription` didefinisikan di `erp_accounts_core`, jadi controllernya ada pada pembungkus
//! [`Billing`] di crate ini (crate inti tidak mengenal Sales/Purchase Invoice).
//! Belum: dimensi akuntansi, deferred revenue/expense, heatmap, dan harga Price List lewat Pricing Rule.

use erp_accounts_core::Subscription;
use frappe_core::document::{self, Controller};
use frappe_core::meta::chrono::{Datelike, Days, Months, NaiveDate};
use frappe_core::meta::serde::{Deserialize, Serialize};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::meta::{DocBase, DocTypeInfo};
use frappe_core::method::Method;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Registry, Result, single};

use crate::common::{flag, float, require, row_of, s, set, text, throw};
use crate::payment_mapper::template_taxes;
use crate::{ProcessSubscription, PurchaseInvoice, SalesInvoice};

const BEGINNING: &str = "Prepaid (bill at period start)";
const DAYS_BEFORE: &str = "Bill N days before period start";
const CANCELLED: &str = "Cancelled";

/// Dokumen Subscription beserta perilakunya.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", transparent)]
pub struct Billing(pub Subscription);

impl DocTypeInfo for Billing {
    const DOCTYPE: &'static str = Subscription::DOCTYPE;
    const MODULE: &'static str = Subscription::MODULE;
    const IS_CHILD: bool = Subscription::IS_CHILD;
    const IS_SINGLE: bool = Subscription::IS_SINGLE;
    const IS_SUBMITTABLE: bool = Subscription::IS_SUBMITTABLE;
    const IS_TREE: bool = Subscription::IS_TREE;

    fn base(&self) -> &DocBase {
        self.0.base()
    }

    fn base_mut(&mut self) -> &mut DocBase {
        self.0.base_mut()
    }
}

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

fn date(row: &Row, key: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text(row, key), "%Y-%m-%d").ok()
}

fn plus_days(date: NaiveDate, days: i64) -> NaiveDate {
    let step = Days::new(days.unsigned_abs());
    let moved = if days < 0 {
        date.checked_sub_days(step)
    } else {
        date.checked_add_days(step)
    };
    moved.unwrap_or(date)
}

fn plus_months(date: NaiveDate, months: i64) -> NaiveDate {
    let step = Months::new(u32::try_from(months.unsigned_abs()).unwrap_or(0));
    let moved = if months < 0 {
        date.checked_sub_months(step)
    } else {
        date.checked_add_months(step)
    };
    moved.unwrap_or(date)
}

fn last_day(date: NaiveDate) -> NaiveDate {
    plus_days(plus_months(date.with_day(1).unwrap_or(date), 1), -1)
}

fn setting(ctx: &mut Ctx<'_>, field: &str) -> Result<i64> {
    if !ctx.registry.has("Subscription Settings") {
        return Ok(0);
    }
    let value = single::get_value(ctx, "Subscription Settings", field)?;
    Ok(frappe_core::num::cint(&value, 0))
}

/// Siklus tagih sebuah paket: `(interval, jumlah)`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Cycle {
    interval: String,
    count: i64,
}

impl Cycle {
    /// `add_to_date(date, **get_billing_cycle_data())`: hari terakhir periode yang mulai pada `from`.
    fn end(&self, from: NaiveDate) -> NaiveDate {
        match self.interval.as_str() {
            "Day" => plus_days(from, self.count - 1),
            "Week" => plus_days(from, self.count * 7 - 1),
            "Month" => plus_days(plus_months(from, self.count), -1),
            "Year" => plus_days(plus_months(from, self.count * 12), -1),
            _ => from,
        }
    }
}

/// Invoice terakhir sebuah subscription (`_get_latest_invoice`).
struct Latest {
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    posting: Option<NaiveDate>,
    due: Option<NaiveDate>,
    status: String,
}

impl Billing {
    fn invoice_doctype(&self) -> &'static str {
        if s(&self.0.party_type) == "Customer" {
            "Sales Invoice"
        } else {
            "Purchase Invoice"
        }
    }

    fn plan_names(&self) -> Vec<(String, f64)> {
        self.0
            .plans
            .iter()
            .map(|row| {
                let plan = row.get("plan").and_then(Value::as_str).unwrap_or("").to_string();
                let qty = row.get("qty").map_or(0.0, |v| float(frappe_core::num::flt(v)));
                (plan, qty)
            })
            .collect()
    }

    /// Siklus berbeda di antara paket (`get_billing_cycle_and_interval`).
    fn cycles(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Cycle>> {
        let mut found: Vec<Cycle> = Vec::new();
        for (plan, _) in self.plan_names() {
            let row = row_of(ctx, "Subscription Plan", &plan)?;
            if row.is_empty() {
                continue;
            }
            let cycle = Cycle {
                interval: text(&row, "billing_interval").to_string(),
                count: row
                    .get("billing_interval_count")
                    .map_or(1, |v| frappe_core::num::cint(v, 1)),
            };
            if !found.contains(&cycle) {
                found.push(cycle);
            }
        }
        Ok(found)
    }

    fn is_trialling(&self, ctx: &Ctx<'_>) -> bool {
        self.0.trial_period_end.is_some_and(|end| ctx.now().date() <= end)
    }

    fn period_start(&self, ctx: &Ctx<'_>, from: Option<NaiveDate>) -> NaiveDate {
        let today = ctx.now().date();
        let start = self.0.start_date.unwrap_or(today);
        match self.0.trial_period_end {
            Some(end) if end > start => plus_days(end, 1),
            _ => match (from, self.0.trial_period_start) {
                (Some(from), _) => from,
                (None, Some(trial)) if self.is_trialling(ctx) => trial,
                _ => today,
            },
        }
    }

    fn period_end(&self, ctx: &mut Ctx<'_>, from: NaiveDate) -> Result<NaiveDate> {
        if let Some(trial) = self.0.trial_period_end {
            if self.is_trialling(ctx) && from < trial {
                return Ok(trial);
            }
        }
        let today = ctx.now().date();
        let start = self.0.start_date.unwrap_or(today);
        let cycle = self.cycles(ctx)?.into_iter().next();
        let mut end = match &cycle {
            Some(cycle) if start < from => {
                // masa percobaan yang memakan satu siklus penuh
                if self.0.next_billing_period_end.unwrap_or(today) < from {
                    cycle.end(from)
                } else {
                    cycle.end(start)
                }
            }
            Some(cycle) => cycle.end(from),
            None => last_day(from),
        };
        if self.0.follow_calendar_months {
            if let Some(cycle) = &cycle {
                end = last_day(plus_months(from, cycle.count - 1));
            }
        }
        match self.0.end_date {
            Some(limit) if end > limit => Ok(limit),
            _ => Ok(end),
        }
    }

    /// `update_subscription_period`.
    fn move_period(&mut self, ctx: &mut Ctx<'_>, from: Option<NaiveDate>) -> Result<()> {
        let start = self.period_start(ctx, from);
        self.0.next_billing_period_start = Some(start);
        self.0.next_billing_period_end = Some(self.period_end(ctx, start)?);
        Ok(())
    }

    fn next_period(&self, ctx: &Ctx<'_>) -> (NaiveDate, NaiveDate) {
        let today = ctx.now().date();
        let start = self.0.next_billing_period_start.unwrap_or(today);
        (start, self.0.next_billing_period_end.unwrap_or(today))
    }

    /// `_next_invoice_trigger_date`.
    fn trigger_date(&self, ctx: &Ctx<'_>) -> NaiveDate {
        let (start, end) = self.next_period(ctx);
        match s(&self.0.generate_invoice_at) {
            BEGINNING => start,
            DAYS_BEFORE => plus_days(start, -self.0.number_of_days),
            _ => end,
        }
    }

    /// Invoice yang belum dibatalkan dan bukan retur.
    fn invoices(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Row>> {
        if self.0.base.name.is_empty() {
            return Ok(Vec::new());
        }
        let filters = [("subscription", Value::from(self.0.base.name.as_str()))];
        let rows = ctx.store.find(self.invoice_doctype(), &filters)?;
        Ok(rows
            .into_iter()
            .filter(|r| r.get("docstatus").map_or(0, |v| frappe_core::num::cint(v, 0)) < 2)
            .filter(|r| !flag(r, "is_return"))
            .collect())
    }

    fn latest(&self, ctx: &mut Ctx<'_>) -> Result<Option<Latest>> {
        let mut rows = self.invoices(ctx)?;
        rows.sort_by_key(|r| date(r, "to_date"));
        Ok(rows.pop().map(|r| Latest {
            from: date(&r, "from_date"),
            to: date(&r, "to_date"),
            posting: date(&r, "posting_date"),
            due: date(&r, "due_date"),
            status: text(&r, "status").to_string(),
        }))
    }

    /// `get_billing_heatmap`: satu sel per hari selama 12 bulan sejak bulan pertama langganan.
    pub fn billing_heatmap(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Value>> {
        let today = ctx.now().date();
        let filters = [("subscription", Value::from(self.0.base.name.as_str()))];
        let mut invoices = ctx.store.find(self.invoice_doctype(), &filters)?;
        invoices.sort_by_key(|r| date(r, "from_date"));
        let docstatus = |r: &Row| r.get("docstatus").map_or(0, |v| frappe_core::num::cint(v, 0));
        let credited: Vec<String> = invoices
            .iter()
            .filter(|r| flag(r, "is_return") && docstatus(r) == 1)
            .map(|r| text(r, "return_against").to_string())
            .collect();
        // (awal, akhir, invoice, nilai, status)
        let mut periods: Vec<(NaiveDate, NaiveDate, Option<String>, f64, &str)> = Vec::new();
        for invoice in &invoices {
            let (Some(from), Some(to)) = (date(invoice, "from_date"), date(invoice, "to_date")) else {
                continue;
            };
            if flag(invoice, "is_return") {
                continue;
            }
            let name = text(invoice, "name").to_string();
            let status = if docstatus(invoice) == 2 {
                "cancelled"
            } else if credited.contains(&name) {
                "refunded"
            } else if text(invoice, "status") == "Paid" {
                "paid"
            } else if date(invoice, "due_date").is_some_and(|d| d < today) {
                "overdue"
            } else {
                "unpaid"
            };
            periods.push((from, to, Some(name), num(invoice, "grand_total"), status));
        }
        // periode berjalan dan sesudahnya yang belum ditagih
        let open = self
            .0
            .next_billing_period_start
            .zip(self.0.next_billing_period_end);
        let ends = self.0.end_date;
        if let Some((start, end)) = open.filter(|(start, _)| ends.is_none_or(|limit| *start <= limit)) {
            let mut upcoming = vec![(start, end)];
            let after = plus_days(end, 1);
            if ends.is_none_or(|limit| after <= limit) {
                upcoming.push((after, self.period_end(ctx, after)?));
            }
            for (from, to) in upcoming {
                if !periods.iter().any(|p| p.0 == from && p.1 == to) {
                    periods.push((from, to, None, 0.0, "planned"));
                }
            }
        }
        let first = self.0.start_date.unwrap_or(today);
        let start = first.with_day(1).unwrap_or(first);
        let end = last_day(plus_months(start, 11));
        let mut cells = Vec::new();
        let mut day = start;
        while day <= end {
            let cell = match periods.iter().find(|p| p.0 <= day && day <= p.1) {
                Some((from, to, invoice, amount, status)) => json!({
                    "date": day.to_string(), "period_start": from.to_string(), "period_end": to.to_string(),
                    "invoice": invoice, "amount": crate::common::json(*amount), "status": status,
                }),
                None => json!({
                    "date": day.to_string(), "status": "planned", "invoice": null, "amount": 0.0,
                    "period_start": null, "period_end": null,
                }),
            };
            cells.push(cell);
            day = plus_days(day, 1);
        }
        Ok(cells)
    }

    /// Invoice tersubmit yang belum `Paid`.
    fn outstanding(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Row>> {
        Ok(self
            .invoices(ctx)?
            .into_iter()
            .filter(|r| r.get("docstatus").map_or(0, |v| frappe_core::num::cint(v, 0)) == 1)
            .filter(|r| text(r, "status") != "Paid")
            .collect())
    }

    fn fully_refunded(&self, ctx: &mut Ctx<'_>, unpaid: &[Row]) -> Result<bool> {
        for invoice in unpaid {
            let filters = [
                ("return_against", Value::from(text(invoice, "name"))),
                ("docstatus", Value::from(1)),
            ];
            let notes = ctx.store.find(self.invoice_doctype(), &filters)?;
            let credited: f64 = notes.iter().map(|r| num(r, "grand_total")).sum();
            if credited.abs() < num(invoice, "outstanding_amount") {
                return Ok(false);
            }
        }
        Ok(!unpaid.is_empty())
    }

    /// `set_subscription_status`.
    fn set_status(&mut self, ctx: &mut Ctx<'_>, posting: Option<NaiveDate>) -> Result<()> {
        if s(&self.0.status) == CANCELLED {
            return Ok(());
        }
        let today = ctx.now().date();
        let latest = self.latest(ctx)?;
        self.0.current_invoice_start = latest.as_ref().and_then(|l| l.from);
        self.0.current_invoice_end = latest.as_ref().and_then(|l| l.to);
        let unpaid = self.outstanding(ctx)?;
        let posting = posting.unwrap_or(today);
        let past_due = latest
            .as_ref()
            .filter(|l| l.status != "Paid")
            .and_then(|l| l.due)
            .filter(|due| today > *due);
        let grace = setting(ctx, "grace_period")?;
        let status = if self.is_trialling(ctx) {
            Some("Trialing")
        } else if self.fully_refunded(ctx, &unpaid)? {
            Some("Refunded")
        } else if unpaid.is_empty() && self.0.end_date.is_some_and(|end| posting > end) {
            Some("Completed")
        } else if past_due.is_some_and(|due| today > plus_days(due, grace)) {
            let cancel = setting(ctx, "cancel_after_grace")? != 0;
            self.0.cancelation_date = cancel.then_some(posting);
            Some(if cancel { CANCELLED } else { "Unpaid" })
        } else if past_due.is_some() {
            Some("Grace Period")
        } else if unpaid.is_empty() {
            Some("Active")
        } else {
            None
        };
        if let Some(status) = status {
            self.0.status = Some(status.to_string());
        }
        Ok(())
    }

    fn is_generated(&self, ctx: &mut Ctx<'_>) -> Result<bool> {
        let (start, end) = self.next_period(ctx);
        if self.0.end_date.is_some_and(|limit| start > limit) {
            return Ok(true);
        }
        Ok(match self.latest(ctx)? {
            Some(Latest { from: Some(from), .. }) => from == start,
            Some(Latest {
                posting: Some(posting),
                ..
            }) => start <= posting && posting <= end,
            _ => false,
        })
    }

    fn can_generate(&self, ctx: &mut Ctx<'_>, posting: NaiveDate) -> Result<bool> {
        if self.0.cancelation_date.is_some() {
            return Ok(false);
        }
        if !self.0.generate_new_invoices_past_due_date && !self.outstanding(ctx)?.is_empty() {
            return Ok(false);
        }
        if posting < self.trigger_date(ctx) {
            return Ok(false);
        }
        // paling lambat satu siklus setelah periode berakhir, agar jeda panjang tidak menagih surut
        let (_, end) = self.next_period(ctx);
        let upper = self.cycles(ctx)?.first().map_or(end, |cycle| cycle.end(end));
        Ok(posting <= upper)
    }

    /// `get_items_from_plans`.
    fn items(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Value>> {
        let (start, end) = self.next_period(ctx);
        let prepaid = matches!(s(&self.0.generate_invoice_at), BEGINNING | DAYS_BEFORE);
        let factor = if setting(ctx, "prorate")? == 0 || prepaid {
            1.0
        } else {
            let elapsed = (ctx.now().date() - start).num_days() + 1;
            let days = (end - start).num_days() + 1;
            elapsed as f64 / days as f64
        };
        let mut items = Vec::new();
        for (plan, qty) in self.plan_names() {
            let row = row_of(ctx, "Subscription Plan", &plan)?;
            let party = s(&self.0.party).to_string();
            let rate = plan_rate(ctx, &row, &party, (start, end), factor)?;
            items.push(json!({
                "item_code": row.get("item"), "qty": crate::common::json(qty),
                "rate": crate::common::json(rate), "cost_center": row.get("cost_center"),
            }));
        }
        Ok(items)
    }

    /// Baris pajak dari template Sales/Purchase Taxes and Charges.
    fn taxes(&self, ctx: &mut Ctx<'_>) -> Result<(Option<String>, Vec<Value>)> {
        let (template, child) = if self.invoice_doctype() == "Sales Invoice" {
            (set(&self.0.sales_tax_template), "Sales Taxes and Charges")
        } else {
            (set(&self.0.purchase_tax_template), "Purchase Taxes and Charges")
        };
        let Some(template) = template.map(str::to_string) else {
            return Ok((None, Vec::new()));
        };
        let rows = template_taxes(ctx, child, &template)?;
        Ok((Some(template), rows))
    }

    /// `create_invoice`: invoice untuk periode berikutnya.
    pub fn create_invoice(
        &self,
        ctx: &mut Ctx<'_>,
        period: Option<(NaiveDate, NaiveDate)>,
        posting: Option<NaiveDate>,
    ) -> Result<String> {
        let mut company = s(&self.0.company).to_string();
        if company.is_empty() && ctx.registry.has("Global Defaults") {
            let value = single::get_value(ctx, "Global Defaults", "default_company")?;
            company = value.as_str().unwrap_or("").to_string();
        }
        if company.is_empty() {
            return throw(
                "Company is mandatory for generating an invoice. Please set a default company in Global Defaults.",
            );
        }
        let (start, end) = self.next_period(ctx);
        let posting = match s(&self.0.generate_invoice_at) {
            BEGINNING => start,
            DAYS_BEFORE => posting.unwrap_or(start),
            // periode yang dipotong pembatalan ditagih pada hari terakhirnya
            _ => period.map_or(end, |p| p.1).min(end),
        };
        let (from, to) = period.unwrap_or((start, end));
        let first = self.plan_names().into_iter().next().unwrap_or_default().0;
        let currency = text(&row_of(ctx, "Subscription Plan", &first)?, "currency").to_string();
        let (template, taxes) = self.taxes(ctx)?;
        let sales = self.invoice_doctype() == "Sales Invoice";
        let mut invoice = json!({
            "company": company, "set_posting_time": 1, "posting_date": posting.to_string(),
            "cost_center": self.0.cost_center, "currency": currency, "items": self.items(ctx)?,
            "subscription": self.0.base.name, "from_date": from.to_string(), "to_date": to.to_string(),
            "naming_series": if sales { "ACC-SINV-.YYYY.-" } else { "ACC-PINV-.YYYY.-" },
            "taxes_and_charges": template, "taxes": taxes,
        });
        invoice[if sales { "customer" } else { "supplier" }] = json!(self.0.party);
        if !sales {
            let supplier = row_of(ctx, "Supplier", s(&self.0.party))?;
            if !text(&supplier, "tax_withholding_category").is_empty()
                || !text(&supplier, "tax_withholding_group").is_empty()
            {
                invoice["apply_tds"] = json!(1);
            }
        }
        if self.0.days_until_due != 0 {
            let due = plus_days(posting, self.0.days_until_due).to_string();
            invoice["due_date"] = json!(due);
            invoice["payment_schedule"] = json!([{"due_date": due, "invoice_portion": 100}]);
        }
        let percentage = float(self.0.additional_discount_percentage);
        let amount = float(self.0.additional_discount_amount);
        if self.is_trialling(ctx) {
            invoice["additional_discount_percentage"] = json!(100);
        } else if percentage != 0.0 || amount != 0.0 {
            invoice["additional_discount_percentage"] = crate::common::json(percentage);
            invoice["discount_amount"] = crate::common::json(amount);
            invoice["apply_discount_on"] =
                json!(set(&self.0.apply_additional_discount).unwrap_or("Grand Total"));
        }
        // `invoice.flags.ignore_mandatory`: subscription tidak selalu punya price list dan sejenisnya
        let kept = ctx.flags.ignore_mandatory;
        ctx.flags.ignore_mandatory = true;
        let name = if sales {
            save_invoice::<SalesInvoice>(ctx, invoice, self.0.submit_invoice)
        } else {
            save_invoice::<PurchaseInvoice>(ctx, invoice, self.0.submit_invoice)
        };
        ctx.flags.ignore_mandatory = kept;
        name
    }

    /// `process`: tagih bila sudah waktunya, geser periode, dan perbarui status.
    pub fn process(&mut self, ctx: &mut Ctx<'_>, posting: Option<NaiveDate>) -> Result<()> {
        let today = ctx.now().date();
        let effective = posting.unwrap_or(today);
        if !self.is_generated(ctx)? && self.can_generate(ctx, effective)? {
            self.create_invoice(ctx, None, posting)?;
            let (_, end) = self.next_period(ctx);
            let next = plus_days(end, 1);
            if self.0.end_date.is_some_and(|limit| next > limit) {
                if self.0.cancel_at_period_end {
                    self.cancel_subscription(ctx)?;
                } else {
                    self.set_status(ctx, posting)?;
                }
                return document::save(ctx, self);
            }
            self.move_period(ctx, Some(next))?;
        } else if posting.is_some_and(|p| p > self.next_period(ctx).1) {
            let (_, end) = self.next_period(ctx);
            if !self.0.end_date.is_some_and(|limit| end >= limit) {
                self.move_period(ctx, None)?;
            }
        }
        if self.0.cancel_at_period_end
            && (effective >= self.next_period(ctx).1
                || self.0.end_date.is_some_and(|limit| effective >= limit))
        {
            self.cancel_subscription(ctx)?;
        }
        self.set_status(ctx, posting)?;
        document::save(ctx, self)
    }

    /// `cancel_subscription`.
    pub fn cancel_subscription(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if s(&self.0.status) == CANCELLED {
            return throw("subscription is already cancelled.");
        }
        let bill = s(&self.0.status) == "Active" && s(&self.0.generate_invoice_at) != BEGINNING;
        self.0.status = Some(CANCELLED.to_string());
        let today = ctx.now().date();
        self.0.cancelation_date = Some(today);
        let (start, _) = self.next_period(ctx);
        if bill && today >= start {
            self.create_invoice(ctx, Some((start, today)), None)?;
        }
        document::save(ctx, self)
    }

    /// `restart_subscription`.
    pub fn restart(&mut self, ctx: &mut Ctx<'_>, posting: Option<NaiveDate>) -> Result<()> {
        if s(&self.0.status) != CANCELLED {
            return throw("You cannot restart a Subscription that is not cancelled.");
        }
        self.0.status = Some("Active".to_string());
        self.0.cancelation_date = None;
        let from = posting.unwrap_or_else(|| ctx.now().date());
        self.move_period(ctx, Some(from))?;
        document::save(ctx, self)
    }

    /// `force_fetch_subscription_updates`: proses pada tanggal pemicu periode berjalan.
    pub fn force_fetch(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if ctx.now().date() < self.next_period(ctx).0 {
            return Ok(());
        }
        let on = self.trigger_date(ctx);
        self.process(ctx, Some(on))
    }

    fn check_dates(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let subscription = &self.0;
        match (subscription.trial_period_start, subscription.trial_period_end) {
            (Some(from), Some(to)) if to < from => {
                return throw("Trial Period End Date Cannot be before Trial Period Start Date");
            }
            (Some(_), None) => {
                return throw("Both Trial Period Start Date and Trial Period End Date must be set");
            }
            _ => {}
        }
        let start = subscription.start_date.unwrap_or_else(|| ctx.now().date());
        if subscription.trial_period_start.is_some_and(|trial| trial > start) {
            return throw("Trial Period Start date cannot be after Subscription Start Date");
        }
        let cycles = self.cycles(ctx)?;
        if cycles.len() > 1 {
            return throw("You can only have Plans with the same billing cycle in a Subscription");
        }
        if let (Some(cycle), Some(end)) = (cycles.first(), subscription.end_date) {
            let first = cycle.end(start);
            if end <= first {
                return throw(format!(
                    "Subscription End Date must be after {first} as per the subscription plan"
                ));
            }
        }
        if subscription.follow_calendar_months {
            if subscription.end_date.is_none() {
                return throw("Subscription End Date is mandatory to follow calendar months");
            }
            if cycles.first().is_none_or(|c| c.interval != "Month") {
                return throw(
                    "Billing Interval in Subscription Plan must be Month to follow calendar months",
                );
            }
        }
        Ok(())
    }

    /// `validate_party_billing_currency`.
    fn check_currency(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let party = s(&self.0.party);
        let party_type = s(&self.0.party_type);
        if party.is_empty() || !ctx.registry.has(party_type) {
            return Ok(());
        }
        let mut currency = text(&row_of(ctx, party_type, party)?, "default_currency").to_string();
        if currency.is_empty() {
            currency = text(&row_of(ctx, "Company", s(&self.0.company))?, "default_currency").to_string();
        }
        let mut wrong = Vec::new();
        for (plan, _) in self.plan_names() {
            let row = row_of(ctx, "Subscription Plan", &plan)?;
            if !row.is_empty() && text(&row, "currency") != currency {
                wrong.push(plan);
            }
        }
        if !wrong.is_empty() {
            return throw(format!(
                "Below Subscription Plans are of different currency to the party default billing currency/Company currency: {currency} {}",
                wrong.join(", ")
            ));
        }
        Ok(())
    }
}

impl Controller for Billing {
    fn before_insert(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let from = self.0.start_date;
        self.move_period(ctx, from)
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.check_dates(ctx)?;
        if set(&self.0.cost_center).is_none() {
            let company = row_of(ctx, "Company", s(&self.0.company))?;
            self.0.cost_center = Some(text(&company, "cost_center").to_string()).filter(|c| !c.is_empty());
        }
        if document::previous(ctx, &*self)?.is_none() {
            self.set_status(ctx, None)?;
        }
        self.check_currency(ctx)
    }

    /// Subscription yang mulai di masa lalu langsung ditagih sampai hari ini.
    fn after_insert(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let today = ctx.now().date();
        if self.0.start_date.is_some_and(|start| start > today) {
            return Ok(());
        }
        while self.trigger_date(ctx) <= today {
            let start = self.next_period(ctx).0;
            let on = self.trigger_date(ctx);
            self.process(ctx, Some(on))?;
            if s(&self.0.status) == CANCELLED
                || self.next_period(ctx).0 == start
                || !self.0.generate_new_invoices_past_due_date
            {
                break;
            }
        }
        Ok(())
    }
}

fn save_invoice<T: Controller>(ctx: &mut Ctx<'_>, invoice: Value, submit: bool) -> Result<String> {
    let mut doc: T = serde_json::from_value(invoice)?;
    document::insert(ctx, &mut doc)?;
    if submit {
        document::submit(ctx, &mut doc)?;
    }
    Ok(doc.base().name.clone())
}

/// Endpoint `subscription_plan.get_plan_rate` (ACC-09-060).
pub(crate) fn plan_rate_endpoint(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let arg = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let name = arg("plan");
    crate::common::require(ctx, "Subscription Plan", Perm::Read, &name)?;
    let plan = crate::common::row_of(ctx, "Subscription Plan", &name)?;
    let day = |key: &str| {
        let value = arg(key);
        NaiveDate::parse_from_str(value.get(..10).unwrap_or(&value), "%Y-%m-%d").ok()
    };
    let today = ctx.now().date();
    let period = (
        day("start_date").unwrap_or(today),
        day("end_date").unwrap_or(today),
    );
    let factor = match args.get("prorate_factor") {
        Some(_) => num(args, "prorate_factor"),
        None => 1.0,
    };
    let party = match arg("party") {
        p if p.is_empty() => arg("customer"),
        p => p,
    };
    Ok(crate::common::json(plan_rate(
        ctx, &plan, &party, period, factor,
    )?))
}

/// `get_plan_rate`.
fn plan_rate(
    ctx: &mut Ctx<'_>,
    plan: &Row,
    party: &str,
    (start, end): (NaiveDate, NaiveDate),
    factor: f64,
) -> Result<f64> {
    let cost = num(plan, "cost");
    Ok(match text(plan, "price_determination") {
        "Fixed Rate" => cost * factor,
        "Based On Price List" => {
            let filters = [
                ("item_code", Value::from(text(plan, "item"))),
                ("price_list", Value::from(text(plan, "price_list"))),
            ];
            let prices = if ctx.registry.has("Item Price") {
                ctx.store.find("Item Price", &filters)?
            } else {
                Vec::new()
            };
            let price = prices
                .iter()
                .find(|r| !party.is_empty() && text(r, "customer") == party)
                .or_else(|| {
                    prices
                        .iter()
                        .find(|r| text(r, "customer").is_empty() && text(r, "supplier").is_empty())
                });
            price.map_or(0.0, |r| num(r, "price_list_rate")) * factor
        }
        "Monthly Rate" => {
            let mut months =
                i64::from(end.year() - start.year()) * 12 + i64::from(end.month()) - i64::from(start.month());
            if plus_months(start, months) > end {
                months -= 1;
            }
            let mut total = cost * (months + 1) as f64;
            if setting(ctx, "prorate")? != 0 {
                let before = f64::from(start.day() - 1) / f64::from(last_day(start).day());
                let after = f64::from(last_day(end).day() - end.day()) / f64::from(last_day(end).day());
                total -= cost * (before + after);
            }
            total
        }
        _ => 0.0,
    })
}

/// `process_all`: kegagalan satu subscription tidak menghentikan yang lain.
pub fn process_all(ctx: &mut Ctx<'_>, only: Option<&str>, posting: Option<NaiveDate>) -> Result<Vec<String>> {
    let names: Vec<String> = ctx
        .store
        .find(Subscription::DOCTYPE, &[])?
        .iter()
        .filter(|r| text(r, "status") != CANCELLED)
        .map(|r| text(r, "name").to_string())
        .filter(|name| only.is_none_or(|only| only == name))
        .collect();
    let mut failed = Vec::new();
    for name in names {
        let done = ctx.transaction(|ctx| {
            let mut doc: Billing = document::get(ctx, &name)?;
            doc.process(ctx, posting)
        });
        if let Err(error) = done {
            failed.push(format!("{name}: {error}"));
        }
    }
    Ok(failed)
}

impl Controller for ProcessSubscription {
    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        process_all(ctx, set(&self.subscription), self.posting_date)?;
        Ok(())
    }
}

/// `create_subscription_process`: job `daily_maintenance`.
fn create_subscription_process(ctx: &mut Ctx<'_>) -> Result<()> {
    if !ctx.registry.has(Subscription::DOCTYPE) {
        return Ok(());
    }
    let mut process: ProcessSubscription =
        serde_json::from_value(json!({"posting_date": ctx.now().date().to_string()}))?;
    document::insert(ctx, &mut process)?;
    document::submit(ctx, &mut process)
}

/// Endpoint method dokumen Subscription (`name`).
fn doc_method(reg: &mut Registry, method: &str, run: Method) {
    reg.whitelist(
        &format!("erpnext.accounts.doctype.subscription.subscription.{method}"),
        run.methods(&["POST"]),
    );
}

fn load(ctx: &mut Ctx<'_>, args: &Row) -> Result<Billing> {
    let name = args.get("name").and_then(Value::as_str).unwrap_or("");
    require(ctx, Subscription::DOCTYPE, Perm::Write, name)?;
    document::get(ctx, name)
}

fn posting_arg(args: &Row) -> Option<NaiveDate> {
    let value = args.get("posting_date").and_then(Value::as_str)?;
    NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()
}

pub fn register(reg: &mut Registry) {
    doc_method(
        reg,
        "process",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            load(ctx, &args)?.process(ctx, posting_arg(&args))?;
            Ok(Value::Null)
        }),
    );
    doc_method(
        reg,
        "cancel_subscription",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            load(ctx, &args)?.cancel_subscription(ctx)?;
            Ok(Value::Null)
        }),
    );
    doc_method(
        reg,
        "restart_subscription",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            load(ctx, &args)?.restart(ctx, posting_arg(&args))?;
            Ok(Value::Null)
        }),
    );
    doc_method(
        reg,
        "force_fetch_subscription_updates",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            load(ctx, &args)?.force_fetch(ctx)?;
            Ok(Value::Null)
        }),
    );
    reg.whitelist(
        "erpnext.accounts.doctype.subscription.subscription.get_billing_heatmap",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let name = args.get("name").and_then(Value::as_str).unwrap_or("");
            require(ctx, Subscription::DOCTYPE, Perm::Read, name)?;
            let subscription: Billing = document::get(ctx, name)?;
            Ok(Value::from(subscription.billing_heatmap(ctx)?))
        }),
    );
    reg.scheduler_event(
        frappe_core::scheduler::Frequency::DailyMaintenance,
        "erpnext.accounts.doctype.process_subscription.process_subscription.create_subscription_process",
        create_subscription_process,
    );
}
