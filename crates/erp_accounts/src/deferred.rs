//! Pendapatan dan beban ditangguhkan: port `deferred_revenue.py`, `services/deferred_accounting.py`, Process
//! Deferred Accounting (ACC-05-022) dan job bulanannya (ACC-08-008).
//!
//! Beda dari Python: galat satu posting membatalkan seluruh proses (tanpa savepoint per baris dan tanpa surel),
//! dan retur belum ada sehingga tidak mengurangi nilai yang diakui.

use erp_accounts_core::GlEntry;
use erp_accounts_core::general_ledger::{Posting, PostingOptions, reverse_gl_entries_against};
use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::{Datelike, Days, Months, NaiveDate};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::scheduler::Frequency;
use frappe_core::store::Row;
use frappe_core::{Ctx, Registry, Result, single};

use crate::budget::make_gl_entries;
use crate::common::{Money, decimal, flag, float, json as number, row_of, s, set, text, throw};
use crate::{JournalEntry, ProcessDeferredAccounting};

const PROCESS: &str = "Process Deferred Accounting";

/// Field per sisi: (field aktif, field akun tangguhan, field akun laba rugi).
fn fields(doctype: &str) -> (&'static str, &'static str, &'static str) {
    if doctype == "Sales Invoice" {
        (
            "enable_deferred_revenue",
            "deferred_revenue_account",
            "income_account",
        )
    } else {
        (
            "enable_deferred_expense",
            "deferred_expense_account",
            "expense_account",
        )
    }
}

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

fn date(row: &Row, key: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text(row, key).get(..10)?, "%Y-%m-%d").ok()
}

fn next_day(date: NaiveDate) -> NaiveDate {
    date.checked_add_days(Days::new(1)).unwrap_or(date)
}

fn first_day(date: NaiveDate) -> NaiveDate {
    date.with_day(1).unwrap_or(date)
}

fn last_day(date: NaiveDate) -> NaiveDate {
    first_day(date)
        .checked_add_months(Months::new(1))
        .and_then(|d| d.checked_sub_days(Days::new(1)))
        .unwrap_or(date)
}

fn days_between(end: NaiveDate, start: NaiveDate) -> f64 {
    f64::from(i32::try_from((end - start).num_days()).unwrap_or(0))
}

/// Data satu baris invoice untuk `validate` (`DeferredAccountingService`).
pub(crate) struct ServiceRow<'a> {
    pub idx: usize,
    /// `doctype`, nama baris item.
    pub item: (&'a str, &'a str),
    pub enabled: bool,
    pub start: Option<NaiveDate>,
    pub end: Option<NaiveDate>,
    pub stop: Option<NaiveDate>,
}

/// Tanggal layanan wajib dan berurutan; akun tangguhan diisi dari Company bila kosong.
pub(crate) fn validate_row(
    ctx: &mut Ctx<'_>,
    row: &ServiceRow<'_>,
    posting: Option<NaiveDate>,
    (company, doctype): (&str, &str),
    account: &mut Option<String>,
) -> Result<()> {
    if !row.enabled {
        return Ok(());
    }
    let idx = row.idx;
    let (Some(start), Some(end)) = (row.start, row.end) else {
        return throw(format!(
            "Row #{idx}: Service Start and End Date is required for deferred accounting"
        ));
    };
    if start > end {
        return throw(format!(
            "Row #{idx}: Service Start Date cannot be greater than Service End Date"
        ));
    }
    if posting.unwrap_or_else(|| ctx.now().date()) > end {
        return throw(format!(
            "Row #{idx}: Service End Date cannot be before Invoice Posting Date"
        ));
    }
    if let Some(stop) = row.stop {
        if stop < start {
            return throw("Service Stop Date cannot be before Service Start Date");
        }
        if stop > end {
            return throw("Service Stop Date cannot be after Service End Date");
        }
        let (parent, name) = row.item;
        if !name.is_empty() {
            let stored = row_of(ctx, &format!("{parent} Item"), name)?;
            if date(&stored, "service_stop_date").is_some_and(|old| old != stop) {
                return throw(format!("Cannot change Service Stop Date for item in row {idx}"));
            }
        }
    }
    if set(account).is_none() {
        let field = if doctype == "Sales Invoice" {
            "default_deferred_revenue_account"
        } else {
            "default_deferred_expense_account"
        };
        let found = text(&row_of(ctx, "Company", company)?, field).to_string();
        if found.is_empty() {
            return throw(format!(
                "Row #{idx}: Please update deferred revenue/expense account in item row or default account in company master"
            ));
        }
        *account = Some(found);
    }
    Ok(())
}

/// Satu invoice dan konteks bookingnya.
struct Booking<'a> {
    doctype: &'a str,
    head: Row,
    process: &'a str,
    posting: NaiveDate,
}

/// Entri yang sudah dibukukan untuk satu baris: (tanggal terakhir, jumlah company, jumlah mata uang akun).
fn booked(ctx: &mut Ctx<'_>, booking: &Booking<'_>, item: &Row) -> Result<(Option<NaiveDate>, f64, f64)> {
    let doctype = booking.doctype;
    let account = text(item, fields(doctype).1).to_string();
    let side = if doctype == "Sales Invoice" {
        "debit"
    } else {
        "credit"
    };
    let in_account = format!("{side}_in_account_currency");
    let name = text(&booking.head, "name").to_string();
    let same_currency = text(&booking.head, "currency")
        == text(
            &row_of(ctx, "Company", text(&booking.head, "company"))?,
            "default_currency",
        );
    let mut entries: Vec<(Row, NaiveDate, String)> = Vec::new();
    let filters = [
        ("voucher_type", Value::from(doctype)),
        ("voucher_no", Value::from(name.as_str())),
        ("voucher_detail_no", Value::from(text(item, "name"))),
        ("account", Value::from(account.as_str())),
        ("is_cancelled", Value::from(0)),
    ];
    for row in ctx.store.find("GL Entry", &filters)? {
        let process = if text(&row, "against_voucher_type") == PROCESS {
            text(&row, "against_voucher").to_string()
        } else {
            String::new()
        };
        if let Some(posted) = date(&row, "posting_date") {
            entries.push((row, posted, process));
        }
    }
    if ctx.registry.has("Journal Entry Account") {
        let filters = [
            ("reference_type", Value::from(doctype)),
            ("reference_name", Value::from(name.as_str())),
            ("reference_detail_no", Value::from(text(item, "name"))),
            ("account", Value::from(account.as_str())),
        ];
        for row in ctx.store.find("Journal Entry Account", &filters)? {
            let journal = row_of(ctx, "Journal Entry", text(&row, "parent"))?;
            if num(&journal, "docstatus") >= 2.0 {
                continue;
            }
            let process = text(&journal, "process_deferred_accounting").to_string();
            if let Some(posted) = date(&journal, "posting_date") {
                entries.push((row, posted, process));
            }
        }
    }
    let (mut upto, mut base, mut own) = (None, 0.0, 0.0);
    for (row, posted, process) in entries {
        // entri periode beku diposting sesudahnya, jadi dipakai akhir periode prosesnya bila lebih awal
        let end = if process.is_empty() {
            None
        } else {
            date(&row_of(ctx, PROCESS, &process)?, "end_date")
        };
        upto = upto.max(Some(end.map_or(posted, |e| e.min(posted))));
        base += num(&row, side);
        own += num(&row, if same_currency { side } else { &in_account });
    }
    Ok((upto, base, own))
}

/// `get_booking_dates`: (mulai, akhir, apakah booking terakhir).
fn booking_dates(
    item: &Row,
    posting: NaiveDate,
    start: Option<NaiveDate>,
) -> Option<(NaiveDate, NaiveDate, bool)> {
    let start = start?;
    let service_end = date(item, "service_end_date")?;
    let mut end = last_day(start);
    let mut last = false;
    if end >= service_end {
        (end, last) = (service_end, true);
    } else if let Some(stop) = date(item, "service_stop_date").filter(|stop| end >= *stop) {
        (end, last) = (stop.max(start), true);
    }
    if end > posting {
        (end, last) = (posting, false);
    }
    (start <= end).then_some((start, end, last))
}

/// Jumlah yang dibukukan pada satu periode: (mata uang akun, mata uang company).
fn period_amount(
    ctx: &Ctx<'_>,
    item: &Row,
    (start, end, last): (NaiveDate, NaiveDate, bool),
    (booked_base, booked_own): (f64, f64),
    (same_currency, by_months): (bool, bool),
) -> (f64, f64) {
    let money = Money::of(ctx);
    let (net, base_net) = (num(item, "net_amount"), num(item, "base_net_amount"));
    let (Some(first), Some(until)) = (date(item, "service_start_date"), date(item, "service_end_date"))
    else {
        return (0.0, 0.0);
    };
    let (amount, base) = if last {
        let base = money.flt(base_net - booked_base);
        (money.flt(net - booked_own), base)
    } else if by_months {
        let months = f64::from((until.year() - first.year()) * 12) + f64::from(until.month())
            - f64::from(first.month())
            + 1.0;
        let prorate = days_between(until, first) / days_between(last_day(until), first_day(first));
        let actual = frappe_core::float::rounded(months * prorate, 1, money.rounding);
        let mut base = money.flt(base_net / actual).min(base_net);
        let mut amount = money.flt(net / actual).min(net);
        if first_day(start) != start || last_day(end) != end {
            let part = (days_between(end, start) + 1.0) / f64::from(last_day(start).day());
            base = money.flt(part * base);
            amount = money.flt(part * amount);
        }
        // batasi setelah bagian bulan, agar proses di tengah bulan terakhir tetap membukukan harinya
        if base + booked_base > base_net {
            base = base_net - booked_base;
        }
        if amount + booked_own > net {
            amount = net - booked_own;
        }
        (amount, base)
    } else {
        let days = days_between(until, first) + 1.0;
        let booking = days_between(end, start) + 1.0;
        (
            money.flt(net * booking / days),
            money.flt(base_net * booking / days),
        )
    };
    if same_currency {
        (base, base)
    } else {
        (amount, base)
    }
}

/// Akun (kredit, debit) untuk satu baris.
fn accounts(doctype: &str, item: &Row) -> (String, String) {
    let (_, deferred, profit) = fields(doctype);
    let (deferred, profit) = (text(item, deferred).to_string(), text(item, profit).to_string());
    if doctype == "Sales Invoice" {
        (profit, deferred)
    } else {
        (deferred, profit)
    }
}

/// `get_deferred_booking_accounts`: akun yang sah untuk baris Journal Entry.
pub(crate) fn booking_account(ctx: &mut Ctx<'_>, doctype: &str, detail: &str, debit: bool) -> Result<String> {
    let item = row_of(ctx, &format!("{doctype} Item"), detail)?;
    let (credit_account, debit_account) = accounts(doctype, &item);
    Ok(if debit { debit_account } else { credit_account })
}

fn post(
    ctx: &mut Ctx<'_>,
    booking: &Booking<'_>,
    item: &Row,
    (amount, base): (f64, f64),
    posting: NaiveDate,
) -> Result<()> {
    let doctype = booking.doctype;
    let (credit_account, debit_account) = accounts(doctype, item);
    let account_currency = text(
        &row_of(ctx, "Account", text(item, fields(doctype).2))?,
        "account_currency",
    )
    .to_string();
    let optional = |value: &str| Some(value.to_string()).filter(|v| !v.is_empty());
    let project = if doctype == "Sales Invoice" {
        text(&booking.head, "project")
    } else {
        text(item, "project")
    };
    let settings = |ctx: &mut Ctx<'_>, field: &str| -> Result<bool> {
        Ok(frappe_core::num::cint(&single::get_value(ctx, "Accounts Settings", field)?, 0) != 0)
    };
    if settings(ctx, "book_deferred_entries_via_journal_entry")? {
        let line = |account: &str, side: &str| {
            let mut line = json!({"account": account, "account_currency": account_currency,
                "reference_type": doctype, "reference_name": text(&booking.head, "name"),
                "reference_detail_no": text(item, "name"), "cost_center": text(item, "cost_center"),
                "project": optional(project)});
            line[side] = number(base);
            line[format!("{side}_in_account_currency").as_str()] = number(amount);
            line
        };
        let kind = if doctype == "Sales Invoice" {
            "Deferred Revenue"
        } else {
            "Deferred Expense"
        };
        let mut entry: JournalEntry = serde_json::from_value(json!({
            "naming_series": "ACC-JV-.YYYY.-", "voucher_type": kind, "company": text(&booking.head, "company"),
            "posting_date": posting, "process_deferred_accounting": optional(booking.process),
            "accounts": [line(&credit_account, "credit"), line(&debit_account, "debit")],
        }))?;
        document::insert(ctx, &mut entry)?;
        if settings(ctx, "submit_journal_entries")? {
            document::submit(ctx, &mut entry)?;
        }
        return Ok(());
    }
    let against = text(
        &booking.head,
        if doctype == "Sales Invoice" {
            "customer"
        } else {
            "supplier"
        },
    );
    let line = |account: &str| GlEntry {
        account: optional(account),
        against: optional(against),
        account_currency: optional(&account_currency),
        cost_center: optional(text(item, "cost_center")),
        project: optional(project),
        voucher_detail_no: optional(text(item, "name")),
        company: optional(text(&booking.head, "company")),
        posting_date: Some(posting),
        voucher_type: Some(doctype.to_string()),
        voucher_no: optional(text(&booking.head, "name")),
        against_voucher_type: Some(PROCESS.to_string()),
        against_voucher: optional(booking.process),
        ..GlEntry::default()
    };
    let mut credit = line(&credit_account);
    credit.credit = decimal(base);
    credit.credit_in_account_currency = decimal(amount);
    let mut debit = line(&debit_account);
    debit.debit = decimal(base);
    debit.debit_in_account_currency = decimal(amount);
    let gl_map: Vec<Posting> = vec![credit.into(), debit.into()];
    make_gl_entries(ctx, gl_map, PostingOptions::default())
}

/// `book_deferred_income_or_expense`: semua periode sampai `booking.posting` untuk tiap baris invoice.
fn book_invoice(ctx: &mut Ctx<'_>, booking: &Booking<'_>) -> Result<()> {
    let doctype = booking.doctype;
    let company = row_of(ctx, "Company", text(&booking.head, "company"))?;
    let same_currency = text(&booking.head, "currency") == text(&company, "default_currency");
    let frozen = date(&company, "accounts_frozen_till_date");
    let by_months = single::get_value(ctx, "Accounts Settings", "book_deferred_entries_based_on")?.as_str()
        == Some("Months");
    let filters = [("parent", Value::from(text(&booking.head, "name")))];
    let mut items = ctx.store.find(&format!("{doctype} Item"), &filters)?;
    items.sort_by_key(|r| r.get("idx").map_or(0, |v| frappe_core::num::cint(v, 0)));
    for item in items.iter().filter(|i| flag(i, fields(doctype).0)) {
        let mut previous: Option<NaiveDate> = None;
        loop {
            let (upto, base, own) = booked(ctx, booking, item)?;
            let start = match previous {
                Some(day) => Some(next_day(day)),
                None => upto.map(next_day).or_else(|| date(item, "service_start_date")),
            };
            let Some(period) = booking_dates(item, booking.posting, start) else {
                break;
            };
            let (end, last) = (period.1, period.2);
            let (amount, base_amount) =
                period_amount(ctx, item, period, (base, own), (same_currency, by_months));
            // periode yang jumlahnya nol tidak diposting; lanjut ke periode berikutnya
            if amount == 0.0 || Money::of(ctx).flt(base_amount) == 0.0 {
                previous = Some(end);
            } else {
                let mut posting = end;
                previous = None;
                if let Some(frozen) = frozen.filter(|f| end <= *f) {
                    posting = last_day(next_day(frozen));
                    previous = Some(end);
                }
                post(ctx, booking, item, (amount, base_amount), posting)?;
            }
            if end >= booking.posting || last {
                break;
            }
        }
    }
    Ok(())
}

/// Invoice yang punya baris tangguhan untuk dibukukan pada rentang ini.
fn candidates(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    (start, end): (NaiveDate, NaiveDate),
    (company, account): (&str, &str),
) -> Result<Vec<Row>> {
    let (enable, deferred, _) = fields(doctype);
    let filters = [(enable, Value::from(1)), ("docstatus", Value::from(1))];
    let mut out: Vec<Row> = Vec::new();
    for item in ctx.store.find(&format!("{doctype} Item"), &filters)? {
        let parent = text(&item, "parent").to_string();
        let (Some(first), Some(until)) = (date(&item, "service_start_date"), date(&item, "service_end_date"))
        else {
            continue;
        };
        if first > end
            || num(&item, "amount") <= 0.0
            || (!account.is_empty() && text(&item, deferred) != account)
            || out.iter().any(|r| text(r, "name") == parent)
        {
            continue;
        }
        let head = row_of(ctx, doctype, &parent)?;
        if !company.is_empty() && text(&head, "company") != company {
            continue;
        }
        if until < start {
            // layanan yang sudah lewat tetap diambil bila belum ada bookingnya
            let booking = Booking {
                doctype,
                head: head.clone(),
                process: "",
                posting: end,
            };
            if booked(ctx, &booking, &item)?.0.is_some() {
                continue;
            }
        }
        out.push(head);
    }
    Ok(out)
}

impl Controller for ProcessDeferredAccounting {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &["GL Entry"]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.end_date < self.start_date {
            return throw("End date cannot be before start date");
        }
        if let Some(account) = set(&self.account) {
            if text(&row_of(ctx, "Account", account)?, "company") != s(&self.company) {
                return throw(format!(
                    "Account {account} does not belong to Company {}",
                    s(&self.company)
                ));
            }
        }
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let doctype = if s(&self.r#type) == "Income" {
            "Sales Invoice"
        } else {
            "Purchase Invoice"
        };
        let (Some(start), Some(end)) = (self.start_date, self.end_date) else {
            return throw("Start Date and End Date are required");
        };
        let scope = (s(&self.company), s(&self.account));
        for head in candidates(ctx, doctype, (start, end), scope)? {
            let booking = Booking {
                doctype,
                head,
                process: &self.base.name,
                posting: end,
            };
            book_invoice(ctx, &booking)?;
        }
        Ok(())
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        reverse_gl_entries_against(ctx, Self::DOCTYPE, &self.base.name, PostingOptions::default())
    }
}

/// `process_deferred_accounting`: job bulanan, satu proses per company dan jenis.
pub fn process_deferred_accounting(ctx: &mut Ctx<'_>) -> Result<()> {
    if !ctx.registry.has(PROCESS) || !ctx.registry.has("Accounts Settings") {
        return Ok(());
    }
    let enabled = single::get_value(
        ctx,
        "Accounts Settings",
        "automatically_process_deferred_accounting_entry",
    )?;
    if frappe_core::num::cint(&enabled, 0) == 0 {
        return Ok(());
    }
    let today = ctx.now().date();
    let start = today.checked_sub_months(Months::new(1)).unwrap_or(today);
    let end = today.checked_sub_days(Days::new(1)).unwrap_or(today);
    for company in ctx.store.find("Company", &[])? {
        for kind in ["Income", "Expense"] {
            let mut doc: ProcessDeferredAccounting = serde_json::from_value(json!({
                "company": text(&company, "name"), "posting_date": today, "start_date": start,
                "end_date": end, "type": kind,
            }))?;
            document::insert(ctx, &mut doc)?;
            document::submit(ctx, &mut doc)?;
        }
    }
    Ok(())
}

/// `voucher_type` Journal Entry hasil booking tangguhan.
pub(crate) fn is_deferred_voucher(voucher_type: &str) -> bool {
    matches!(voucher_type, "Deferred Revenue" | "Deferred Expense")
}

pub fn register(reg: &mut Registry) {
    reg.scheduler_event(
        Frequency::MonthlyLong,
        "erpnext.accounts.deferred_revenue.process_deferred_accounting",
        process_deferred_accounting,
    );
}
