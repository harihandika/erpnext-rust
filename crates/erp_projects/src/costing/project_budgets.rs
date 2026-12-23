//! `costing/project_budgets.py` (PRJ-04-005): Budget yang dibuat dan ditampilkan di tab Budgets proyek.

use frappe_core::meta::chrono::{Datelike, Days, Months, NaiveDate};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result, resource};

use super::budgets::{CONTROL_STAGES, budget_control, budget_fields, rule_label};
use super::{check_access, float};
use crate::util::{company_currency, dec, find, get_row, int, text, throw};

const ACTIONS: [&str; 3] = ["Stop", "Warn", "Ignore"];

/// Tahap yang dicek mulai `check_from`.
fn check_from_stages(check_from: &str) -> Option<&'static [&'static str]> {
    match check_from {
        "Expense" => Some(&["Expense"]),
        "Purchase Order" => Some(&["Purchase Order", "Expense"]),
        "Material Request" => Some(&["Material Request", "Purchase Order", "Expense"]),
        _ => None,
    }
}

pub(crate) fn date_of(row: &Row, key: &str) -> Option<NaiveDate> {
    text(row, key)
        .get(..10)
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
}

/// Tahun fiskal aktif milik perusahaan (atau tanpa perusahaan), terlama dulu.
pub fn company_fiscal_years(ctx: &mut Ctx<'_>, company: &str) -> Result<Vec<Row>> {
    let links = find(ctx, "Fiscal Year Company", &[])?;
    let mut years = find(ctx, "Fiscal Year", &[])?;
    years.retain(|year| {
        let name = text(year, "name");
        let mut named = links.iter().filter(|l| text(l, "parent") == name).peekable();
        int(year, "disabled") == 0 && (named.peek().is_none() || named.any(|l| text(l, "company") == company))
    });
    years.sort_by(|a, b| text(a, "year_start_date").cmp(text(b, "year_start_date")));
    Ok(years)
}

/// Indeks tahun yang memuat `date`; sebelum yang pertama memakai yang pertama, sesudahnya yang terakhir.
pub(crate) fn year_containing(years: &[Row], date: NaiveDate) -> usize {
    let inside = years.iter().position(|y| {
        date_of(y, "year_start_date").is_some_and(|s| s <= date)
            && date_of(y, "year_end_date").is_some_and(|e| date <= e)
    });
    match inside {
        Some(i) => i,
        None if years
            .first()
            .and_then(|y| date_of(y, "year_start_date"))
            .is_some_and(|s| date < s) =>
        {
            0
        }
        None => years.len().saturating_sub(1),
    }
}

/// Tahun fiskal default budget proyek.
#[derive(Debug, Clone)]
pub struct BudgetYears {
    /// Tahun yang boleh dipilih.
    pub fiscal_years: Vec<String>,
    /// Tahun awal.
    pub from_fiscal_year: String,
    /// Tahun akhir.
    pub to_fiscal_year: String,
    /// Proyek berakhir sesudah tahun fiskal terakhir.
    pub capped: bool,
}

/// `BudgetYears.defaults`.
pub fn budget_years(ctx: &mut Ctx<'_>, project: &Row) -> Result<BudgetYears> {
    let company = text(project, "company").to_string();
    let years = company_fiscal_years(ctx, &company)?;
    if years.is_empty() {
        return throw(format!("Set up a Fiscal Year for {company} first"));
    }
    let start = date_of(project, "expected_start_date").unwrap_or_else(|| ctx.now().date());
    let end = date_of(project, "expected_end_date");
    let first = year_containing(&years, start);
    let last = end.map_or(first, |e| year_containing(&years, e)).max(first);
    let name = |i: usize| {
        years
            .get(i)
            .map(|y| text(y, "name").to_string())
            .unwrap_or_default()
    };
    let final_end = years.last().and_then(|y| date_of(y, "year_end_date"));
    Ok(BudgetYears {
        fiscal_years: (first..years.len()).map(name).collect(),
        from_fiscal_year: name(first),
        to_fiscal_year: name(last),
        capped: end.zip(final_end).is_some_and(|(e, f)| e > f),
    })
}

/// `get_budget_periods` Budget: `(awal, akhir)` tiap periode distribusi.
pub fn periods(start: NaiveDate, end: NaiveDate, frequency: &str) -> Vec<(NaiveDate, NaiveDate)> {
    let step = match frequency {
        "Quarterly" => 3,
        "Half-Yearly" => 6,
        "Yearly" => 12,
        _ => 1,
    };
    let mut out = Vec::new();
    let mut current = start;
    while current <= end {
        let first = current.with_day(1).unwrap_or(current);
        let Some(next) = first.checked_add_months(Months::new(step)) else {
            break;
        };
        let last = next.checked_sub_days(Days::new(1)).unwrap_or(next).min(end);
        out.push((first, last));
        current = next;
    }
    out
}

/// `get_budget_defaults`.
pub fn get_budget_defaults(ctx: &mut Ctx<'_>, name: &str) -> Result<Value> {
    let project = check_access(ctx, name)?;
    let years = budget_years(ctx, &project)?;
    Ok(
        json!({"fiscal_years": years.fiscal_years, "from_fiscal_year": years.from_fiscal_year,
        "to_fiscal_year": years.to_fiscal_year, "capped": years.capped}),
    )
}

/// Tahun awal dan akhir: yang diberikan, atau default.
fn year_range(
    ctx: &mut Ctx<'_>,
    project: &Row,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<(String, String)> {
    let from = from.filter(|v| !v.is_empty());
    let to = to.filter(|v| !v.is_empty());
    if let (Some(from), Some(to)) = (from, to) {
        return Ok((from.to_string(), to.to_string()));
    }
    let defaults = budget_years(ctx, project)?;
    Ok((
        from.map_or(defaults.from_fiscal_year, str::to_string),
        to.map_or(defaults.to_fiscal_year, str::to_string),
    ))
}

/// `get_budget_periods`: periode distribusi, ditandai apakah proyek berjalan di dalamnya.
pub fn get_budget_periods(
    ctx: &mut Ctx<'_>,
    name: &str,
    split: &str,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<Vec<Value>> {
    let project = check_access(ctx, name)?;
    let (from, to) = year_range(ctx, &project, from, to)?;
    let start = get_row(ctx, "Fiscal Year", &from)?.and_then(|r| date_of(&r, "year_start_date"));
    let end = get_row(ctx, "Fiscal Year", &to)?.and_then(|r| date_of(&r, "year_end_date"));
    let (Some(start), Some(end)) = (start, end) else {
        return throw("Set up a Fiscal Year first");
    };
    if start > end {
        return throw("From Fiscal Year cannot be greater than To Fiscal Year");
    }
    let expected_start = date_of(&project, "expected_start_date");
    let expected_end = date_of(&project, "expected_end_date");
    Ok(periods(start, end, split)
        .into_iter()
        .map(|(first, last)| {
            let in_project = match (expected_start, expected_end) {
                (Some(s), Some(e)) => first <= e && last >= s,
                _ => true,
            };
            json!({"start_date": first, "end_date": last, "in_project": in_project})
        })
        .collect())
}

/// `get_project_budgets`: Budget proyek yang boleh dibaca, semua status, terbaru dulu.
pub fn get_project_budgets(ctx: &mut Ctx<'_>, name: &str) -> Result<Value> {
    let project = check_access(ctx, name)?;
    let currency = company_currency(ctx, text(&project, "company"))?;
    let mut fields = budget_fields();
    fields.extend([
        "from_fiscal_year",
        "to_fiscal_year",
        "distribution_frequency",
        "docstatus",
    ]);
    let list = ListQuery::filtered(vec![
        Filter::eq("budget_against", "Project"),
        Filter::eq("project", name),
    ])
    .fields(&fields)
    .order_by("creation desc");
    let mut budgets = Vec::new();
    for row in query::get_list(ctx, "Budget", &list)? {
        let account = text(&row, "account").to_string();
        let account_name = get_row(ctx, "Account", &account)?
            .map(|a| text(&a, "account_name").to_string())
            .unwrap_or_default();
        let control = budget_control(&row);
        let status = match int(&row, "docstatus") {
            0 => "Draft",
            1 => "Active",
            _ => "Cancelled",
        };
        budgets.push(json!({
            "name": text(&row, "name"),
            "account": account,
            "account_name": account_name,
            "amount": float(dec(&row, "budget_amount")),
            "from_fiscal_year": text(&row, "from_fiscal_year"),
            "to_fiscal_year": text(&row, "to_fiscal_year"),
            "split": text(&row, "distribution_frequency"),
            "control": control.map(|(stage, action)| json!({"stage": stage, "action": action})),
            "rule": rule_label(control),
            "status": status,
        }));
    }
    Ok(json!({"currency": currency, "budgets": budgets}))
}

/// Argumen `create_project_budget`.
#[derive(Debug, Default, Clone)]
pub struct NewBudget {
    /// Akun.
    pub account: String,
    /// Jumlah budget.
    pub amount: f64,
    /// Aksi bila terlampaui: Stop, Warn, atau Ignore.
    pub action: String,
    /// Tahap awal pengecekan.
    pub check_from: String,
    /// Frekuensi distribusi (kosong: Monthly).
    pub split: String,
    /// Jumlah per periode; kosong dibagi rata.
    pub period_amounts: Vec<f64>,
    /// Tahun fiskal awal.
    pub from_fiscal_year: Option<String>,
    /// Tahun fiskal akhir.
    pub to_fiscal_year: Option<String>,
}

/// `create_project_budget`: buat dan submit Budget proyek; mengembalikan namanya.
pub fn create_project_budget(ctx: &mut Ctx<'_>, name: &str, args: &NewBudget) -> Result<String> {
    let project = check_access(ctx, name)?;
    let Some(stages) =
        check_from_stages(&args.check_from).filter(|_| ACTIONS.contains(&args.action.as_str()))
    else {
        return throw("Choose what happens when spending goes over, and where it is checked");
    };
    let (from, to) = year_range(
        ctx,
        &project,
        args.from_fiscal_year.as_deref(),
        args.to_fiscal_year.as_deref(),
    )?;
    let split = if args.split.is_empty() {
        "Monthly"
    } else {
        args.split.as_str()
    };
    let mut doc = Row::new();
    for (key, value) in [
        ("budget_against", Value::from("Project")),
        ("project", Value::from(name)),
        ("company", Value::from(text(&project, "company"))),
        ("from_fiscal_year", Value::from(from)),
        ("to_fiscal_year", Value::from(to)),
        ("distribution_frequency", Value::from(split)),
        ("account", Value::from(args.account.as_str())),
        ("budget_amount", json!(args.amount)),
        ("distribute_equally", Value::from(1)),
    ] {
        doc.insert(key.into(), value);
    }
    for (stage, applies, annual, monthly) in CONTROL_STAGES {
        let checked = stages.contains(&stage);
        doc.insert(applies.into(), Value::from(i64::from(checked)));
        if checked {
            doc.insert(annual.into(), Value::from(args.action.as_str()));
            doc.insert(monthly.into(), Value::from("Ignore"));
        }
    }
    let created = resource::create_doc(ctx, "Budget", doc)?;
    let budget = text(&created, "name").to_string();
    if !args.period_amounts.is_empty() {
        let mut rows = created
            .get("budget_distribution")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if rows.len() != args.period_amounts.len() {
            return throw(format!("Enter an amount for each of the {} periods", rows.len()));
        }
        for (row, amount) in rows.iter_mut().zip(&args.period_amounts) {
            if let Some(row) = row.as_object_mut() {
                row.remove("doctype");
                row.insert("amount".into(), json!(amount));
                let percent = if args.amount == 0.0 {
                    0.0
                } else {
                    amount * 100.0 / args.amount
                };
                row.insert("percent".into(), json!(percent));
            }
        }
        let mut data = Row::new();
        data.insert("distribute_equally".into(), Value::from(0));
        data.insert("budget_distribution".into(), Value::Array(rows));
        resource::update_doc(ctx, "Budget", &budget, data)?;
    }
    let mut data = Row::new();
    data.insert("docstatus".into(), Value::from(1));
    resource::update_doc(ctx, "Budget", &budget, data)?;
    Ok(budget)
}
