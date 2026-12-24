//! Delivery Note Trends (STK-07-010) dan Purchase Receipt Trends (STK-07-030), port bagian
//! `controllers/trends.py` yang dipakai keduanya.

use std::collections::{BTreeMap, HashMap, HashSet};

use erp_accounts_core::controllers::get_fiscal_year;
use frappe_core::meta::chrono::{Datelike, Months, NaiveDate};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::permissions;
use frappe_core::report::{Column, Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

use super::inventory::date;
use super::{column, filter, flag, json_number, list, number, scrub, text};

/// Laporan di berkas ini.
pub const REPORTS: [Report; 2] = [
    Report {
        name: "Delivery Note Trends",
        ref_doctype: "Delivery Note",
        roles: &["Stock User", "Stock Manager", "Sales User", "Accounts User"],
        add_total_row: false,
        execute: delivery_note_trends,
    },
    Report {
        name: "Purchase Receipt Trends",
        ref_doctype: "Purchase Receipt",
        roles: &["Stock Manager", "Stock User", "Purchase User", "Accounts User"],
        add_total_row: false,
        execute: purchase_receipt_trends,
    },
];

fn delivery_note_trends(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    trends(ctx, filters, "Delivery Note", "Total Delivered Amount", None)
}

fn purchase_receipt_trends(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    trends(
        ctx,
        filters,
        "Purchase Receipt",
        "Total Received Amount",
        Some(json!(["#5e64ff"])),
    )
}

/// Dimensi `based_on`: kolom, dan nilai kelompoknya untuk tiap baris item.
struct Based {
    columns: Vec<Column>,
    kind: String,
}

fn based_on(kind: &str) -> Result<Based> {
    let link = |name: &str, label: &str, options: &str, width: u32| {
        column(name, label, "Link", Some(options), width)
    };
    let mut columns = match kind {
        "Item" => vec![
            link("item", "Item", "Item", 120),
            column("item_name", "Item Name", "Data", None, 120),
        ],
        "Item Group" => vec![link("item_group", "Item Group", "Item Group", 120)],
        "Customer" => vec![
            link("customer", "Customer", "Customer", 120),
            column("customer_name", "Customer Name", "Data", None, 120),
            link("territory", "Territory", "Territory", 120),
        ],
        "Customer Group" => vec![link("customer_group", "Customer Group", "Customer Group", 120)],
        "Supplier" => vec![
            link("supplier", "Supplier", "Supplier", 120),
            column("supplier_name", "Supplier Name", "Data", None, 120),
            link("supplier_group", "Supplier Group", "Supplier Group", 140),
        ],
        "Supplier Group" => vec![link("supplier_group", "Supplier Group", "Supplier Group", 140)],
        "Territory" => vec![link("territory", "Territory", "Territory", 120)],
        "Project" => vec![link("project", "Project", "Project", 120)],
        other => return Err(Error::validation(format!("Invalid Based On {other}"))),
    };
    columns.push(link("currency", "Currency", "Currency", 120));
    Ok(Based {
        columns,
        kind: kind.to_string(),
    })
}

/// Master yang dibaca sekali per nama.
#[derive(Default)]
struct Masters(HashMap<(&'static str, String), Option<Row>>);

impl Masters {
    fn get(&mut self, ctx: &mut Ctx<'_>, doctype: &'static str, name: &str) -> Result<Option<Row>> {
        let key = (doctype, name.to_string());
        if let Some(found) = self.0.get(&key) {
            return Ok(found.clone());
        }
        let found = store::get(ctx.store, doctype, name)?;
        self.0.insert(key, found.clone());
        Ok(found)
    }
}

/// Nilai kolom-kolom `based_on` sebuah baris; `None` bila baris gugur oleh inner join.
fn key_of(
    ctx: &mut Ctx<'_>,
    masters: &mut Masters,
    kind: &str,
    parent: &Row,
    item: &Row,
) -> Result<Option<Vec<String>>> {
    let own = |row: &Row, key: &str| text(row, key).to_string();
    Ok(match kind {
        "Item" => {
            let code = own(item, "item_code");
            masters
                .get(ctx, "Item", &code)?
                .map(|m| vec![code, own(&m, "item_name")])
        }
        "Item Group" => Some(vec![own(item, "item_group")]),
        "Customer" => {
            let customer = own(parent, "customer");
            masters
                .get(ctx, "Customer", &customer)?
                .map(|m| vec![customer, own(&m, "customer_name"), own(&m, "territory")])
        }
        "Customer Group" => Some(vec![own(parent, "customer_group")]),
        "Supplier" | "Supplier Group" => {
            let supplier = own(parent, "supplier");
            masters.get(ctx, "Supplier", &supplier)?.map(|m| {
                if kind == "Supplier" {
                    vec![supplier, own(&m, "supplier_name"), own(&m, "supplier_group")]
                } else {
                    vec![own(&m, "supplier_group")]
                }
            })
        }
        "Territory" => Some(vec![own(parent, "territory")]),
        _ => {
            let project = if text(parent, "doctype") == "Delivery Note" {
                own(parent, "project")
            } else {
                own(item, "project")
            };
            (!project.is_empty()).then(|| vec![project])
        }
    })
}

/// `get_period_date_ranges`.
fn period_ranges(period: &str, start: NaiveDate, end: NaiveDate) -> Result<Vec<(NaiveDate, NaiveDate)>> {
    let months = match period {
        "Monthly" => 1,
        "Quarterly" => 3,
        "Half-Yearly" => 6,
        "Yearly" => 12,
        other => return Err(Error::validation(format!("Invalid Period {other}"))),
    };
    let mut ranges = Vec::new();
    let mut from = start;
    for _ in 0..12 / months {
        let to = from
            .checked_add_months(Months::new(months))
            .and_then(|d| d.pred_opt())
            .map_or(end, |d| d.min(end));
        ranges.push((from, to));
        match to.succ_opt() {
            Some(next) if to < end => from = next,
            _ => break,
        }
    }
    Ok(ranges)
}

fn month(day: NaiveDate) -> &'static str {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    MONTHS[day.month0() as usize]
}

/// Jumlah (qty, nilai) per periode (`None` = tidak ada baris di periode itu) dan totalnya.
#[derive(Clone)]
struct Sums {
    periods: Vec<Option<(Decimal, Decimal)>>,
    total: (Decimal, Decimal),
}

impl Sums {
    fn new(periods: usize) -> Sums {
        Sums {
            periods: vec![None; periods],
            total: (Decimal::ZERO, Decimal::ZERO),
        }
    }

    fn add(&mut self, at: Option<usize>, qty: Decimal, amount: Decimal) {
        if let Some(period) = at.and_then(|i| self.periods.get_mut(i)) {
            let sum = period.get_or_insert((Decimal::ZERO, Decimal::ZERO));
            sum.0 += qty;
            sum.1 += amount;
        }
        self.total.0 += qty;
        self.total.1 += amount;
    }

    /// Nilai kolom periode lalu Total(Qty), Total(Amt).
    fn values(&self) -> Vec<Option<Decimal>> {
        let mut out = Vec::with_capacity(self.periods.len() * 2 + 2);
        for period in &self.periods {
            out.push(period.map(|p| p.0));
            out.push(period.map(|p| p.1));
        }
        out.push(Some(self.total.0));
        out.push(Some(self.total.1));
        out
    }
}

fn trends(
    ctx: &mut Ctx<'_>,
    filters: &Row,
    doctype: &str,
    dataset: &str,
    colors: Option<Value>,
) -> Result<ReportResult> {
    let today = ctx.now().date();
    let fiscal_year = match filter(filters, "fiscal_year") {
        Some(name) => name.to_string(),
        None => get_fiscal_year(ctx, today, None)?.0,
    };
    let required = |key: &str, label: &str| {
        filter(filters, key).ok_or_else(|| Error::validation(format!("{label} is mandatory")))
    };
    let kind = required("based_on", "Based On")?;
    let period = required("period", "Period")?;
    let company = required("company", "Company")?;
    let Some(year) = store::get(ctx.store, "Fiscal Year", &fiscal_year)? else {
        return Err(Error::validation(format!(
            "Fiscal Year {fiscal_year} does not exist"
        )));
    };
    let group_by = filter(filters, "group_by");
    if group_by == Some(kind) {
        return Err(Error::validation("'Based On' and 'Group By' can not be the same"));
    }
    let based = based_on(kind)?;
    let (Some(start), Some(end)) = (
        date(text(&year, "year_start_date")),
        date(text(&year, "year_end_date")),
    ) else {
        return Err(Error::validation(format!(
            "Fiscal Year {fiscal_year} has no dates"
        )));
    };

    // kolom periode
    let yearly = period == "Yearly";
    let ranges = if yearly {
        vec![(start, end)]
    } else {
        period_ranges(period, start, end)?
    };
    let mut period_labels = Vec::new();
    for (from, to) in &ranges {
        let name = if yearly {
            fiscal_year.clone()
        } else if period == "Monthly" {
            month(*from).to_string()
        } else {
            format!("{}-{}", month(*from), month(*to))
        };
        period_labels.push((format!("{name} (Qty)"), "Float"));
        period_labels.push((format!("{name} (Amt)"), "Currency"));
    }
    period_labels.push(("Total(Qty)".to_string(), "Float"));
    period_labels.push(("Total(Amt)".to_string(), "Currency"));
    let numeric: Vec<Column> = period_labels
        .iter()
        .map(|(label, fieldtype)| {
            let options = (*fieldtype == "Currency").then_some("currency");
            column(&scrub(label), label, fieldtype, options, 120)
        })
        .collect();

    let currency = store::get(ctx.store, "Company", company)?
        .map(|c| text(&c, "default_currency").to_string())
        .unwrap_or_default();
    let items = list(filters, "item_code");
    let closed_wanted = flag(filters, "include_closed_orders");
    let mut parents = permissions::get_list(ctx, doctype, &[("docstatus", Value::from(1))])?;
    parents.retain(|p| {
        text(p, "company") == company
            && date(text(p, "posting_date")).is_some_and(|d| d >= start && d <= end)
            && (closed_wanted
                || !matches!(doctype, "Sales Order" | "Purchase Order")
                || text(p, "status") != "Closed")
    });

    let item_doctype = format!("{doctype} Item");
    let mut masters = Masters::default();
    let mut groups: BTreeMap<Vec<String>, Sums> = BTreeMap::new();
    let mut details: HashMap<String, BTreeMap<String, Sums>> = HashMap::new();
    let wanted: HashSet<&str> = items.iter().map(String::as_str).collect();
    let by_name: HashMap<&str, &Row> = parents.iter().map(|p| (text(p, "name"), p)).collect();
    for item in ctx
        .store
        .find(&item_doctype, &[("parenttype", Value::from(doctype))])?
    {
        let Some(parent) = by_name.get(text(&item, "parent")) else {
            continue;
        };
        if !wanted.is_empty() && !wanted.contains(text(&item, "item_code")) {
            continue;
        }
        let mut head = (*parent).clone();
        head.insert("doctype".into(), Value::from(doctype));
        let Some(key) = key_of(ctx, &mut masters, &based.kind, &head, &item)? else {
            continue;
        };
        let at = date(text(parent, "posting_date"))
            .and_then(|d| ranges.iter().position(|(from, to)| d >= *from && d <= *to));
        let qty = number(&item, "stock_qty");
        let amount = number(&item, "base_net_amount");
        if let Some(group_by) = group_by {
            let value = match group_by {
                "Item" => text(&item, "item_code"),
                "Customer" => text(parent, "customer"),
                "Supplier" => text(parent, "supplier"),
                other => return Err(Error::validation(format!("Invalid Group By {other}"))),
            };
            let first = key.first().cloned().unwrap_or_default();
            details
                .entry(first)
                .or_default()
                .entry(value.to_string())
                .or_insert_with(|| Sums::new(ranges.len()))
                .add((!yearly).then_some(at).flatten(), qty, amount);
        }
        let sums = groups.entry(key).or_insert_with(|| Sums::new(ranges.len()));
        sums.add((!yearly).then_some(at).flatten(), qty, amount);
    }

    // Yearly: kolom tahun sama dengan total
    let values = |sums: &Sums| {
        let mut values = sums.values();
        if yearly {
            values[0] = Some(sums.total.0);
            values[1] = Some(sums.total.1);
        }
        values
    };

    let group_column = match group_by {
        Some(group_by) => Some(column(&scrub(group_by), group_by, "Link", Some(group_by), 120)),
        None => None,
    };
    let at = based.columns.len();
    let mut columns = based.columns;
    columns.extend(group_column.clone());
    columns.extend(numeric.iter().cloned());

    let mut rows: Vec<Row> = Vec::new();
    let mut totals = vec![Decimal::ZERO; numeric.len()];
    for (key, sums) in &groups {
        let mut row = Row::new();
        for (column, value) in columns.iter().zip(key) {
            row.insert(column.fieldname.clone(), Value::from(value.as_str()));
        }
        row.insert(columns[at - 1].fieldname.clone(), Value::from(currency.as_str()));
        if let Some(group) = &group_column {
            row.insert(group.fieldname.clone(), Value::from(""));
        }
        for ((column, value), total) in numeric.iter().zip(values(sums)).zip(totals.iter_mut()) {
            *total += value.unwrap_or_default();
            row.insert(column.fieldname.clone(), value.map_or(Value::Null, json_number));
        }
        rows.push(row);
        let Some(group) = &group_column else {
            continue;
        };
        let first = key.first().map_or("", String::as_str);
        for (value, sums) in details.get(first).into_iter().flatten() {
            if first.is_empty() || value.is_empty() {
                continue;
            }
            let mut row: Row = columns
                .iter()
                .map(|c| (c.fieldname.clone(), Value::from("")))
                .collect();
            row.insert(columns[at - 1].fieldname.clone(), Value::from(currency.as_str()));
            row.insert(group.fieldname.clone(), Value::from(value.as_str()));
            for (column, value) in numeric.iter().zip(values(sums)) {
                row.insert(column.fieldname.clone(), value.map_or(Value::Null, json_number));
            }
            rows.push(row);
        }
    }
    let mut total_row: Row = columns
        .iter()
        .map(|c| (c.fieldname.clone(), Value::Null))
        .collect();
    total_row.insert(columns[0].fieldname.clone(), Value::from("'Total'"));
    for (column, total) in numeric.iter().zip(&totals) {
        total_row.insert(column.fieldname.clone(), json_number(*total));
    }
    rows.push(total_row);

    let chart = chart(&rows, &columns, group_by.is_some(), dataset, colors, &currency);
    Ok(ReportResult {
        columns,
        result: rows,
        chart: Some(chart),
        ..ReportResult::default()
    })
}

/// `get_chart_data`: sepuluh baris bernilai terbesar (baris total ikut dihitung lalu dilewati).
fn chart(
    rows: &[Row],
    columns: &[Column],
    grouped: bool,
    dataset: &str,
    colors: Option<Value>,
    currency: &str,
) -> Value {
    let (Some(first), Some(last)) = (columns.first(), columns.last()) else {
        return json!([]);
    };
    let mut ranked: Vec<&Row> = rows
        .iter()
        .filter(|r| !grouped || !text(r, &first.fieldname).is_empty())
        .collect();
    ranked.sort_by_key(|r| std::cmp::Reverse(number(r, &last.fieldname)));
    ranked.truncate(10);
    ranked.retain(|r| text(r, &first.fieldname) != "'Total'");
    let get = |r: &&Row, key: &str| r.get(key).cloned().unwrap_or(Value::Null);
    let labels: Vec<Value> = ranked.iter().map(|r| get(r, &first.fieldname)).collect();
    let values: Vec<Value> = ranked.iter().map(|r| get(r, &last.fieldname)).collect();
    let mut chart = json!({
        "data": {"labels": labels, "datasets": [{"name": dataset, "values": values}]},
        "type": "bar",
        "fieldtype": "Currency",
        "options": "currency",
        "currency": currency,
    });
    if let (Some(colors), Some(map)) = (colors, chart.as_object_mut()) {
        map.insert("colors".into(), colors);
    }
    chart
}
