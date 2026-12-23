//! Period Closing Voucher (ACC-05-021) dan Account Closing Balance (ACC-05-001). Port
//! `period_closing_voucher.py` (jalur `use_legacy_controller_for_pcv`: posting langsung saat submit) dan
//! `account_closing_balance.py`.
//!
//! Submit: saldo akun Laba Rugi periode itu dibalik per kombinasi dimensi (cost center, finance book, project, dan
//! Accounting Dimension) dan selisihnya diposting ke akun penutup; lalu saldo penutupan semua akun ditulis ke
//! Account Closing Balance (ditambah saldo PCV sebelumnya). Cancel membalik GL dan menghapus saldo penutupan.
//!
//! Beda dengan Python: jalur mapreduce (job latar) tidak ada; hasilnya sama dengan jalur legacy yang dijalankan
//! sinkron. Belum: validasi saldo stok terhadap Stock Closing Entry (PCV untuk company dengan perpetual inventory
//! yang punya Stock Ledger Entry ditolak "not supported yet"), dan Process Period Closing Voucher.

use erp_accounts_core::general_ledger::validate_accounting_period_on_doc_save;
use std::collections::HashMap;

use erp_accounts_core::AccountClosingBalance;
use erp_accounts_core::general_ledger::{
    Posting, PostingOptions, check_freezing_date, dimension_fields, make_gl_entries, reverse_gl_entries,
    validate_frozen_account,
};
use erp_accounts_core::{Account, GlEntry};
use frappe_core::document::{self, Controller};
use frappe_core::meta::chrono::{Duration, NaiveDate};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{Map, Value};
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::num::{cint, flt};
use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Result};

use crate::PeriodClosingVoucher;
use crate::common::{exchange_rate, row_of, s, text, throw};

const PCV: &str = "Period Closing Voucher";

/// Dimensi bawaan sebelum Accounting Dimension (`get_accounting_dimension_fields`).
const DEFAULT_DIMENSIONS: [&str; 3] = ["cost_center", "finance_book", "project"];

fn date_of(row: &Row, key: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text(row, key), "%Y-%m-%d").ok()
}

fn fmt(date: NaiveDate) -> String {
    date.format("%d-%m-%Y").to_string()
}

fn num(row: &Row, key: &str) -> Decimal {
    flt(row.get(key).unwrap_or(&Value::Null))
}

/// Saldo satu akun pada satu kombinasi dimensi.
#[derive(Debug, Clone, Default)]
struct Balance {
    debit: Decimal,
    credit: Decimal,
    debit_in_account_currency: Decimal,
    credit_in_account_currency: Decimal,
    account_currency: Option<String>,
}

impl Balance {
    /// `has_balance`.
    fn has_balance(&self) -> bool {
        !(self.debit - self.credit).is_zero()
            || !(self.debit_in_account_currency - self.credit_in_account_currency).is_zero()
    }
}

/// Saldo per kombinasi dimensi, urut seperti dict Python (urutan pertama muncul).
#[derive(Debug, Default)]
struct DimensionBalances {
    key: Vec<Option<String>>,
    accounts: Vec<(String, Balance)>,
    /// `balances.balance_in_company_currency`.
    total: Decimal,
}

/// Baris saldo (GL Entry atau Account Closing Balance) sebelum ditulis.
#[derive(Debug, Clone, Default)]
struct Line {
    account: String,
    account_currency: Option<String>,
    debit: Decimal,
    credit: Decimal,
    debit_in_account_currency: Decimal,
    credit_in_account_currency: Decimal,
    is_period_closing_voucher_entry: bool,
    dimensions: Vec<Option<String>>,
}

impl PeriodClosingVoucher {
    fn dimensions(ctx: &mut Ctx<'_>) -> Result<Vec<String>> {
        let mut fields: Vec<String> = DEFAULT_DIMENSIONS.iter().map(|d| d.to_string()).collect();
        fields.extend(dimension_fields(ctx)?);
        Ok(fields)
    }

    fn closings(&self, ctx: &mut Ctx<'_>, extra: Vec<Filter>, order_by: &str) -> Result<Vec<Row>> {
        let mut filters = vec![
            Filter::eq("company", s(&self.company)),
            Filter::eq("docstatus", 1),
        ];
        filters.extend(extra);
        query::get_all(
            ctx,
            PCV,
            &ListQuery::filtered(filters)
                .fields(&["name", "period_end_date", "gle_processing_status"])
                .order_by(order_by),
        )
    }

    /// `validate_start_and_end_date`.
    fn validate_dates(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let fiscal_year = row_of(ctx, "Fiscal Year", s(&self.fiscal_year))?;
        let (fy_start, fy_end) = (
            date_of(&fiscal_year, "year_start_date"),
            date_of(&fiscal_year, "year_end_date"),
        );
        let previous = self.closings(
            ctx,
            vec![Filter::eq("fiscal_year", s(&self.fiscal_year))],
            "period_end_date desc",
        )?;
        let valid_start = match previous.first().and_then(|r| date_of(r, "period_end_date")) {
            Some(end) => Some(end + Duration::days(1)),
            None => fy_start,
        };
        if self.period_start_date != valid_start {
            return throw(format!(
                "Period Start Date must be {}",
                valid_start.map(fmt).unwrap_or_default()
            ));
        }
        if let (Some(start), Some(end)) = (self.period_start_date, self.period_end_date) {
            if start > end {
                return throw("Period Start Date cannot be greater than Period End Date");
            }
            if fy_end.is_some_and(|fy_end| end > fy_end) {
                return throw("Period End Date cannot be greater than Fiscal Year End Date");
            }
        }
        Ok(())
    }

    /// `check_if_previous_period_closed`.
    fn check_previous_closed(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(start) = self.period_start_date else {
            return Ok(());
        };
        let last = self
            .closings(
                ctx,
                vec![Filter::new("period_end_date", "<", start.to_string())],
                "period_end_date desc",
            )?
            .into_iter()
            .next();
        if let Some(last) = &last {
            let status = text(last, "gle_processing_status");
            if status != "Completed" {
                return throw(format!(
                    "Period Closing Voucher {} has GL Entry Processing Status {status}. Complete or cancel it before closing the next period.",
                    text(last, "name")
                ));
            }
        }
        let last_closed = last.as_ref().and_then(|r| date_of(r, "period_end_date"));
        if last_closed.is_some_and(|d| d + Duration::days(1) == start) {
            return Ok(());
        }
        let date = match last_closed {
            Some(last) => Filter::new(
                "posting_date",
                "between",
                vec![
                    (last + Duration::days(1)).to_string(),
                    (start - Duration::days(1)).to_string(),
                ],
            ),
            None => Filter::new("posting_date", "<", start.to_string()),
        };
        let filters = vec![
            Filter::eq("company", s(&self.company)),
            date,
            Filter::eq("is_cancelled", 0),
            Filter::eq("is_opening", "No"),
            Filter::new("voucher_type", "!=", PCV),
        ];
        let first = query::get_all(
            ctx,
            GlEntry::DOCTYPE,
            &ListQuery::filtered(filters)
                .fields(&["posting_date"])
                .order_by("posting_date asc")
                .limit(1),
        )?;
        if let Some(first) = first.first().and_then(|r| date_of(r, "posting_date")) {
            let open_from = last_closed.map_or(first, |d| d + Duration::days(1));
            return throw(format!(
                "Previous period is not closed. Close the period from <strong>{}</strong> first.",
                fmt(open_from)
            ));
        }
        Ok(())
    }

    /// `block_if_future_closing_voucher_exists`.
    fn block_future(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(end) = self.period_end_date else {
            return Ok(());
        };
        let future = self.closings(
            ctx,
            vec![Filter::new("period_end_date", ">", end.to_string())],
            "period_end_date asc",
        )?;
        if let Some(future) = future.first() {
            let action = if self.base.docstatus == DocStatus::Cancelled {
                "cancel"
            } else {
                "create"
            };
            return throw(format!(
                "You cannot {action} this document because another Period Closing Entry {} exists after {end}",
                text(future, "name")
            ));
        }
        Ok(())
    }

    /// `check_closing_account` dan `check_closing_account_currency`.
    fn check_closing_account(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let head = s(&self.closing_account_head).to_string();
        let account = row_of(ctx, Account::DOCTYPE, &head)?;
        if !matches!(text(&account, "root_type"), "Liability" | "Equity") {
            return throw(format!(
                "Closing Account {head} must be of type Liability / Equity"
            ));
        }
        if text(&account, "company") != s(&self.company) {
            return throw(format!(
                "Closing Account {head} does not belong to Company {}",
                s(&self.company)
            ));
        }
        let flag = |k: &str| account.get(k).is_some_and(|v| cint(v, 0) != 0);
        if flag("is_group") {
            return throw(format!("Closing Account {head} cannot be a group account"));
        }
        if flag("disabled") {
            return throw(format!("Closing Account {head} is disabled"));
        }
        validate_frozen_account(ctx, s(&self.company), &head, false)?;
        let company = row_of(ctx, "Company", s(&self.company))?;
        let currency = text(&company, "default_currency");
        if text(&account, "account_currency") != currency {
            return throw(format!("Currency of the Closing Account must be {currency}"));
        }
        Ok(())
    }

    /// `has_stock_transactions`: perpetual inventory dengan Stock Ledger Entry sampai akhir periode.
    fn has_stock_transactions(&self, ctx: &mut Ctx<'_>) -> Result<bool> {
        let company = row_of(ctx, "Company", s(&self.company))?;
        if !company
            .get("enable_perpetual_inventory")
            .is_some_and(|v| cint(v, 0) != 0)
            || !ctx.registry.has("Stock Ledger Entry")
        {
            return Ok(false);
        }
        let end = self.period_end_date.map(|d| d.to_string()).unwrap_or_default();
        let filters = [
            Filter::eq("company", s(&self.company)),
            Filter::eq("is_cancelled", 0),
            Filter::new("posting_date", "<=", end),
        ];
        Ok(query::exists(ctx, "Stock Ledger Entry", &filters)?.is_some())
    }

    /// Akun per `report_type` (`Balance Sheet`/`Profit and Loss`).
    fn accounts_of(ctx: &mut Ctx<'_>, company: &str) -> Result<HashMap<String, String>> {
        Ok(ctx
            .store
            .find(Account::DOCTYPE, &[("company", Value::from(company))])?
            .iter()
            .map(|a| (text(a, "name").to_string(), text(a, "report_type").to_string()))
            .collect())
    }

    /// `get_account_balances_based_on_dimensions(report_type)`.
    fn balances(
        &self,
        ctx: &mut Ctx<'_>,
        dimensions: &[String],
        report_type: &str,
    ) -> Result<Vec<DimensionBalances>> {
        let accounts = Self::accounts_of(ctx, s(&self.company))?;
        let rows = ctx.store.find(
            GlEntry::DOCTYPE,
            &[
                ("company", Value::from(s(&self.company))),
                ("is_cancelled", Value::from(0)),
            ],
        )?;
        let in_period = |r: &Row| {
            let date = date_of(r, "posting_date");
            text(r, "is_opening") == "No"
                && date >= self.period_start_date
                && date <= self.period_end_date
                && date.is_some()
        };
        let base = |r: &Row| {
            text(r, "voucher_type") != PCV
                && accounts.get(text(r, "account")).map(String::as_str) == Some(report_type)
        };
        let mut out: Vec<DimensionBalances> = Vec::new();
        let mut add = |r: &Row| {
            let key: Vec<Option<String>> = dimensions
                .iter()
                .map(|d| r.get(d).and_then(Value::as_str).map(str::to_string))
                .collect();
            let i = match out.iter().position(|d| d.key == key) {
                Some(i) => i,
                None => {
                    out.push(DimensionBalances {
                        key,
                        ..DimensionBalances::default()
                    });
                    out.len() - 1
                }
            };
            let group = &mut out[i];
            let account = text(r, "account").to_string();
            let j = match group.accounts.iter().position(|(a, _)| *a == account) {
                Some(j) => j,
                None => {
                    let balance = Balance {
                        account_currency: r
                            .get("account_currency")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        ..Balance::default()
                    };
                    group.accounts.push((account, balance));
                    group.accounts.len() - 1
                }
            };
            let balance = &mut group.accounts[j].1;
            balance.debit_in_account_currency += num(r, "debit_in_account_currency");
            balance.credit_in_account_currency += num(r, "credit_in_account_currency");
            balance.debit += num(r, "debit");
            balance.credit += num(r, "credit");
            group.total += num(r, "debit") - num(r, "credit");
        };
        for r in rows.iter().filter(|r| base(r) && in_period(r)) {
            add(r);
        }
        if report_type == "Balance Sheet" && self.is_first_closing(ctx)? {
            for r in rows.iter().filter(|r| base(r) && text(r, "is_opening") == "Yes") {
                add(r);
            }
        }
        Ok(out)
    }

    /// `is_first_period_closing_voucher`.
    fn is_first_closing(&self, ctx: &mut Ctx<'_>) -> Result<bool> {
        let first = self.closings(ctx, Vec::new(), "period_end_date asc")?;
        Ok(first.first().is_none_or(|r| text(r, "name") == self.base.name))
    }

    fn gl_line(&self, line: &Line, dimensions: &[String]) -> GlEntry {
        let mut entry = GlEntry {
            company: self.company.clone(),
            posting_date: self.period_end_date,
            account: Some(line.account.clone()),
            account_currency: line.account_currency.clone(),
            debit: line.debit,
            credit: line.credit,
            debit_in_account_currency: line.debit_in_account_currency,
            credit_in_account_currency: line.credit_in_account_currency,
            voucher_type: Some(PCV.into()),
            voucher_no: Some(self.base.name.clone()),
            fiscal_year: self.fiscal_year.clone(),
            remarks: self.remarks.clone(),
            is_opening: Some("No".into()),
            ..GlEntry::default()
        };
        for (field, value) in dimensions.iter().zip(&line.dimensions) {
            let value = value.clone();
            match field.as_str() {
                "cost_center" => entry.cost_center = value,
                "finance_book" => entry.finance_book = value,
                "project" => entry.project = value,
                other => {
                    entry
                        .extra
                        .insert(other.to_string(), value.map_or(Value::Null, Value::from));
                }
            }
        }
        entry
    }

    /// `get_pcv_gl_entries`: (baris pembalik akun Laba Rugi, baris akun penutup).
    fn pcv_lines(&self, ctx: &mut Ctx<'_>, dimensions: &[String]) -> Result<(Vec<Line>, Vec<Line>)> {
        let mut reverse = Vec::new();
        let mut closing = Vec::new();
        let head = s(&self.closing_account_head).to_string();
        let head_currency = text(&row_of(ctx, Account::DOCTYPE, &head)?, "account_currency").to_string();
        for group in self.balances(ctx, dimensions, "Profit and Loss")? {
            let lines: Vec<Line> = group
                .accounts
                .iter()
                .filter(|(_, b)| b.has_balance())
                .map(|(account, b)| {
                    let in_account = b.debit_in_account_currency - b.credit_in_account_currency;
                    let in_company = b.debit - b.credit;
                    let neg = |v: Decimal| if v < Decimal::ZERO { v.abs() } else { Decimal::ZERO };
                    let pos = |v: Decimal| if v > Decimal::ZERO { v.abs() } else { Decimal::ZERO };
                    Line {
                        account: account.clone(),
                        account_currency: b.account_currency.clone(),
                        debit_in_account_currency: neg(in_account),
                        debit: neg(in_company),
                        credit_in_account_currency: pos(in_account),
                        credit: pos(in_company),
                        is_period_closing_voucher_entry: true,
                        dimensions: group.key.clone(),
                    }
                })
                .collect();
            if lines.is_empty() {
                continue;
            }
            reverse.extend(lines);
            let total = group.total;
            let debit = if total > Decimal::ZERO {
                total
            } else {
                Decimal::ZERO
            };
            let credit = if total < Decimal::ZERO {
                total.abs()
            } else {
                Decimal::ZERO
            };
            closing.push(Line {
                account: head.clone(),
                account_currency: Some(head_currency.clone()),
                debit,
                credit,
                debit_in_account_currency: debit,
                credit_in_account_currency: credit,
                is_period_closing_voucher_entry: true,
                dimensions: group.key.clone(),
            });
        }
        Ok((reverse, closing))
    }

    /// `post_closing_entries`.
    fn post_closing_entries(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let dimensions = Self::dimensions(ctx)?;
        let (reverse, closing) = self.pcv_lines(ctx, &dimensions)?;
        let gl_map: Vec<Posting> = reverse
            .iter()
            .chain(&closing)
            .map(|l| Posting::from(self.gl_line(l, &dimensions)))
            .collect();
        if !gl_map.is_empty() {
            let options = PostingOptions {
                merge_entries: false,
                ..PostingOptions::default()
            };
            make_gl_entries(ctx, gl_map, options)?;
        }
        // get_account_closing_balances
        let mut entries: Vec<Line> = reverse.clone();
        for line in &reverse {
            entries.push(Line {
                debit: line.credit,
                credit: line.debit,
                debit_in_account_currency: line.credit_in_account_currency,
                credit_in_account_currency: line.debit_in_account_currency,
                is_period_closing_voucher_entry: false,
                ..line.clone()
            });
        }
        for group in self.balances(ctx, &dimensions, "Balance Sheet")? {
            for (account, b) in group.accounts.iter().filter(|(_, b)| b.has_balance()) {
                entries.push(Line {
                    account: account.clone(),
                    account_currency: b.account_currency.clone(),
                    debit: b.debit,
                    credit: b.credit,
                    debit_in_account_currency: b.debit_in_account_currency,
                    credit_in_account_currency: b.credit_in_account_currency,
                    is_period_closing_voucher_entry: false,
                    dimensions: group.key.clone(),
                });
            }
        }
        entries.extend(closing);
        make_closing_entries(ctx, self, entries, &dimensions)?;
        self.set_status(ctx, "Completed")
    }

    fn set_status(&mut self, ctx: &mut Ctx<'_>, status: &str) -> Result<()> {
        self.gle_processing_status = Some(status.into());
        store::set_value(
            ctx.store,
            PCV,
            &self.base.name,
            &[("gle_processing_status", Value::from(status))],
        )
    }
}

/// `make_closing_entries`: saldo penutupan digabung dengan saldo PCV sebelumnya, lalu ditulis.
fn make_closing_entries(
    ctx: &mut Ctx<'_>,
    pcv: &PeriodClosingVoucher,
    mut entries: Vec<Line>,
    dimensions: &[String],
) -> Result<()> {
    let company = s(&pcv.company).to_string();
    let closing_date = pcv.period_end_date;
    // get_previous_closing_entries
    let previous = query::get_all(
        ctx,
        PCV,
        &ListQuery::filtered(vec![
            Filter::eq("docstatus", 1),
            Filter::eq("company", company.as_str()),
            Filter::new(
                "period_end_date",
                "<",
                closing_date.map(|d| d.to_string()).unwrap_or_default(),
            ),
        ])
        .fields(&["name"])
        .order_by("period_end_date desc")
        .limit(1),
    )?;
    if let Some(previous) = previous.first() {
        let rows = ctx.store.find(
            AccountClosingBalance::DOCTYPE,
            &[("period_closing_voucher", Value::from(text(previous, "name")))],
        )?;
        for r in rows {
            entries.push(Line {
                account: text(&r, "account").to_string(),
                account_currency: r
                    .get("account_currency")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                debit: num(&r, "debit"),
                credit: num(&r, "credit"),
                debit_in_account_currency: num(&r, "debit_in_account_currency"),
                credit_in_account_currency: num(&r, "credit_in_account_currency"),
                is_period_closing_voucher_entry: r
                    .get("is_period_closing_voucher_entry")
                    .is_some_and(|v| cint(v, 0) != 0),
                dimensions: dimensions
                    .iter()
                    .map(|d| r.get(d).and_then(Value::as_str).map(str::to_string))
                    .collect(),
            });
        }
    }
    // aggregate_with_last_account_closing_balance: kunci memakai `cstr`, jadi None sama dengan "".
    let cstr = |v: &Option<String>| v.clone().unwrap_or_default();
    let mut merged: Vec<(Vec<String>, Line)> = Vec::new();
    for entry in entries {
        let mut key = vec![
            entry.account.clone(),
            cstr(&entry.account_currency),
            u8::from(entry.is_period_closing_voucher_entry).to_string(),
        ];
        key.extend(entry.dimensions.iter().map(cstr));
        match merged.iter_mut().find(|(k, _)| *k == key) {
            Some((_, line)) => {
                line.debit += entry.debit;
                line.credit += entry.credit;
                line.debit_in_account_currency += entry.debit_in_account_currency;
                line.credit_in_account_currency += entry.credit_in_account_currency;
            }
            None => merged.push((key, entry)),
        }
    }
    if merged.is_empty() {
        return Ok(());
    }
    let row = row_of(ctx, "Company", &company)?;
    let (currency, reporting) = (text(&row, "default_currency"), text(&row, "reporting_currency"));
    let rate = if reporting.is_empty() {
        None
    } else {
        match exchange_rate(ctx, currency, reporting, closing_date)? {
            Some(rate) if !rate.is_zero() => Some(rate),
            _ => {
                return throw(format!(
                    "Unable to find exchange rate for {currency} to {reporting} for key date {}. Please create a Currency Exchange record manually.",
                    closing_date.map(|d| d.to_string()).unwrap_or_default()
                ));
            }
        }
    };
    for (_, line) in merged {
        let mut extra = Map::new();
        let mut cle = AccountClosingBalance {
            company: Some(company.clone()),
            account: Some(line.account.clone()),
            account_currency: line.account_currency.clone().filter(|c| !c.is_empty()),
            debit: line.debit,
            credit: line.credit,
            debit_in_account_currency: line.debit_in_account_currency,
            credit_in_account_currency: line.credit_in_account_currency,
            is_period_closing_voucher_entry: line.is_period_closing_voucher_entry,
            period_closing_voucher: Some(pcv.base.name.clone()),
            closing_date,
            ..AccountClosingBalance::default()
        };
        for (field, value) in dimensions.iter().zip(&line.dimensions) {
            let value = value.clone().filter(|v| !v.is_empty());
            match field.as_str() {
                "cost_center" => cle.cost_center = value,
                "finance_book" => cle.finance_book = value,
                "project" => cle.project = value,
                other => {
                    extra.insert(other.to_string(), value.map_or(Value::Null, Value::from));
                }
            }
        }
        cle.extra = extra;
        if let Some(rate) = rate {
            cle.reporting_currency_exchange_rate = rate;
            cle.debit_in_reporting_currency = cle.debit * rate;
            cle.credit_in_reporting_currency = cle.credit * rate;
        }
        cle.base.docstatus = DocStatus::Submitted;
        ctx.with_flags(
            |f| {
                f.ignore_permissions = true;
                f.ignore_links = true;
            },
            |ctx| document::insert(ctx, &mut cle),
        )?;
    }
    Ok(())
}

impl Controller for PeriodClosingVoucher {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &[
            "GL Entry",
            "Stock Ledger Entry",
            "Payment Ledger Entry",
            "Account Closing Balance",
            "Process Period Closing Voucher",
            "MapReduce Job",
        ]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        validate_accounting_period_on_doc_save(ctx, Self::DOCTYPE, s(&self.company), self.period_end_date)?;
        self.validate_dates(ctx)?;
        self.check_previous_closed(ctx)?;
        self.block_future(ctx)?;
        self.check_closing_account(ctx)?;
        check_freezing_date(ctx, self.period_end_date, s(&self.company), false)
    }

    fn before_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.has_stock_transactions(ctx)? {
            return throw(
                "Period Closing Voucher for a company with stock transactions is not supported yet",
            );
        }
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.set_status(ctx, "In Progress")?;
        self.post_closing_entries(ctx)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.block_future(ctx)?;
        check_freezing_date(ctx, self.period_end_date, s(&self.company), false)?;
        self.set_status(ctx, "In Progress")?;
        reverse_gl_entries(ctx, PCV, &self.base.name, PostingOptions::default())?;
        // delete_closing_entries
        ctx.store.delete(
            AccountClosingBalance::DOCTYPE,
            &[("period_closing_voucher", Value::from(self.base.name.as_str()))],
        )?;
        self.set_status(ctx, "Completed")
    }
}

/// `get_period_start_end_date(fiscal_year, company)` (whitelist): tanggal awal periode berikutnya dan akhir
/// tahun buku.
pub fn get_period_start_end_date(
    ctx: &mut Ctx<'_>,
    fiscal_year: &str,
    company: &str,
) -> Result<(Option<NaiveDate>, Option<NaiveDate>)> {
    let fy = row_of(ctx, "Fiscal Year", fiscal_year)?;
    let previous = query::get_all(
        ctx,
        PCV,
        &ListQuery::filtered(vec![
            Filter::eq("company", company),
            Filter::eq("fiscal_year", fiscal_year),
            Filter::eq("docstatus", 1),
        ])
        .fields(&["period_end_date"])
        .order_by("period_end_date desc")
        .limit(1),
    )?;
    let start = match previous.first().and_then(|r| date_of(r, "period_end_date")) {
        Some(end) => Some(end + Duration::days(1)),
        None => date_of(&fy, "year_start_date"),
    };
    Ok((start, date_of(&fy, "year_end_date")))
}
