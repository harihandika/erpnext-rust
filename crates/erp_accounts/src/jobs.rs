//! Job terjadwal Accounts (ACC-08): tahun buku otomatis (`fiscal_year.auto_create_fiscal_year`) dan Exchange
//! Rate Revaluation otomatis (`accounts.utils.auto_create_exchange_rate_revaluation_*`).
//!
//! Belum: `run_ledger_health_checks` (Ledger Health memakai penamaan autoincrement yang belum didukung).

use frappe_core::document;
use frappe_core::meta::chrono::{Days, Months};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::scheduler::Frequency;
use frappe_core::store::Row;
use frappe_core::{Ctx, Registry, Result};

use crate::common::{flag, text};
use crate::exchange_rate_revaluation::{get_accounts_data, make_jv_entries};
use crate::{ExchangeRateRevaluation, JournalEntry};

/// Buat tahun buku berikutnya untuk tahun buku (bukan tahun pendek) yang berakhir dalam tiga hari.
pub fn auto_create_fiscal_year(ctx: &mut Ctx<'_>) -> Result<()> {
    if !ctx.registry.has("Fiscal Year") {
        return Ok(());
    }
    let Some(horizon) = ctx.now().date().checked_add_days(Days::new(3)) else {
        return Ok(());
    };
    let years = ctx.store.find("Fiscal Year", &[])?;
    let mut existing: Vec<String> = years.iter().map(|y| text(y, "name").to_string()).collect();
    for year in &years {
        let end = text(year, "year_end_date");
        let Ok(end) = end
            .get(..10)
            .unwrap_or(end)
            .parse::<frappe_core::meta::chrono::NaiveDate>()
        else {
            continue;
        };
        if end > horizon || flag(year, "is_short_year") {
            continue;
        }
        let Some(start) = end.checked_add_days(Days::new(1)) else {
            continue;
        };
        let Some(next_end) = start
            .checked_add_months(Months::new(12))
            .and_then(|d| d.checked_sub_days(Days::new(1)))
        else {
            continue;
        };
        let (from, to) = (start.format("%Y").to_string(), next_end.format("%Y").to_string());
        let name = if from == to { from } else { format!("{from}-{to}") };
        if existing.contains(&name) {
            continue;
        }
        let current: erp_accounts_core::FiscalYear = document::get(ctx, text(year, "name"))?;
        let companies: Vec<Value> = current
            .companies
            .iter()
            .map(|c| json!({"company": c.company}))
            .collect();
        let mut next: erp_accounts_core::FiscalYear = serde_json::from_value(json!({
            "year": name, "year_start_date": start.to_string(), "year_end_date": next_end.to_string(),
            "disabled": i32::from(flag(year, "disabled")), "companies": companies, "auto_created": 1,
        }))?;
        let ignore = ctx.flags.ignore_permissions;
        ctx.flags.ignore_permissions = true;
        let inserted = document::insert(ctx, &mut next);
        ctx.flags.ignore_permissions = ignore;
        inserted?;
        existing.push(name);
    }
    Ok(())
}

/// `create_err_and_its_journals`: revaluasi hari ini beserta Journal Entry-nya.
fn revaluate(ctx: &mut Ctx<'_>, company: &Row) -> Result<()> {
    let today = ctx.now().date().to_string();
    let mut revaluation: ExchangeRateRevaluation = serde_json::from_value(json!({
        "company": text(company, "name"), "posting_date": today, "rounding_loss_allowance": 0,
    }))?;
    revaluation.accounts = get_accounts_data(ctx, &revaluation)?;
    if revaluation.accounts.is_empty() {
        return Ok(());
    }
    document::insert(ctx, &mut revaluation)?;
    document::submit(ctx, &mut revaluation)?;
    let (revalued, zeroed) = make_jv_entries(ctx, &revaluation.base.name)?;
    if flag(company, "submit_err_jv") {
        for name in [revalued, zeroed].into_iter().flatten() {
            let mut journal: JournalEntry = document::get(ctx, &name)?;
            document::submit(ctx, &mut journal)?;
        }
    }
    Ok(())
}

/// Semua Company dengan revaluasi otomatis pada frekuensi ini; kegagalan satu Company tidak menghentikan yang
/// lain (error pertama dikembalikan di akhir).
fn revaluate_companies(ctx: &mut Ctx<'_>, frequency: &str) -> Result<()> {
    if !ctx.registry.has("Company") {
        return Ok(());
    }
    let filters = [
        ("auto_exchange_rate_revaluation", Value::from(1)),
        ("auto_err_frequency", Value::from(frequency)),
    ];
    let mut failed = Ok(());
    for company in ctx.store.find("Company", &filters)? {
        let outcome = ctx.transaction(|ctx| revaluate(ctx, &company));
        if failed.is_ok() {
            failed = outcome;
        }
    }
    failed
}

pub fn revaluation_daily(ctx: &mut Ctx<'_>) -> Result<()> {
    revaluate_companies(ctx, "Daily")
}

pub fn revaluation_weekly(ctx: &mut Ctx<'_>) -> Result<()> {
    revaluate_companies(ctx, "Weekly")
}

pub fn revaluation_monthly(ctx: &mut Ctx<'_>) -> Result<()> {
    revaluate_companies(ctx, "Monthly")
}

pub fn register(reg: &mut Registry) {
    reg.scheduler_event(
        Frequency::DailyMaintenance,
        "erpnext.accounts.doctype.fiscal_year.fiscal_year.auto_create_fiscal_year",
        auto_create_fiscal_year,
    )
    .scheduler_event(
        Frequency::DailyMaintenance,
        "erpnext.accounts.utils.auto_create_exchange_rate_revaluation_daily",
        revaluation_daily,
    )
    .scheduler_event(
        Frequency::Weekly,
        "erpnext.accounts.utils.auto_create_exchange_rate_revaluation_weekly",
        revaluation_weekly,
    )
    .scheduler_event(
        Frequency::MonthlyLong,
        "erpnext.accounts.utils.auto_create_exchange_rate_revaluation_monthly",
        revaluation_monthly,
    );
}
