//! `costing/project_costing.py` (PRJ-04-004): data tab Costing. Jumlah dalam mata uang perusahaan.

use std::collections::{BTreeMap, BTreeSet};

use frappe_core::meta::chrono::{Datelike, NaiveDate};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::permissions::{self, ADMINISTRATOR, Perm};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use super::{CONSUMPTION_VOUCHER_TYPES, Months, ProjectCostQueries, can, check_access, float, total};
use super::{billing, drivers};
use crate::util::{company_currency, dec, text};

const FORECAST_TOLERANCE: f64 = 5.0;
const RUNNING_STATUSES: [&str; 2] = ["Open", "On hold"];
const NEW_DOCTYPES: [&str; 3] = ["Timesheet", "Sales Order", "Sales Invoice"];

/// Yang boleh dibuka pengguna di balik total tab Costing.
#[derive(Debug, Default, Clone)]
pub struct Access {
    /// Timesheet.
    pub timesheets: bool,
    /// Purchase Invoice.
    pub purchases: bool,
    /// Sales Invoice.
    pub invoices: bool,
    /// Sales Order.
    pub sales_orders: bool,
    /// Tarif biaya Timesheet.
    pub labour: bool,
    /// Stock Entry dan Stock Ledger Entry.
    pub materials: bool,
    /// Expense Claim (HRMS).
    pub expenses: bool,
    /// GL Entry.
    pub ledger: bool,
    /// DocType yang boleh dibuat.
    pub create: BTreeMap<String, bool>,
}

impl Access {
    fn to_json(&self) -> Value {
        json!({"timesheets": self.timesheets, "purchases": self.purchases, "invoices": self.invoices,
            "sales_orders": self.sales_orders, "labour": self.labour, "materials": self.materials,
            "expenses": self.expenses, "ledger": self.ledger, "create": self.create})
    }
}

/// Tarif biaya berada di permlevel yang lebih tinggi daripada jam.
fn can_read_labour_cost(ctx: &mut Ctx<'_>) -> Result<bool> {
    if !can(ctx, "Timesheet", Perm::Read)? {
        return Ok(false);
    }
    if ctx.user == ADMINISTRATOR {
        return Ok(true);
    }
    let meta = ctx.doctype("Timesheet")?;
    let mut probe = Row::new();
    probe.insert("time_logs".into(), json!([{"costing_rate": 1}]));
    permissions::apply_fieldlevel_read_permissions(ctx, meta, &mut probe)?;
    Ok(probe
        .get("time_logs")
        .and_then(|v| v.get(0))
        .is_some_and(|r| r.get("costing_rate").is_some()))
}

/// `get_costing_access`.
pub fn get_costing_access(ctx: &mut Ctx<'_>) -> Result<Access> {
    let mut create = BTreeMap::new();
    for doctype in NEW_DOCTYPES {
        create.insert(doctype.to_string(), can(ctx, doctype, Perm::Create)?);
    }
    Ok(Access {
        timesheets: can(ctx, "Timesheet", Perm::Read)?,
        purchases: can(ctx, "Purchase Invoice", Perm::Read)?,
        invoices: can(ctx, "Sales Invoice", Perm::Read)?,
        sales_orders: can(ctx, "Sales Order", Perm::Read)?,
        labour: can_read_labour_cost(ctx)?,
        materials: can(ctx, "Stock Entry", Perm::Read)? && can(ctx, "Stock Ledger Entry", Perm::Read)?,
        expenses: can(ctx, "Expense Claim", Perm::Read)?,
        ledger: can(ctx, "GL Entry", Perm::Read)?,
        create,
    })
}

fn percent_of(amount: f64, whole: f64) -> Value {
    if whole == 0.0 {
        Value::Null
    } else {
        json!((amount * 1000.0 / whole).round() / 10.0)
    }
}

fn or_null(value: f64) -> Value {
    if value == 0.0 { Value::Null } else { json!(value) }
}

/// `CostingSummary`: biaya terhadap estimasi, tagihan terhadap kontrak, dan margin.
/// `sources` berisi jumlah tiap sumber biaya.
pub fn costing_summary(project: &Row, sources: &BTreeMap<String, f64>, billed: f64, contract: f64) -> Value {
    let cost: f64 = sources.values().sum();
    let estimate = float(dec(project, "estimated_costing"));
    let percent = float(dec(project, "percent_complete"));
    let status = text(project, "status");
    let forecast = if RUNNING_STATUSES.contains(&status) && percent > 0.0 && percent < 100.0 {
        cost * 100.0 / percent
    } else {
        cost
    };
    let health = if cost == 0.0 && billed == 0.0 {
        "empty"
    } else if estimate == 0.0 {
        "none"
    } else if cost > estimate {
        "over"
    } else if forecast > estimate * (100.0 + FORECAST_TOLERANCE) / 100.0 {
        "risk"
    } else {
        "ok"
    };
    let margin = billed - cost;
    let planned = if contract != 0.0 && estimate != 0.0 {
        json!(contract - estimate)
    } else {
        Value::Null
    };
    json!({
        "status": status,
        "percent_complete": (percent * 10.0).round() / 10.0,
        "sources": sources,
        "cost": cost,
        "estimate": or_null(estimate),
        "used_percent": percent_of(cost, estimate),
        "forecast": forecast,
        "variance": if estimate == 0.0 { Value::Null } else { json!(forecast - estimate) },
        "health": health,
        "contract": or_null(contract),
        "billed": billed,
        "billed_percent": percent_of(billed, contract),
        "margin": margin,
        "margin_percent": percent_of(margin, billed),
        "planned_margin": planned,
        "internal": text(project, "customer").is_empty() && contract == 0.0 && billed == 0.0,
    })
}

fn month_start(month: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d").ok()
}

/// Semua bulan `YYYY-MM` dari `first` sampai `last`.
pub fn month_range(first: &str, last: &str) -> Vec<String> {
    let (Some(mut month), Some(end)) = (month_start(first), month_start(last)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    while month <= end {
        out.push(month.format("%Y-%m").to_string());
        let (year, next) = if month.month() == 12 {
            (month.year() + 1, 1)
        } else {
            (month.year(), month.month() + 1)
        };
        let Some(date) = NaiveDate::from_ymd_opt(year, next, 1) else {
            break;
        };
        month = date;
    }
    out
}

fn monthly_rows(series: &[(&str, &Months)]) -> Vec<Value> {
    let months: BTreeSet<&String> = series
        .iter()
        .flat_map(|(_, m)| m.keys())
        .filter(|k| !k.is_empty())
        .collect();
    let (Some(first), Some(last)) = (months.first(), months.last()) else {
        return Vec::new();
    };
    month_range(first, last)
        .into_iter()
        .map(|month| {
            let mut row = Row::new();
            for (source, values) in series {
                let value = values.get(&month).copied().unwrap_or_default();
                row.insert((*source).to_string(), json!(float(value)));
            }
            row.insert("month".into(), Value::from(month));
            Value::Object(row)
        })
        .collect()
}

/// `get_project_costing`: semua angka dihitung dari dokumen saat diminta.
pub fn get_project_costing(ctx: &mut Ctx<'_>, name: &str) -> Result<Value> {
    let project = check_access(ctx, name)?;
    let queries = ProjectCostQueries::new(name);
    let access = get_costing_access(ctx)?;
    let currency = company_currency(ctx, text(&project, "company"))?;

    let labour = queries.labour_cost(ctx)?;
    let purchases = queries.purchase_cost(ctx)?;
    let materials = queries.material_cost(ctx)?;
    let billed = queries.billed_amount(ctx)?;
    let hours = queries.labour_hours(ctx)?;
    let contract = float(queries.sales_order_amount(ctx)?);
    let expenses = if ctx.registry.has("Expense Claim") {
        Some(queries.expense_claim_cost(ctx)?)
    } else {
        None
    };

    let mut series: Vec<(&str, &Months)> = vec![
        ("labour", &labour),
        ("purchases", &purchases),
        ("materials", &materials),
    ];
    if let Some(expenses) = &expenses {
        series.push(("expenses", expenses));
    }
    let sources: BTreeMap<String, f64> = series
        .iter()
        .map(|(k, m)| ((*k).to_string(), float(total(m))))
        .collect();
    let mut summary = costing_summary(&project, &sources, float(total(&billed)), contract);
    summary["hours"] = json!(float(total(&hours)));
    series.push(("billed", &billed));
    series.push(("hours", &hours));

    Ok(json!({
        "project": name,
        "currency": currency,
        "consumption_voucher_types": CONSUMPTION_VOUCHER_TYPES,
        "access": access.to_json(),
        "errors": {},
        "summary": summary,
        "monthly": monthly_rows(&series),
        "billing": billing::build(ctx, name, &access)?,
        "drivers": drivers::build(ctx, name, &access)?,
        "rate_gaps": drivers::rate_gaps(ctx, name, &access)?,
        "reports": [],
    }))
}

/// `get_project_invoices`: satu halaman faktur proyek.
pub fn get_project_invoices(ctx: &mut Ctx<'_>, name: &str, start: usize) -> Result<Vec<Row>> {
    check_access(ctx, name)?;
    let access = get_costing_access(ctx)?;
    Ok(
        billing::invoices(ctx, name, &access, start, Some(billing::INVOICE_PAGE))?
            .map(|(rows, _)| rows)
            .unwrap_or_default(),
    )
}
