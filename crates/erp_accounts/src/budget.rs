//! Budget (ACC-05-005) dan Cost Center Allocation (ACC-05-007). Port validasi `budget.py` dan
//! `cost_center_allocation.py`; pemecahan GL per alokasi ada di `erp_accounts_core::general_ledger`.
//!
//! Voucher akuntansi memposting GL lewat `make_gl_entries` dan `reverse_gl_entries` di sini, yang menambahkan cek
//! anggaran `general_ledger.py`: `BudgetValidation` (`erp_transactions::budget_controller`) sebelum posting dan
//! `validate_expense_against_budget` untuk tiap GL Entry yang dibuat.
//!
//! Belum: `validate_expense_against_budget` untuk Material Request dan Purchase Order (pengendali anggaran lama),
//! cek cost center utama sebelum GL dipecah Cost Center Allocation (`distribute_gl_based_on_cost_center_allocation`),
//! dan rincian pengeluaran pada pesan.

use erp_accounts_core::general_ledger::{self, Posting, PostingOptions, dimension_fields};
use erp_accounts_core::{Account, GlEntry};
use erp_transactions::budget_controller;
use erp_transactions::value::setting_flag;
use frappe_core::document::{self, Controller};
use frappe_core::float::rounded;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::{Datelike, Months, NaiveDate};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::num::{cint, flt};
use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result, permissions};

use crate::common::{Money, decimal, float, row_of, s, set, text, throw};
use crate::{Budget, BudgetDistribution, CostCenterAllocation};

fn date_of(row: &Row, key: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text(row, key), "%Y-%m-%d").ok()
}

fn first_day(date: NaiveDate) -> NaiveDate {
    date.with_day(1).unwrap_or(date)
}

fn last_day(date: NaiveDate) -> NaiveDate {
    first_day(date)
        .checked_add_months(Months::new(1))
        .and_then(|d| d.pred_opt())
        .unwrap_or(date)
}

fn add_months(date: NaiveDate, months: u32) -> NaiveDate {
    date.checked_add_months(Months::new(months)).unwrap_or(date)
}

/// `frappe.scrub`.
fn scrub(text: &str) -> String {
    text.replace([' ', '-'], "_").to_lowercase()
}

/// `fmt_money` tanpa mata uang: pemisah ribuan `,` dan dua desimal.
fn money(value: f64) -> String {
    let fixed = format!("{:.2}", value.abs());
    let (int, frac) = fixed.split_once('.').unwrap_or((&fixed, "00"));
    let mut grouped = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let sign = if value < 0.0 { "-" } else { "" };
    format!("{sign}{grouped}.{frac}")
}

/// `str(float)` Python: bilangan bulat tetap bertanda desimal (`0.0`).
fn py_float(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e16 {
        format!("{value:.1}")
    } else {
        format!("{value}")
    }
}

/// DocType sebuah field dimensi (`frappe.unscrub`).
fn dimension_doctype(field: &str) -> String {
    field
        .split('_')
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `get_actual_expense`: debit - kredit GL akun untuk dimensi anggaran (pohon termasuk turunannya).
pub fn get_actual_expense(
    ctx: &mut Ctx<'_>,
    company: &str,
    account: &str,
    field: &str,
    value: &str,
    period: (Option<NaiveDate>, Option<NaiveDate>),
) -> Result<f64> {
    let doctype = dimension_doctype(field);
    let tree = ctx.registry.has(&doctype) && ctx.doctype(&doctype)?.is_tree;
    let members: Vec<String> = if tree {
        let node = row_of(ctx, &doctype, value)?;
        let bound = |r: &Row, k: &str| cint(r.get(k).unwrap_or(&Value::Null), 0);
        let (lft, rgt) = (bound(&node, "lft"), bound(&node, "rgt"));
        ctx.store
            .find(&doctype, &[])?
            .iter()
            .filter(|r| bound(r, "lft") >= lft && bound(r, "rgt") <= rgt)
            .map(|r| text(r, "name").to_string())
            .collect()
    } else {
        vec![value.to_string()]
    };
    let (start, end) = (
        period.0.map(|d| d.to_string()).unwrap_or_default(),
        period.1.map(|d| d.to_string()).unwrap_or_default(),
    );
    let filters = vec![
        Filter::eq("is_cancelled", 0),
        Filter::eq("account", account),
        Filter::new("posting_date", "between", vec![start, end]),
        Filter::eq("company", company),
        Filter::eq("docstatus", 1),
    ];
    let rows = query::get_all(
        ctx,
        GlEntry::DOCTYPE,
        &ListQuery::filtered(filters).fields(&["debit", "credit", field]),
    )?;
    let amount: Decimal = rows
        .iter()
        .filter(|r| members.iter().any(|m| m == text(r, field)))
        .map(|r| flt(r.get("debit").unwrap_or(&Value::Null)) - flt(r.get("credit").unwrap_or(&Value::Null)))
        .sum();
    Ok(float(amount))
}

impl Budget {
    fn against_field(&self) -> String {
        scrub(s(&self.budget_against))
    }

    fn against_value(&self) -> Option<String> {
        match self.against_field().as_str() {
            "cost_center" => set(&self.cost_center).map(str::to_string),
            "project" => set(&self.project).map(str::to_string),
            other => self
                .extra
                .get(other)
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .map(str::to_string),
        }
    }

    /// `validate_fiscal_year_company`.
    fn validate_fiscal_year_company(ctx: &mut Ctx<'_>, fiscal_year: &str, company: &str) -> Result<()> {
        let linked: Vec<String> = ctx
            .store
            .find("Fiscal Year Company", &[("parent", Value::from(fiscal_year))])?
            .iter()
            .map(|r| text(r, "company").to_string())
            .collect();
        if !linked.is_empty() && !linked.iter().any(|c| c == company) {
            return throw(format!(
                "Fiscal Year {fiscal_year} is not available for Company {company}."
            ));
        }
        Ok(())
    }

    /// `validate_duplicate`: anggaran lain untuk dimensi dan akun yang sama dengan tahun buku tumpang tindih.
    fn validate_duplicate(&self, ctx: &mut Ctx<'_>, against: &str) -> Result<()> {
        let Some(account) = set(&self.account) else {
            return Ok(());
        };
        let field = self.against_field();
        let filters = vec![
            Filter::new("docstatus", "<", 2),
            Filter::eq("company", s(&self.company)),
            Filter::eq(field.as_str(), against),
            Filter::eq("account", account),
            Filter::new("name", "!=", self.base.name.as_str()),
        ];
        let others = query::get_all(
            ctx,
            Budget::DOCTYPE,
            &ListQuery::filtered(filters).fields(&["name", "account", "from_fiscal_year", "to_fiscal_year"]),
        )?;
        for other in others {
            let from = date_of(
                &row_of(ctx, "Fiscal Year", text(&other, "from_fiscal_year"))?,
                "year_start_date",
            );
            let to = date_of(
                &row_of(ctx, "Fiscal Year", text(&other, "to_fiscal_year"))?,
                "year_end_date",
            );
            let (Some(from), Some(to)) = (from, to) else {
                continue; // inner join: tahun buku tidak ada
            };
            if self.budget_end_date.is_some_and(|end| from <= end)
                && self.budget_start_date.is_some_and(|start| to >= start)
            {
                return throw(format!(
                    "Another Budget record '{}' already exists against {} '{against}' and account '{}' with overlapping fiscal years.",
                    text(&other, "name"),
                    s(&self.budget_against),
                    text(&other, "account")
                ));
            }
        }
        Ok(())
    }

    /// `validate_account`.
    fn validate_account(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(account) = set(&self.account) else {
            return throw("Account is mandatory");
        };
        let row = row_of(ctx, Account::DOCTYPE, account)?;
        if row.get("is_group").is_some_and(|v| cint(v, 0) != 0) {
            return throw(format!(
                "Budget cannot be assigned against Group Account {account}"
            ));
        }
        if text(&row, "company") != s(&self.company) {
            return throw(format!(
                "Account {account} does not belong to company {}",
                s(&self.company)
            ));
        }
        if text(&row, "report_type") != "Profit and Loss" {
            return throw(format!(
                "Budget cannot be assigned against {account}, as its Root Type is not of Income or Expense"
            ));
        }
        Ok(())
    }

    /// `validate_applicable_for`.
    fn validate_applicable_for(&mut self) -> Result<()> {
        if self.applicable_on_material_request
            && !(self.applicable_on_purchase_order && self.applicable_on_booking_actual_expenses)
        {
            return throw(
                "Please enable Applicable on Purchase Order and Applicable on Booking Actual Expenses",
            );
        }
        if self.applicable_on_purchase_order && !self.applicable_on_booking_actual_expenses {
            return throw("Please enable Applicable on Booking Actual Expenses");
        }
        if !(self.applicable_on_material_request
            || self.applicable_on_purchase_order
            || self.applicable_on_booking_actual_expenses)
        {
            self.applicable_on_booking_actual_expenses = true;
        }
        Ok(())
    }

    /// `validate_existing_expenses`.
    fn validate_existing_expenses(&self, ctx: &mut Ctx<'_>, against: &str) -> Result<()> {
        let is_new = document::previous(ctx, self)?.is_none();
        if is_new && set(&self.revision_of).is_some() {
            return Ok(());
        }
        let account = s(&self.account).to_string();
        let spent = get_actual_expense(
            ctx,
            s(&self.company),
            &account,
            &self.against_field(),
            against,
            (self.budget_start_date, self.budget_end_date),
        )?;
        let budget = float(self.budget_amount);
        if spent > budget {
            let date = |d: Option<NaiveDate>| d.map(|d| d.to_string()).unwrap_or_default();
            return throw(format!(
                "Spending for Account <strong>{account}</strong> (<strong>{}</strong>) between <strong>{}</strong> and <strong>{}</strong> has already exceeded the new allocated budget. Spent: <strong>{}</strong>, Budget: <strong>{}</strong>",
                s(&self.company),
                date(self.budget_start_date),
                date(self.budget_end_date),
                money(spent),
                money(budget)
            ));
        }
        Ok(())
    }

    /// `get_budget_periods`.
    pub fn budget_periods(&self) -> Vec<(NaiveDate, NaiveDate)> {
        let frequency = s(&self.distribution_frequency);
        let (months_to_end, step) = match frequency {
            "Monthly" => (0, 1),
            "Quarterly" => (2, 3),
            "Half-Yearly" => (5, 6),
            "Yearly" => (11, 12),
            _ => (11, 1),
        };
        let mut periods = Vec::new();
        let (Some(mut start), Some(end)) = (self.budget_start_date, self.budget_end_date) else {
            return periods;
        };
        while start <= end {
            let period_start = first_day(start);
            let period_end = last_day(add_months(period_start, months_to_end)).min(end);
            periods.push((period_start, period_end));
            start = add_months(period_start, step);
        }
        periods
    }

    fn regenerate_distribution(&mut self, ctx: &Ctx<'_>) {
        let periods = self.budget_periods();
        let percent = if periods.is_empty() {
            0.0
        } else {
            100.0 / periods.len() as f64
        };
        let amount = float(self.budget_amount);
        let rounding = ctx.numbers.rounding;
        self.budget_distribution = periods
            .into_iter()
            .map(|(start, end)| BudgetDistribution {
                start_date: Some(start),
                end_date: Some(end),
                amount: decimal(rounded(amount * percent / 100.0, 3, rounding)),
                percent: decimal(rounded(percent, 3, rounding)),
                ..BudgetDistribution::default()
            })
            .collect();
        self.budget_distribution_total = self.budget_amount;
    }

    /// `should_regenerate_budget_distribution`.
    fn should_regenerate(&self, previous: Option<&Budget>) -> bool {
        let Some(old) = previous else {
            return true;
        };
        if self.budget_distribution.is_empty() {
            return true;
        }
        if old.from_fiscal_year != self.from_fiscal_year
            || old.to_fiscal_year != self.to_fiscal_year
            || old.budget_amount != self.budget_amount
            || old.distribution_frequency != self.distribution_frequency
        {
            return true;
        }
        self.distribute_equally
    }

    /// `allocate_budget`.
    fn allocate_budget(&mut self, ctx: &Ctx<'_>, previous: Option<&Budget>) {
        if set(&self.revision_of).is_some() && !self.distribute_equally {
            return;
        }
        let only_amount_changed = previous.is_some_and(|old| {
            old.budget_amount != self.budget_amount
                && old.distribution_frequency == self.distribution_frequency
                && old.budget_start_date == self.budget_start_date
                && old.budget_end_date == self.budget_end_date
        });
        if !self.distribute_equally && !self.budget_distribution.is_empty() && only_amount_changed {
            let amount = float(self.budget_amount);
            let rounding = ctx.numbers.rounding;
            for row in &mut self.budget_distribution {
                row.amount = decimal(rounded(float(row.percent) / 100.0 * amount, 3, rounding));
            }
            return;
        }
        if self.should_regenerate(previous) {
            self.regenerate_distribution(ctx);
        }
    }

    /// `keep_commitment_version`.
    fn keep_commitment_version(&mut self, ctx: &Ctx<'_>) -> Result<()> {
        if let Some(old) = document::previous(ctx, &*self)? {
            self.commitment_version = old.commitment_version;
        }
        Ok(())
    }
}

impl Controller for Budget {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(against) = self.against_value() else {
            return throw(format!("{} is mandatory", s(&self.budget_against)));
        };
        if self.budget_amount <= Decimal::ZERO {
            return throw(format!(
                "Budget Amount can not be {}.",
                py_float(float(self.budget_amount))
            ));
        }
        let company = s(&self.company).to_string();
        for year in [&self.from_fiscal_year, &self.to_fiscal_year] {
            if let Some(year) = set(year) {
                Self::validate_fiscal_year_company(ctx, year, &company)?;
            }
        }
        if let Some(year) = set(&self.from_fiscal_year).map(str::to_string) {
            self.budget_start_date = date_of(&row_of(ctx, "Fiscal Year", &year)?, "year_start_date");
        }
        if let Some(year) = set(&self.to_fiscal_year).map(str::to_string) {
            self.budget_end_date = date_of(&row_of(ctx, "Fiscal Year", &year)?, "year_end_date");
        }
        if self.budget_start_date > self.budget_end_date {
            return throw("From Fiscal Year cannot be greater than To Fiscal Year");
        }
        self.validate_duplicate(ctx, &against)?;
        self.validate_account(ctx)?;
        if s(&self.budget_against) == "Cost Center" {
            self.project = None;
        } else {
            self.cost_center = None;
        }
        self.validate_applicable_for()?;
        self.validate_existing_expenses(ctx, &against)
    }

    fn before_save(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let previous = document::previous(ctx, &*self)?;
        self.allocate_budget(ctx, previous.as_ref());
        self.budget_distribution_total = self.budget_distribution.iter().map(|r| r.amount).sum();
        Ok(())
    }

    fn before_update_after_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.keep_commitment_version(ctx)
    }

    fn before_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.keep_commitment_version(ctx)
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        // validate_distribution_totals: dilewati bila distribusi dibangkitkan ulang.
        let previous = document::previous(ctx, &*self)?;
        if self.should_regenerate(previous.as_ref()) {
            return Ok(());
        }
        let total_amount: f64 = self.budget_distribution.iter().map(|d| float(d.amount)).sum();
        let total_percent: f64 = self.budget_distribution.iter().map(|d| float(d.percent)).sum();
        let rounding = ctx.numbers.rounding;
        if rounded((total_amount - float(self.budget_amount)).abs(), 2, rounding) > 0.10 {
            return throw(format!(
                "Total distributed amount {} must be equal to Budget Amount {}",
                py_float(rounded(total_amount, 2, rounding)),
                py_float(float(self.budget_amount))
            ));
        }
        if rounded((total_percent - 100.0).abs(), 2, rounding) > 0.10 {
            return throw(format!(
                "Total distribution percent must equal 100 (currently {})",
                py_float(rounded(total_percent, 2, rounding))
            ));
        }
        Ok(())
    }
}

impl CostCenterAllocation {
    fn cost_center_error(&self, center: &Row) -> Option<String> {
        let name = text(center, "name");
        let flag = |k: &str| center.get(k).is_some_and(|v| cint(v, 0) != 0);
        if text(center, "company") != s(&self.company) {
            return Some(format!(
                "Cost Center <strong>{name}</strong> does not belong to Company <strong>{}</strong>",
                s(&self.company)
            ));
        }
        if flag("is_group") {
            return Some(format!(
                "Cost Center <strong>{name}</strong> is a group cost center and cannot be used in an allocation"
            ));
        }
        if flag("disabled") {
            return Some(format!("Cost Center <strong>{name}</strong> is disabled"));
        }
        None
    }

    fn submitted(&self, ctx: &mut Ctx<'_>, extra: Vec<Filter>) -> Result<Vec<Row>> {
        let mut filters = vec![
            Filter::eq("docstatus", 1),
            Filter::new("name", "!=", self.base.name.as_str()),
        ];
        filters.extend(extra);
        query::get_all(
            ctx,
            CostCenterAllocation::DOCTYPE,
            &ListQuery::filtered(filters)
                .fields(&["name", "main_cost_center", "valid_from"])
                .order_by("valid_from asc"),
        )
    }
}

impl Controller for CostCenterAllocation {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        for row in &self.allocation_percentages {
            if row.percentage <= Decimal::ZERO {
                return throw(format!(
                    "Row #{}: Percentage (%) for Cost Center <strong>{}</strong> must be greater than 0",
                    row.base.idx,
                    s(&row.cost_center)
                ));
            }
        }
        let total: Decimal = self.allocation_percentages.iter().map(|r| r.percentage).sum();
        if total != Decimal::from(100) {
            return throw("Total percentage against cost centers should be 100");
        }
        let main = s(&self.main_cost_center).to_string();
        let valid_from = self.valid_from.map(|d| d.to_string()).unwrap_or_default();
        // validate_from_date_based_on_existing_gle
        let last = query::get_all(
            ctx,
            GlEntry::DOCTYPE,
            &ListQuery::filtered(vec![
                Filter::eq("cost_center", main.as_str()),
                Filter::eq("is_cancelled", 0),
            ])
            .fields(&["posting_date"])
            .order_by("posting_date desc")
            .limit(1),
        )?;
        if let Some(last) = last.first().and_then(|r| date_of(r, "posting_date")) {
            if self.valid_from.is_some_and(|from| from <= last) {
                return throw(format!(
                    "Valid From must be after {last} as last GL Entry against the cost center {main} posted on this date"
                ));
            }
        }
        // validate_duplicate_allocation
        let duplicate = self.submitted(
            ctx,
            vec![
                Filter::eq("main_cost_center", main.as_str()),
                Filter::eq("valid_from", valid_from.as_str()),
            ],
        )?;
        if let Some(duplicate) = duplicate.first() {
            let date = self
                .valid_from
                .map(|d| d.format("%d-%m-%Y").to_string())
                .unwrap_or_default();
            return throw(format!(
                "Cost Center Allocation {} for <strong>{main}</strong> is already valid from <strong>{date}</strong>",
                text(duplicate, "name")
            ));
        }
        // validate_cost_centers
        let mut centers = vec![main.clone()];
        centers.extend(
            self.allocation_percentages
                .iter()
                .map(|r| s(&r.cost_center).to_string()),
        );
        let rows = query::get_all(
            ctx,
            "Cost Center",
            &ListQuery::filtered(vec![Filter::new("name", "in", centers)])
                .fields(&["name", "company", "is_group", "disabled"]),
        )?;
        for row in &rows {
            if let Some(error) = self.cost_center_error(row) {
                return throw(error);
            }
        }
        // validate_main_cost_center
        if self
            .allocation_percentages
            .iter()
            .any(|r| s(&r.cost_center) == main)
        {
            return throw(format!(
                "Main Cost Center {main} cannot be entered in the child table"
            ));
        }
        let used_as_child = ctx.store.find(
            "Cost Center Allocation Percentage",
            &[("cost_center", Value::from(main.as_str()))],
        )?;
        for child in used_as_child {
            let parent = text(&child, "parent");
            let submitted = row_of(ctx, CostCenterAllocation::DOCTYPE, parent)?
                .get("docstatus")
                .is_some_and(|v| cint(v, 0) == 1);
            if submitted {
                return throw(format!(
                    "{main} cannot be used as a Main Cost Center because it has been used as child in Cost Center Allocation {parent}"
                ));
            }
        }
        // validate_child_cost_centers
        let mains: Vec<String> = query::get_all(
            ctx,
            CostCenterAllocation::DOCTYPE,
            &ListQuery::filtered(vec![Filter::eq("docstatus", 1)]).fields(&["main_cost_center"]),
        )?
        .iter()
        .map(|r| text(r, "main_cost_center").to_string())
        .collect();
        for row in &self.allocation_percentages {
            if mains.iter().any(|m| m == s(&row.cost_center)) {
                return throw(format!(
                    "Cost Center {} cannot be used for allocation as it is used as main cost center in other allocation record.",
                    s(&row.cost_center)
                ));
            }
        }
        Ok(())
    }
}

const PCV: &str = "Period Closing Voucher";

/// Ada Budget tersubmit (`frappe.db.count("Budget")`); tanpa itu tidak ada yang diperiksa.
fn has_budget(ctx: &mut Ctx<'_>) -> Result<bool> {
    if !ctx.registry.has("Budget") {
        return Ok(false);
    }
    let submitted = [("docstatus", Value::from(1))];
    Ok(!ctx.store.find("Budget", &submitted)?.is_empty())
}

/// GL Entry voucher yang belum dibatalkan.
fn posted(ctx: &mut Ctx<'_>, voucher_type: &str, voucher_no: &str) -> Result<Vec<Row>> {
    let filters = [
        ("voucher_type", Value::from(voucher_type)),
        ("voucher_no", Value::from(voucher_no)),
        ("is_cancelled", Value::from(0)),
    ];
    ctx.store.find(GlEntry::DOCTYPE, &filters)
}

/// `make_gl_entries` (`general_ledger.py`) beserta cek anggarannya: `BudgetValidation(gl_map)` sebelum posting,
/// kecuali Accounts Settings memilih pengendali anggaran lama (`use_legacy_budget_controller`), lalu
/// `validate_expense_against_budget` untuk tiap GL Entry yang dibuat (`make_entry`, apa pun setting-nya). Period
/// Closing Voucher tidak diperiksa.
pub(crate) fn make_gl_entries(
    ctx: &mut Ctx<'_>,
    gl_map: Vec<Posting>,
    options: PostingOptions,
) -> Result<()> {
    if gl_map.is_empty() {
        return Ok(());
    }
    let voucher_type = s(&gl_map[0].entry.voucher_type).to_string();
    let voucher_no = s(&gl_map[0].entry.voucher_no).to_string();
    if voucher_type == PCV {
        return general_ledger::make_gl_entries(ctx, gl_map, options);
    }
    if !setting_flag(ctx, "Accounts Settings", "use_legacy_budget_controller")? {
        let mut rows = Vec::with_capacity(gl_map.len());
        for posting in &gl_map {
            rows.push(serde_json::to_value(&posting.entry)?);
        }
        budget_controller::validate_gl_map(ctx, &rows)?;
    }
    if !has_budget(ctx)? {
        return general_ledger::make_gl_entries(ctx, gl_map, options);
    }
    // hanya entri yang dibuat posting ini, seperti `make_entry`
    let before: Vec<String> = posted(ctx, &voucher_type, &voucher_no)?
        .iter()
        .map(|r| text(r, "name").to_string())
        .collect();
    general_ledger::make_gl_entries(ctx, gl_map, options)?;
    let created: Vec<Row> = posted(ctx, &voucher_type, &voucher_no)?
        .into_iter()
        .filter(|r| !before.iter().any(|name| name == text(r, "name")))
        .collect();
    validate_expenses(ctx, &created)
}

/// `make_reverse_gl_entries` beserta `validate_expense_against_budget` dari `make_entry`. Entri pembalik ditandai
/// `is_cancelled`, jadi hanya pembalik Journal Entry yang diperiksa: baris kredit beban yang dibalik menjadi debit
/// menambah beban.
pub(crate) fn reverse_gl_entries(
    ctx: &mut Ctx<'_>,
    voucher_type: &str,
    voucher_no: &str,
    options: PostingOptions,
) -> Result<()> {
    let mut reversed = Vec::new();
    if voucher_type == "Journal Entry" && has_budget(ctx)? {
        for mut entry in posted(ctx, voucher_type, voucher_no)? {
            // baris bernilai nol tidak dibalik
            let zero = [
                "debit",
                "credit",
                "debit_in_account_currency",
                "credit_in_account_currency",
            ]
            .into_iter()
            .all(|key| entry.get(key).is_none_or(|v| flt(v).is_zero()));
            if zero {
                continue;
            }
            let (debit, credit) = (entry.get("debit").cloned(), entry.get("credit").cloned());
            entry.insert("debit".into(), credit.unwrap_or(Value::Null));
            entry.insert("credit".into(), debit.unwrap_or(Value::Null));
            reversed.push(entry);
        }
    }
    general_ledger::reverse_gl_entries(ctx, voucher_type, voucher_no, options)?;
    validate_expenses(ctx, &reversed)
}

/// `validate_expense_against_budget` untuk baris GL: baris debit akun Expense diperiksa terhadap anggaran tersubmit
/// tiap dimensinya (project, cost center, Accounting Dimension). Kredit yang melebihi debit mengurangi beban, jadi
/// dilewati.
///
/// Belum: hitungan Purchase Order dan Material Request, rincian pengeluaran pada pesan, dan peringatan untuk aksi
/// Warn.
fn validate_expenses(ctx: &mut Ctx<'_>, entries: &[Row]) -> Result<()> {
    if entries.is_empty() {
        return Ok(());
    }
    let mut dimensions = vec!["project".to_string(), "cost_center".to_string()];
    dimensions.extend(dimension_fields(ctx)?);
    for entry in entries {
        let number = |key: &str| entry.get(key).map_or(0.0, |v| float(flt(v)));
        if number("credit") > number("debit") {
            continue;
        }
        let account = text(entry, "account").to_string();
        if text(&row_of(ctx, "Account", &account)?, "root_type") != "Expense" {
            continue;
        }
        let company = text(entry, "company").to_string();
        let Some(posting) = date_of(entry, "posting_date") else {
            continue;
        };
        for field in &dimensions {
            let value = text(entry, field).to_string();
            if !value.is_empty() {
                validate_dimension(ctx, &company, &account, posting, field, &value)?;
            }
        }
    }
    Ok(())
}

fn validate_dimension(
    ctx: &mut Ctx<'_>,
    company: &str,
    account: &str,
    posting: NaiveDate,
    field: &str,
    value: &str,
) -> Result<()> {
    let filters = [
        ("company", Value::from(company)),
        ("docstatus", Value::from(1)),
        ("account", Value::from(account)),
    ];
    // kunci baris Budget: dua voucher bersamaan tidak melewati batas yang sama
    let budgets = ctx.store.find_for_update("Budget", &filters)?;
    for budget in budgets {
        let (Some(from), Some(to)) = (
            date_of(&budget, "budget_start_date"),
            date_of(&budget, "budget_end_date"),
        ) else {
            continue;
        };
        let node = text(&budget, field).to_string();
        if posting < from || posting > to || node.is_empty() || !covers(ctx, field, &node, value)? {
            continue;
        }
        let amount = budget.get("budget_amount").map_or(0.0, |v| float(flt(v)));
        if amount == 0.0 {
            continue;
        }
        let yearly = text(&budget, "action_if_annual_budget_exceeded").to_string();
        if matches!(yearly.as_str(), "Stop" | "Warn") {
            let spent = get_actual_expense(ctx, company, account, field, value, (Some(from), Some(to)))?;
            compare(
                ctx,
                company,
                ("Annual", &yearly),
                account,
                field,
                &node,
                (spent, amount),
            )?;
        }
        let monthly = text(&budget, "action_if_accumulated_monthly_budget_exceeded").to_string();
        if matches!(monthly.as_str(), "Stop" | "Warn") {
            // `get_accumulated_monthly_budget`
            let parent = [("parent", Value::from(text(&budget, "name")))];
            let accumulated: f64 = ctx
                .store
                .find("Budget Distribution", &parent)?
                .iter()
                .filter(|r| date_of(r, "start_date").is_some_and(|d| d <= posting))
                .map(|r| r.get("amount").map_or(0.0, |v| float(flt(v))))
                .sum();
            let end = last_day(posting).min(to);
            let spent = get_actual_expense(ctx, company, account, field, value, (Some(from), Some(end)))?;
            compare(
                ctx,
                company,
                ("Accumulated Monthly", &monthly),
                account,
                field,
                &node,
                (spent, accumulated),
            )?;
        }
    }
    Ok(())
}

/// Apakah anggaran pada `node` mencakup `value`: sama, atau leluhurnya pada dimensi berbentuk pohon.
fn covers(ctx: &mut Ctx<'_>, field: &str, node: &str, value: &str) -> Result<bool> {
    if node == value {
        return Ok(true);
    }
    let doctype = dimension_doctype(field);
    if !ctx.registry.has(&doctype) || !ctx.doctype(&doctype)?.is_tree {
        return Ok(false);
    }
    let bound = |r: &Row, k: &str| cint(r.get(k).unwrap_or(&Value::Null), 0);
    let (outer, inner) = (row_of(ctx, &doctype, node)?, row_of(ctx, &doctype, value)?);
    Ok(bound(&outer, "lft") <= bound(&inner, "lft") && bound(&outer, "rgt") >= bound(&inner, "rgt"))
}

/// `compare_expense_with_budget`: tolak (Stop) bila pengeluaran melewati anggaran, kecuali pengguna punya role
/// pengecualian anggaran Company.
fn compare(
    ctx: &mut Ctx<'_>,
    company: &str,
    (period, action): (&str, &str),
    account: &str,
    field: &str,
    node: &str,
    (spent, budget): (f64, f64),
) -> Result<()> {
    if Money::of(ctx).flt(spent - budget) <= 0.0 || action != "Stop" {
        return Ok(());
    }
    let role = text(
        &row_of(ctx, "Company", company)?,
        "exception_budget_approver_role",
    )
    .to_string();
    let user = ctx.user.clone();
    if !role.is_empty() && permissions::roles(ctx, &user)?.contains(&role) {
        return Ok(());
    }
    throw(format!(
        "{period} Budget for Account <strong>{account}</strong> against {} <strong>{node}</strong> is <strong>{}</strong>. It is already exceeded by <strong>{}</strong>.",
        dimension_doctype(field),
        money(budget),
        money(spent - budget)
    ))
}
