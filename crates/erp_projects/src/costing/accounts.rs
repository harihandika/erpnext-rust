//! `costing/accounts.py` (PRJ-04-002): tampilan Accounts tab Costing, ledger, komitmen, dan Budget proyek per
//! akun untuk tahun fiskal berjalan.

use std::collections::{BTreeMap, BTreeSet};

use frappe_core::meta::chrono::{Datelike, Months, NaiveDate};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::permissions::Perm;
use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Result};

use super::budgets::{ByMonth, Spend, account_status, budget_fields, budget_summary};
use super::project_budgets::{company_fiscal_years, date_of, year_containing};
use super::summary::month_range;
use super::{can, check_access, float, readable_names};
use crate::util::{company_currency, dec, find, int, text, throw};

const LEDGER_FIELDS: [&str; 7] = [
    "name",
    "posting_date",
    "voucher_type",
    "voucher_no",
    "account",
    "debit",
    "credit",
];

struct FiscalYear {
    name: String,
    start: NaiveDate,
    end: NaiveDate,
}

fn current_fiscal_year(ctx: &mut Ctx<'_>, company: &str) -> Result<FiscalYear> {
    let today = ctx.now().date();
    let years = company_fiscal_years(ctx, company)?;
    let year = years.get(year_containing(&years, today));
    let found = year.and_then(|y| {
        let start = date_of(y, "year_start_date")?;
        let end = date_of(y, "year_end_date")?;
        (start <= today && today <= end).then(|| FiscalYear {
            name: text(y, "name").to_string(),
            start,
            end,
        })
    });
    match found {
        Some(year) => Ok(year),
        None => throw(format!("Date {today} is not in any active Fiscal Year")),
    }
}

fn require_ledger(ctx: &mut Ctx<'_>) -> Result<()> {
    if can(ctx, "GL Entry", Perm::Read)? {
        return Ok(());
    }
    Err(Error::PermissionDenied("No permission for GL Entry".into()))
}

/// `get_ledger_entries`: satu halaman GL Entry laba rugi proyek pada tahun fiskal berjalan, terbaru dulu.
pub fn get_ledger_entries(
    ctx: &mut Ctx<'_>,
    name: &str,
    root_type: Option<&str>,
    start: usize,
    page_length: usize,
) -> Result<Vec<Row>> {
    let project = check_access(ctx, name)?;
    require_ledger(ctx)?;
    let company = text(&project, "company").to_string();
    let year = current_fiscal_year(ctx, &company)?;
    let mut account_filters = vec![
        ("company", Value::from(company.as_str())),
        ("report_type", Value::from("Profit and Loss")),
    ];
    if let Some(root) = root_type.filter(|r| !r.is_empty()) {
        account_filters.push(("root_type", Value::from(root)));
    }
    let accounts: Vec<Value> = find(ctx, "Account", &account_filters)?
        .iter()
        .map(|a| Value::from(text(a, "name")))
        .collect();
    let mut list = ListQuery::filtered(vec![
        Filter::eq("project", name),
        Filter::eq("company", company.as_str()),
        Filter::eq("is_cancelled", 0),
        Filter::new(
            "posting_date",
            "between",
            json!([year.start.to_string(), year.end.to_string()]),
        ),
        Filter::new("account", "in", Value::Array(accounts)),
    ])
    .fields(&LEDGER_FIELDS)
    .order_by("posting_date desc, creation desc");
    list.limit_start = start;
    list.limit = Some(page_length);
    query::get_list(ctx, "GL Entry", &list)
}

/// GL Entry proyek yang boleh dibaca pengguna (semua periode).
fn ledger(ctx: &mut Ctx<'_>, name: &str, company: &str) -> Result<Vec<Row>> {
    let list = ListQuery::filtered(vec![
        Filter::eq("project", name),
        Filter::eq("company", company),
        Filter::eq("is_cancelled", 0),
    ])
    .fields(&LEDGER_FIELDS);
    query::get_list(ctx, "GL Entry", &list)
}

/// Komitmen per akun beban dari order atau permintaan yang boleh dibaca.
fn committed(
    ctx: &mut Ctx<'_>,
    project: &str,
    parent: &str,
    child: &str,
    year: &FiscalYear,
    open: fn(&Row) -> bool,
    amount: fn(&Row, &Row) -> f64,
) -> Result<BTreeMap<String, f64>> {
    let allowed = readable_names(ctx, parent)?;
    let mut out = BTreeMap::new();
    for item in find(ctx, child, &[("project", Value::from(project))])? {
        let name = text(&item, "parent");
        if !allowed.contains(name) {
            continue;
        }
        let Some(doc) = crate::util::get_row(ctx, parent, name)? else {
            continue;
        };
        let dated = date_of(&doc, "transaction_date").is_some_and(|d| d >= year.start && d <= year.end);
        if int(&doc, "docstatus") != 1 || !dated || !open(&doc) {
            continue;
        }
        let value = amount(&doc, &item);
        if value != 0.0 {
            *out.entry(text(&item, "expense_account").to_string())
                .or_insert(0.0) += value;
        }
    }
    Ok(out)
}

/// Bagian net item Purchase Order yang belum ditagih.
fn unbilled_order(order: &Row, item: &Row) -> f64 {
    let total = float(dec(item, "amount"));
    let billed = float(dec(item, "billed_amt"));
    if int(item, "closed") != 0 || total <= billed {
        return 0.0;
    }
    let unbilled = total - billed;
    if total == 0.0 {
        let set = order.get("conversion_rate").is_some_and(|v| !v.is_null());
        let rate = if set {
            float(dec(order, "conversion_rate"))
        } else {
            1.0
        };
        unbilled * rate
    } else {
        unbilled * float(dec(item, "base_net_amount")) / total
    }
}

/// Jumlah Material Request yang belum dipesan.
fn unordered_request(_request: &Row, item: &Row) -> f64 {
    let pending = float(dec(item, "stock_qty")) - float(dec(item, "ordered_qty"));
    let factor = float(dec(item, "conversion_factor"));
    if pending <= 0.0 || factor == 0.0 {
        return 0.0;
    }
    pending * float(dec(item, "rate")) / factor
}

fn open_order(order: &Row) -> bool {
    text(order, "status") != "Closed"
}

fn open_request(request: &Row) -> bool {
    text(request, "material_request_type") == "Purchase" && text(request, "status") != "Stopped"
}

/// Budget tersubmit per akun yang berlaku hari ini, beserta distribusi bulanannya.
fn budgets(ctx: &mut Ctx<'_>, project: &str, company: &str) -> Result<BTreeMap<String, (Row, ByMonth)>> {
    let today = ctx.now().date().to_string();
    let list = ListQuery::filtered(vec![
        Filter::eq("budget_against", "Project"),
        Filter::eq("project", project),
        Filter::eq("company", company),
        Filter::eq("docstatus", 1),
        Filter::new("budget_start_date", "<=", today.as_str()),
        Filter::new("budget_end_date", ">=", today.as_str()),
    ])
    .fields(&budget_fields());
    let mut out = BTreeMap::new();
    for budget in query::get_list(ctx, "Budget", &list)? {
        let mut months = ByMonth::new();
        for row in find(
            ctx,
            "Budget Distribution",
            &[("parent", Value::from(text(&budget, "name")))],
        )? {
            let month = text(&row, "start_date").get(..7).unwrap_or("").to_string();
            *months.entry(month).or_insert(0.0) += float(dec(&row, "amount"));
        }
        out.insert(text(&budget, "account").to_string(), (budget, months));
    }
    Ok(out)
}

fn net(entry: &Row) -> f64 {
    float(dec(entry, "debit") - dec(entry, "credit"))
}

/// `get_project_accounts`.
pub fn get_project_accounts(ctx: &mut Ctx<'_>, name: &str) -> Result<Value> {
    let project = check_access(ctx, name)?;
    require_ledger(ctx)?;
    let company = text(&project, "company").to_string();
    let year = current_fiscal_year(ctx, &company)?;
    let currency = company_currency(ctx, &company)?;
    let can_read_budgets = can(ctx, "Budget", Perm::Read)?;
    let budgets = if can_read_budgets {
        budgets(ctx, name, &company)?
    } else {
        BTreeMap::new()
    };
    let entries = ledger(ctx, name, &company)?;
    let today = ctx.now().date();

    let mut totals: BTreeMap<String, (f64, i64)> = BTreeMap::new();
    let mut by_month: BTreeMap<(String, String), f64> = BTreeMap::new();
    for entry in &entries {
        let Some(date) = date_of(entry, "posting_date") else {
            continue;
        };
        if date < year.start || date > year.end {
            continue;
        }
        let account = text(entry, "account").to_string();
        let total = totals.entry(account.clone()).or_insert((0.0, 0));
        total.0 += net(entry);
        total.1 += 1;
        *by_month
            .entry((account, date.format("%Y-%m").to_string()))
            .or_insert(0.0) += net(entry);
    }
    let ordered = committed(
        ctx,
        name,
        "Purchase Order",
        "Purchase Order Item",
        &year,
        open_order,
        unbilled_order,
    )?;
    let requested = committed(
        ctx,
        name,
        "Material Request",
        "Material Request Item",
        &year,
        open_request,
        unordered_request,
    )?;

    let names: BTreeSet<&String> = totals
        .keys()
        .chain(budgets.keys())
        .chain(ordered.keys())
        .chain(requested.keys())
        .filter(|n| !n.is_empty())
        .collect();
    let accounts = if names.is_empty() {
        Vec::new()
    } else {
        let names = names.iter().map(|n| Value::from(n.as_str())).collect();
        let list = ListQuery::filtered(vec![
            Filter::new("name", "in", Value::Array(names)),
            Filter::eq("report_type", "Profit and Loss"),
        ])
        .fields(&["name", "account_name", "root_type"])
        .order_by("root_type desc, account_name");
        query::get_list(ctx, "Account", &list)?
    };

    // Akhir bulan ini, untuk realisasi budget "sampai saat ini".
    let month_end = today
        .with_day(1)
        .and_then(|d| d.checked_add_months(Months::new(1)))
        .and_then(|d| d.pred_opt())
        .unwrap_or(today);
    let mut rows = Vec::new();
    for account in &accounts {
        let account_name = text(account, "name");
        let root = text(account, "root_type");
        let sign = if root == "Income" { -1.0 } else { 1.0 };
        let expense = root == "Expense";
        let (balance, count) = totals.get(account_name).copied().unwrap_or((0.0, 0));
        let budget = budgets.get(account_name);
        let mut spend = Spend {
            actual: sign * balance,
            ..Spend::default()
        };
        if expense {
            spend.ordered = ordered.get(account_name).copied().unwrap_or(0.0);
            spend.requested = requested.get(account_name).copied().unwrap_or(0.0);
        }
        if let Some((budget, _)) = budget {
            let start = date_of(budget, "budget_start_date");
            let end = date_of(budget, "budget_end_date");
            for entry in entries.iter().filter(|e| text(e, "account") == account_name) {
                let date = date_of(entry, "posting_date");
                if date.is_none() || date < start || date > end {
                    continue;
                }
                spend.spent += net(entry);
                if date.is_some_and(|d| d <= month_end) {
                    spend.spent_to_date += net(entry);
                }
            }
        }
        let status = expense.then(|| account_status(budget.map(|(b, m)| (b, m)), &spend, today));
        rows.push(json!({
            "account": account_name,
            "account_name": text(account, "account_name"),
            "root_type": root,
            "actual": spend.actual,
            "entries": count,
            "committed": spend.ordered + spend.requested,
            "budget": budget.map(|(b, _)| budget_summary(b, &spend)),
            "status": status,
        }));
    }

    // Beban dan budget beban terakumulasi per bulan; dengan budget, hanya akun yang berbudget.
    let mut expense: BTreeSet<&str> = accounts
        .iter()
        .filter(|a| text(a, "root_type") == "Expense")
        .map(|a| text(a, "name"))
        .collect();
    if !budgets.is_empty() {
        expense.retain(|a| budgets.contains_key(*a));
    }
    let first = year.start.format("%Y-%m").to_string();
    let last = today.min(year.end).format("%Y-%m").to_string();
    let (mut actual, mut planned) = (0.0, 0.0);
    let mut monthly = Vec::new();
    for month in month_range(&first, &last) {
        for account in &expense {
            actual += by_month
                .get(&((*account).to_string(), month.clone()))
                .copied()
                .unwrap_or(0.0);
            planned += budgets
                .get(*account)
                .and_then(|(_, m)| m.get(&month))
                .copied()
                .unwrap_or(0.0);
        }
        let budget = (!budgets.is_empty()).then_some(planned);
        monthly.push(json!({"month": month, "actual": actual, "budget": budget}));
    }

    let manage = can(ctx, "Budget", Perm::Create)? && can(ctx, "Budget", Perm::Submit)?;
    Ok(json!({
        "project": name,
        "company": company,
        "currency": currency,
        "fiscal_year": year.name,
        "from_date": year.start,
        "to_date": year.end,
        "access": {"budgets": can_read_budgets, "manage_budgets": manage},
        "reports": [],
        "rows": rows,
        "monthly": monthly,
    }))
}
