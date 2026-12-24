//! Sales Invoice Trends (ACC-07-045) dan Purchase Invoice Trends (ACC-07-042): port `controllers/trends.py`
//! untuk kedua faktur.
//!
//! Belum: default company dari default pengguna.

use std::collections::{BTreeMap, HashMap};

use frappe_core::meta::chrono::{Datelike, Duration, Months, NaiveDate};
use frappe_core::meta::serde_json::Value;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use erp_accounts_core::controllers::get_fiscal_year;

use super::ledger::{column, visible};
use super::{date, get, list, num, number, throw};

struct Spec {
    invoice: &'static str,
    item: &'static str,
    sales: bool,
}

/// Kuantitas dan nilai per periode; `None` bila tidak ada baris pada periode itu. Elemen terakhir = total.
type Sums = Vec<Option<(f64, f64)>>;

fn add(sums: &mut Sums, periods: &[(NaiveDate, NaiveDate)], day: NaiveDate, qty: f64, amount: f64) {
    let last = sums.len() - 1;
    for (i, slot) in sums.iter_mut().enumerate() {
        if i == last || periods.get(i).is_some_and(|(s, e)| day >= *s && day <= *e) {
            let value = slot.get_or_insert((0.0, 0.0));
            value.0 += qty;
            value.1 += amount;
        }
    }
}

/// `get_period_date_ranges`.
fn ranges(start: NaiveDate, end: NaiveDate, months: u32) -> Vec<(NaiveDate, NaiveDate)> {
    let mut out = Vec::new();
    let mut from = start;
    for _ in 0..(12 / months) {
        let to = from
            .checked_add_months(Months::new(months))
            .map_or(end, |d| d - Duration::days(1))
            .min(end);
        out.push((from, to));
        if to == end {
            break;
        }
        from = to + Duration::days(1);
    }
    out
}

fn month(day: NaiveDate) -> &'static str {
    const NAMES: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    NAMES[(day.month0() as usize).min(11)]
}

pub fn sales_invoice_trends(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    execute(
        ctx,
        filters,
        &Spec {
            invoice: "Sales Invoice",
            item: "Sales Invoice Item",
            sales: true,
        },
    )
}

pub fn purchase_invoice_trends(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    execute(
        ctx,
        filters,
        &Spec {
            invoice: "Purchase Invoice",
            item: "Purchase Invoice Item",
            sales: false,
        },
    )
}

/// Nama -> baris master.
fn master(ctx: &mut Ctx<'_>, doctype: &str) -> Result<HashMap<String, Row>> {
    if !ctx.registry.has(doctype) {
        return Ok(HashMap::new());
    }
    Ok(ctx
        .store
        .find(doctype, &[])?
        .into_iter()
        .map(|r| (get(&r, "name").to_string(), r))
        .collect())
}

fn execute(ctx: &mut Ctx<'_>, filters: &Row, spec: &Spec) -> Result<ReportResult> {
    let company = get(filters, "company").to_string();
    let fiscal_year = match get(filters, "fiscal_year") {
        "" => {
            let today = ctx.now().date();
            get_fiscal_year(ctx, today, Some(company.as_str()).filter(|c| !c.is_empty()))?.0
        }
        year => year.to_string(),
    };
    let based_on = get(filters, "based_on");
    let group_by = get(filters, "group_by");
    let period = get(filters, "period");
    for (label, value) in [
        ("Based On", based_on),
        ("Period", period),
        ("Company", company.as_str()),
    ] {
        if value.is_empty() {
            return throw(format!("{label} is mandatory"));
        }
    }
    let Some(year) = frappe_core::store::get(ctx.store, "Fiscal Year", &fiscal_year)? else {
        return throw(format!("Fiscal Year {fiscal_year} does not exist"));
    };
    if based_on == group_by {
        return throw("'Based On' and 'Group By' can not be the same");
    }
    let by_date = get(filters, "period_based_on");
    if !matches!(by_date, "" | "bill_date" | "posting_date") {
        return throw("Period based On can be either Posting Date or Billing Date.");
    }
    let (Some(start), Some(end)) = (date(&year, "year_start_date"), date(&year, "year_end_date")) else {
        return throw(format!("Fiscal Year {fiscal_year} has no dates"));
    };
    let months = match period {
        "Monthly" => 1,
        "Quarterly" => 3,
        "Half-Yearly" => 6,
        _ => 12,
    };
    let periods = if period == "Yearly" {
        Vec::new()
    } else {
        ranges(start, end, months)
    };

    // kolom based-on (tanpa currency) dan master yang digabung
    let link = |f: &str, label: &str, options: &str| column(f, label, "Link", options, 120);
    let data = |f: &str, label: &str| column(f, label, "Data", "", 120);
    let mut columns: Vec<Column> = match based_on {
        "Item" => vec![link("item", "Item", "Item"), data("item_name", "Item Name")],
        "Item Group" => vec![link("item_group", "Item Group", "Item Group")],
        "Customer" if spec.sales => vec![
            link("customer", "Customer", "Customer"),
            data("customer_name", "Customer Name"),
            link("territory", "Territory", "Territory"),
        ],
        "Customer Group" if spec.sales => vec![link("customer_group", "Customer Group", "Customer Group")],
        "Territory" if spec.sales => vec![link("territory", "Territory", "Territory")],
        "Supplier" if !spec.sales => vec![
            link("supplier", "Supplier", "Supplier"),
            data("supplier_name", "Supplier Name"),
            link("supplier_group", "Supplier Group", "Supplier Group"),
        ],
        "Supplier Group" if !spec.sales => {
            vec![link("supplier_group", "Supplier Group", "Supplier Group")]
        }
        "Project" => vec![link("project", "Project", "Project")],
        other => return throw(format!("Invalid value {other} for 'Based On'")),
    };
    let keys: Vec<String> = columns.iter().map(|c| c.fieldname.clone()).collect();
    columns.push(link("currency", "Currency", "Currency"));
    let group_key = group_by.to_ascii_lowercase().replace(' ', "_");
    if !group_by.is_empty() {
        columns.push(link(&group_key, group_by, group_by));
    }
    let mut amounts = Vec::new();
    let mut pair = |columns: &mut Vec<Column>, label: String| {
        for (suffix, kind, options) in [("Qty", "Float", ""), ("Amt", "Currency", "currency")] {
            let title = format!("{label} ({suffix})");
            let field = title.to_lowercase().replace(' ', "_");
            amounts.push(field.clone());
            columns.push(column(&field, &title, kind, options, 120));
        }
    };
    if period == "Yearly" {
        pair(&mut columns, fiscal_year.clone());
    } else {
        for (from, to) in &periods {
            let label = if period == "Monthly" {
                month(*from).to_string()
            } else {
                format!("{}-{}", month(*from), month(*to))
            };
            pair(&mut columns, label);
        }
    }
    for (field, label, kind, options) in [
        ("total(qty)", "Total(Qty)", "Float", ""),
        ("total(amt)", "Total(Amt)", "Currency", "currency"),
    ] {
        amounts.push(field.to_string());
        columns.push(column(field, label, kind, options, 120));
    }

    let currency = frappe_core::store::get(ctx.store, "Company", &company)?
        .map(|r| get(&r, "default_currency").to_string())
        .unwrap_or_default();
    let found = ctx.store.find(spec.invoice, &[("docstatus", Value::from(1))])?;
    let invoices: HashMap<String, Row> = visible(ctx, spec.invoice, found)?
        .into_iter()
        .filter(|r| get(r, "company") == company)
        .map(|r| (get(&r, "name").to_string(), r))
        .collect();
    let item_master = master(ctx, "Item")?;
    let party_master = master(ctx, if spec.sales { "Customer" } else { "Supplier" })?;
    let wanted = list(filters, "item_code");
    // jumlah kolom periode: tiap periode ditambah total; laporan tahunan punya satu periode setahun penuh
    let periods = if period == "Yearly" {
        vec![(start, end)]
    } else {
        periods
    };

    let mut groups: BTreeMap<Vec<String>, Sums> = BTreeMap::new();
    let mut details: BTreeMap<(String, String), Sums> = BTreeMap::new();
    for line in ctx
        .store
        .find(spec.item, &[("parenttype", Value::from(spec.invoice))])?
    {
        let Some(invoice) = invoices.get(get(&line, "parent")) else {
            continue;
        };
        let day = if by_date == "bill_date" {
            date(invoice, "bill_date").or_else(|| date(invoice, "posting_date"))
        } else {
            date(invoice, "posting_date")
        };
        let Some(day) = day.filter(|d| *d >= start && *d <= end) else {
            continue;
        };
        let code = get(&line, "item_code");
        if !wanted.is_empty() && !wanted.iter().any(|w| w == code) {
            continue;
        }
        let values: Vec<String> = match based_on {
            "Item" => {
                let Some(item) = item_master.get(code) else {
                    continue;
                };
                vec![code.to_string(), get(item, "item_name").to_string()]
            }
            "Item Group" => vec![get(&line, "item_group").to_string()],
            "Customer" => {
                let Some(party) = party_master.get(get(invoice, "customer")) else {
                    continue;
                };
                [
                    get(invoice, "customer"),
                    get(party, "customer_name"),
                    get(party, "territory"),
                ]
                .map(str::to_string)
                .to_vec()
            }
            "Supplier" => {
                let Some(party) = party_master.get(get(invoice, "supplier")) else {
                    continue;
                };
                [
                    get(invoice, "supplier"),
                    get(party, "supplier_name"),
                    get(party, "supplier_group"),
                ]
                .map(str::to_string)
                .to_vec()
            }
            "Supplier Group" => {
                let Some(party) = party_master.get(get(invoice, "supplier")) else {
                    continue;
                };
                vec![get(party, "supplier_group").to_string()]
            }
            "Project" => {
                let project = get(if spec.sales { invoice } else { &line }, "project");
                if project.is_empty() {
                    continue;
                }
                vec![project.to_string()]
            }
            field => vec![get(invoice, &field.to_ascii_lowercase().replace(' ', "_")).to_string()],
        };
        let (qty, amount) = (num(&line, "stock_qty"), num(&line, "base_net_amount"));
        let empty = || vec![None; periods.len() + 1];
        let selected = match group_by {
            "Item" => code,
            "Customer" => get(invoice, "customer"),
            "Supplier" => get(invoice, "supplier"),
            _ => "",
        };
        if !selected.is_empty() && !values[0].is_empty() {
            let sums = details
                .entry((values[0].clone(), selected.to_string()))
                .or_insert_with(empty);
            add(sums, &periods, day, qty, amount);
        }
        add(
            groups.entry(values).or_insert_with(empty),
            &periods,
            day,
            qty,
            amount,
        );
    }

    let fill = |row: &mut Row, sums: &Sums| {
        for (i, slot) in sums.iter().enumerate() {
            let (qty, amount) = slot.map_or((Value::Null, Value::Null), |(q, a)| (number(q), number(a)));
            if let (Some(q), Some(a)) = (amounts.get(2 * i), amounts.get(2 * i + 1)) {
                row.insert(q.clone(), qty);
                row.insert(a.clone(), amount);
            }
        }
    };
    let mut totals: Vec<f64> = vec![0.0; amounts.len()];
    let mut result = Vec::new();
    for (values, sums) in &groups {
        let mut row = Row::new();
        for (key, value) in keys.iter().zip(values) {
            row.insert(key.clone(), Value::from(value.as_str()));
        }
        row.insert("currency".into(), Value::from(currency.as_str()));
        if !group_by.is_empty() {
            row.insert(group_key.clone(), Value::from(""));
        }
        fill(&mut row, sums);
        for (total, field) in totals.iter_mut().zip(&amounts) {
            *total += num(&row, field);
        }
        result.push(row);
        if group_by.is_empty() {
            continue;
        }
        for ((_, selected), sums) in details.iter().filter(|((based, _), _)| *based == values[0]) {
            let mut row: Row = keys.iter().map(|k| (k.clone(), Value::from(""))).collect();
            row.insert("currency".into(), Value::from(currency.as_str()));
            row.insert(group_key.clone(), Value::from(selected.as_str()));
            fill(&mut row, sums);
            result.push(row);
        }
    }
    let mut total_row = Row::new();
    if let Some(first) = keys.first() {
        total_row.insert(first.clone(), Value::from("'Total'"));
    }
    for (total, field) in totals.iter().zip(&amounts) {
        total_row.insert(field.clone(), number(*total));
    }
    result.push(total_row);
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}
