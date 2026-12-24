//! Stock Analytics (STK-07-041) dan Warehouse wise Item Balance Age and Value (STK-07-054).

use std::collections::{BTreeMap, HashMap, HashSet};

use erp_accounts_core::controllers::get_fiscal_year;
use frappe_core::meta::chrono::{Datelike, Days, Months, NaiveDate};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::ToPrimitive;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::report::{Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, nestedset};

use super::ageing::item_queues;
use super::inventory::{date, inside, permitted, result, row};
use super::{
    allowed_companies, column, date_range, filter, flag, in_subtrees, json_number, list, number,
    reposting_message, scrub, text,
};

const ROLES: &[&str] = &["Stock User", "Manufacturing Manager", "Accounts Manager"];

/// Laporan di berkas ini.
pub const REPORTS: [Report; 2] = [
    Report {
        name: "Stock Analytics",
        ref_doctype: "Stock Ledger Entry",
        roles: ROLES,
        add_total_row: false,
        execute: stock_analytics,
    },
    Report {
        name: "Warehouse wise Item Balance Age and Value",
        ref_doctype: "Stock Ledger Entry",
        roles: ROLES,
        add_total_row: false,
        execute: age_and_value,
    },
];

fn bounds(filters: &Row) -> Result<(NaiveDate, NaiveDate)> {
    let (from, to) = date_range(filters)?;
    let parse = |v: &str| date(v).ok_or_else(|| Error::validation(format!("Invalid date {v}")));
    Ok((parse(from)?, parse(to)?))
}

/// Item yang diminta: filter `item_code`, atau Item stok menurut group dan brand.
fn wanted_items(ctx: &mut Ctx<'_>, filters: &Row) -> Result<Vec<String>> {
    let chosen = list(filters, "item_code");
    if !chosen.is_empty() {
        return Ok(chosen);
    }
    let groups: Option<HashSet<String>> = match filter(filters, "item_group") {
        Some(group) => {
            let mut set: HashSet<String> = nestedset::descendants_of(ctx, "Item Group", group)?
                .into_iter()
                .collect();
            set.insert(group.to_string());
            Some(set)
        }
        None => None,
    };
    let brand = filter(filters, "brand");
    Ok(ctx
        .store
        .find("Item", &[("is_stock_item", Value::from(1))])?
        .iter()
        .filter(|i| groups.as_ref().is_none_or(|g| g.contains(text(i, "item_group"))))
        .filter(|i| brand.is_none_or(|b| text(i, "brand") == b))
        .map(|i| text(i, "name").to_string())
        .collect())
}

/// `get_stock_ledger_entries` dan `apply_conditions`, urut waktu posting.
fn ledger(ctx: &mut Ctx<'_>, filters: &Row, items: &[String]) -> Result<Vec<Row>> {
    let (_, to) = date_range(filters)?;
    let until = format!("{to} 23:59:59.999999");
    let company = filter(filters, "company");
    let allowed_companies = allowed_companies(ctx, "Stock Ledger Entry")?;
    let allowed_warehouses = permitted(ctx, "Warehouse")?;
    let chosen = list(filters, "warehouse");
    let scope: Option<Vec<String>> = if !chosen.is_empty() {
        let all = ctx.store.find("Warehouse", &[])?;
        Some(in_subtrees(&all, &chosen)?)
    } else if let Some(kind) = filter(filters, "warehouse_type") {
        Some(
            ctx.store
                .find("Warehouse", &[("warehouse_type", Value::from(kind))])?
                .iter()
                .map(|w| text(w, "name").to_string())
                .collect(),
        )
    } else {
        None
    };
    let wanted: HashSet<&str> = items.iter().map(String::as_str).collect();
    let mut rows = ctx.store.find("Stock Ledger Entry", &[])?;
    rows.retain(|r| {
        !flag(r, "is_cancelled")
            && (wanted.is_empty() || wanted.contains(text(r, "item_code")))
            && text(r, "posting_datetime") <= until.as_str()
            && company.is_none_or(|c| text(r, "company") == c)
            && allowed_companies
                .as_ref()
                .is_none_or(|c| c.iter().any(|n| n == text(r, "company")))
            && inside(allowed_warehouses.as_deref(), text(r, "warehouse"))
            && inside(scope.as_deref(), text(r, "warehouse"))
    });
    rows.sort_by(|a, b| {
        ["posting_datetime", "creation", "name"]
            .map(|k| text(a, k))
            .cmp(&["posting_datetime", "creation", "name"].map(|k| text(b, k)))
    });
    Ok(rows)
}

/// `get_item_details`: Item yang diminta, atau yang muncul di ledger, urut nama.
fn item_details(ctx: &mut Ctx<'_>, items: &[String], rows: &[Row]) -> Result<BTreeMap<String, Row>> {
    let mut names: Vec<String> = items.to_vec();
    if names.is_empty() {
        names = rows.iter().map(|r| text(r, "item_code").to_string()).collect();
    }
    let allowed = permitted(ctx, "Item")?;
    let mut details = BTreeMap::new();
    for name in names {
        if details.contains_key(&name) || !inside(allowed.as_deref(), &name) {
            continue;
        }
        if let Some(item) = store::get(ctx.store, "Item", &name)? {
            details.insert(name, item);
        }
    }
    Ok(details)
}

/// Hari Minggu pada atau sebelum `day` (`get_first_day_of_week`).
fn week_start(day: NaiveDate) -> NaiveDate {
    day.checked_sub_days(Days::new(u64::from(day.weekday().num_days_from_sunday())))
        .unwrap_or(day)
}

/// Rentang periode laporan (`Weekly`, `Monthly`, `Quarterly`, `Half-Yearly`, `Yearly`).
struct Periods<'r> {
    range: &'r str,
    company: Option<&'r str>,
}

impl Periods<'_> {
    /// `round_down_to_nearest_frequency`.
    fn round_down(&self, ctx: &mut Ctx<'_>, day: NaiveDate) -> Result<NaiveDate> {
        Ok(match self.range {
            "Weekly" => week_start(day),
            "Monthly" => day.with_day(1).unwrap_or(day),
            "Quarterly" => NaiveDate::from_ymd_opt(day.year(), day.month0() / 3 * 3 + 1, 1).unwrap_or(day),
            "Yearly" => get_fiscal_year(ctx, day, None)?.1,
            _ => day,
        })
    }

    /// `get_period_date_ranges`.
    fn ranges(
        &self,
        ctx: &mut Ctx<'_>,
        from: NaiveDate,
        to: NaiveDate,
    ) -> Result<Vec<(NaiveDate, NaiveDate)>> {
        let months = match self.range {
            "Quarterly" => 3,
            "Half-Yearly" => 6,
            "Yearly" => 12,
            _ => 1,
        };
        let mut start = self.round_down(ctx, from)?;
        let mut ranges = Vec::new();
        loop {
            let next = if self.range == "Weekly" {
                start.checked_add_days(Days::new(7))
            } else {
                start.checked_add_months(Months::new(months))
            };
            let end = next.and_then(|d| d.pred_opt()).map_or(to, |d| d.min(to));
            ranges.push((start, end));
            match end.succ_opt() {
                Some(day) if end < to => start = day,
                _ => return Ok(ranges),
            }
        }
    }

    /// `get_period`: label periode sebuah tanggal.
    fn label(&self, ctx: &mut Ctx<'_>, day: NaiveDate) -> Result<String> {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        Ok(match self.range {
            "Weekly" => {
                let last = week_start(day).checked_add_days(Days::new(6)).unwrap_or(day);
                let week = last.iso_week();
                format!("Week {} {}", week.week(), week.year())
            }
            "Monthly" => format!("{} {}", MONTHS[day.month0() as usize], day.year()),
            "Quarterly" => format!("Quarter {} {}", day.month0() / 3 + 1, day.year()),
            // Python memakai `get_fiscal_year(...)[2]`, yaitu tanggal akhir tahun buku
            _ => get_fiscal_year(ctx, day, self.company)?
                .2
                .format("%Y-%m-%d")
                .to_string(),
        })
    }
}

type ByWarehouse = BTreeMap<String, Decimal>;

/// Saldo berjalan satu item: per gudang, per periode, dan saldo sebelum periode pertama.
#[derive(Default)]
struct Series {
    balance: ByWarehouse,
    periods: HashMap<String, ByWarehouse>,
    opening: ByWarehouse,
}

impl Series {
    /// `fill_intermediate_periods`: periode tanpa transaksi mengikuti periode sebelumnya.
    fn fill(&mut self, current: &str, all: &[String]) {
        let mut previous: Option<ByWarehouse> = None;
        for period in all {
            if period == current {
                return;
            }
            if !self.periods.contains_key(period) {
                if let Some(data) = &previous {
                    self.periods.insert(period.clone(), data.clone());
                }
            }
            previous = self.periods.get(period).cloned();
        }
    }
}

fn stock_analytics(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let (from, to) = bounds(filters)?;
    let message = reposting_message(ctx)?;
    let periods = Periods {
        range: filter(filters, "range").unwrap_or("Monthly"),
        company: filter(filters, "company"),
    };
    let ranges = periods.ranges(ctx, from, to)?;
    let labels = ranges
        .iter()
        .map(|(_, end)| periods.label(ctx, *end))
        .collect::<Result<Vec<_>>>()?;

    let mut columns = vec![
        column("name", "Item", "Link", Some("Item"), 140),
        column("item_name", "Item Name", "Link", Some("Item"), 140),
        column("item_group", "Item Group", "Link", Some("Item Group"), 140),
        column("brand", "Brand", "Data", None, 120),
        column("uom", "UOM", "Data", None, 120),
    ];
    columns.extend(
        labels
            .iter()
            .map(|label| column(&scrub(label), label, "Float", None, 120)),
    );

    let items = wanted_items(ctx, filters)?;
    let entries = ledger(ctx, filters, &items)?;
    let details = item_details(ctx, &items, &entries)?;
    let by_quantity = filter(filters, "value_quantity") == Some("Quantity");
    let range_start = ranges.first().map(|r| r.0);
    let mut series: HashMap<String, Series> = HashMap::new();
    for entry in &entries {
        let Some(day) = date(text(entry, "posting_date")) else {
            continue;
        };
        let period = match ranges.iter().rposition(|(start, _)| *start <= day) {
            Some(i) if day <= ranges[i].1 => labels[i].clone(),
            _ => periods.label(ctx, day)?,
        };
        let code = text(entry, "item_code").to_string();
        let known = series.contains_key(&code);
        let data = series.entry(code).or_default();
        data.fill(&period, &labels);
        if known && !data.periods.contains_key(&period) {
            data.periods.insert(period.clone(), data.balance.clone());
        }
        let warehouse = text(entry, "warehouse").to_string();
        let change = if text(entry, "voucher_type") == "Stock Reconciliation"
            && text(entry, "batch_no").is_empty()
        {
            number(entry, "qty_after_transaction") - data.balance.get(&warehouse).copied().unwrap_or_default()
        } else {
            number(entry, "actual_qty")
        };
        let value = if by_quantity {
            change
        } else {
            number(entry, "stock_value_difference")
        };
        let balance = data.balance.entry(warehouse.clone()).or_default();
        *balance += value;
        let balance = *balance;
        data.periods.entry(period).or_default().insert(warehouse, balance);
        if range_start.is_some_and(|start| day < start) {
            data.opening = data.balance.clone();
        }
    }

    let today = ctx.now().date();
    let rows = details
        .iter()
        .map(|(name, item)| {
            let get = |key: &str| item.get(key).cloned().unwrap_or(Value::Null);
            let mut out = row(vec![
                ("name", Value::from(name.as_str())),
                ("item_name", get("item_name")),
                ("item_group", get("item_group")),
                ("uom", get("stock_uom")),
                ("brand", get("brand")),
            ]);
            let data = series.get(name);
            let mut previous: Decimal = data.map_or(Decimal::ZERO, |d| d.opening.values().copied().sum());
            for ((start, _), label) in ranges.iter().zip(&labels) {
                let value = match data.and_then(|d| d.periods.get(label)) {
                    Some(found) => {
                        previous = found.values().copied().sum();
                        json_number(previous)
                    }
                    None if today >= *start => json_number(previous),
                    None => Value::Null,
                };
                out.insert(scrub(label), value);
            }
            out
        })
        .collect();
    let mut report = result(columns, rows);
    report.message = message;
    report.chart = Some(json!({"data": {"labels": labels, "datasets": []}, "type": "line"}));
    Ok(report)
}

/// Gudang (bukan grup) yang menjadi kolom laporan, urut nama.
fn warehouse_columns(ctx: &mut Ctx<'_>, filters: &Row) -> Result<Vec<String>> {
    let chosen = list(filters, "warehouse");
    let all = ctx.store.find("Warehouse", &[])?;
    let mut names: Vec<String> = if chosen.is_empty() {
        let company = filter(filters, "company").unwrap_or("");
        all.iter()
            .filter(|w| text(w, "company") == company && !flag(w, "is_group"))
            .map(|w| text(w, "name").to_string())
            .collect()
    } else {
        let subtree = in_subtrees(&all, &chosen)?;
        all.iter()
            .filter(|w| !flag(w, "is_group"))
            .map(|w| text(w, "name").to_string())
            .filter(|n| subtree.contains(n))
            .collect()
    };
    names.sort();
    Ok(names)
}

#[derive(Default)]
struct Movement {
    opening: (Decimal, Decimal),
    incoming: (Decimal, Decimal),
    outgoing: (Decimal, Decimal),
    balance: (Decimal, Decimal),
}

impl Movement {
    fn moved(&self, precision: u32) -> bool {
        [self.opening, self.incoming, self.outgoing, self.balance]
            .iter()
            .any(|(qty, value)| !qty.round_dp(precision).is_zero() || !value.round_dp(precision).is_zero())
    }
}

fn age_and_value(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let (from, to) = bounds(filters)?;
    let message = reposting_message(ctx)?;
    let mut columns = vec![
        column("item", "Item", "Link", Some("Item"), 150),
        column("item_name", "Item Name", "Link", Some("Item"), 150),
        column("item_group", "Item Group", "Data", None, 120),
        column("brand", "Brand", "Link", Some("Brand"), 120),
        column("value", "Value", "Currency", None, 120),
        column("age", "Age", "Float", None, 120),
    ];
    let mut warehouses = warehouse_columns(ctx, filters)?;
    let mut scoped = filters.clone();
    if let Some(allowed) = permitted(ctx, "Warehouse")? {
        warehouses.retain(|w| allowed.contains(w));
        if warehouses.is_empty() {
            return Ok(result(columns, Vec::new()));
        }
        scoped.insert("warehouse".into(), json!(warehouses));
    }

    let items = wanted_items(ctx, &scoped)?;
    let entries = ledger(ctx, &scoped, &items)?;
    let details = item_details(ctx, &items, &entries)?;
    let precision = ctx.numbers.float_precision.filter(|p| *p > 0).unwrap_or(3);
    let mut moves: BTreeMap<(String, String, String), Movement> = BTreeMap::new();
    for entry in &entries {
        let Some(day) = date(text(entry, "posting_date")) else {
            continue;
        };
        let key = (
            text(entry, "company").to_string(),
            text(entry, "item_code").to_string(),
            text(entry, "warehouse").to_string(),
        );
        let data = moves.entry(key).or_default();
        let qty =
            if text(entry, "voucher_type") == "Stock Reconciliation" && text(entry, "batch_no").is_empty() {
                number(entry, "qty_after_transaction") - data.balance.0
            } else {
                number(entry, "actual_qty")
            };
        let value = number(entry, "stock_value_difference");
        if day < from {
            data.opening.0 += qty;
            data.opening.1 += value;
        } else if day <= to {
            if qty.round_dp(precision) >= Decimal::ZERO {
                data.incoming.0 += qty;
                data.incoming.1 += value;
            } else {
                data.outgoing.0 += qty.abs();
                data.outgoing.1 += value.abs();
            }
        }
        data.balance.0 += qty;
        data.balance.1 += value;
    }
    moves.retain(|_, m| m.moved(precision));

    let ages: HashMap<String, f64> = item_queues(ctx, &scoped, to)?
        .into_iter()
        .map(|queue| {
            let (mut weighted, mut total) = (0.0, 0.0);
            for slot in &queue.slots {
                let qty = slot.qty();
                let days = slot.date().map_or(0, |d| (to - d).num_days());
                weighted += days.to_f64().unwrap_or(0.0) * qty;
                total += qty;
            }
            let age = if total == 0.0 {
                0.0
            } else {
                (weighted / total * 100.0).round_ties_even() / 100.0
            };
            (queue.item, age)
        })
        .collect();

    // (item) -> (qty per kolom gudang, nilai)
    let mut totals: BTreeMap<String, (Vec<Decimal>, Decimal)> = BTreeMap::new();
    for ((_, item, warehouse), movement) in &moves {
        if !details.contains_key(item) {
            continue;
        }
        let (quantities, value) = totals
            .entry(item.clone())
            .or_insert_with(|| (vec![Decimal::ZERO; warehouses.len()], Decimal::ZERO));
        if let Some(at) = warehouses.iter().position(|w| w == warehouse) {
            quantities[at] += movement.balance.0;
            *value += movement.balance.1;
        }
    }

    let drop_zero = flag(filters, "filter_total_zero_qty");
    let mut rows = Vec::new();
    for (name, (quantities, value)) in &totals {
        let (Some(age), Some(item)) = (ages.get(name), details.get(name)) else {
            continue;
        };
        let total: Decimal = quantities.iter().copied().sum();
        if total.is_zero() && drop_zero {
            continue;
        }
        let get = |key: &str| item.get(key).cloned().unwrap_or(Value::Null);
        let mut out = row(vec![
            ("item", Value::from(name.as_str())),
            ("item_name", get("item_name")),
            ("item_group", get("item_group")),
            ("brand", get("brand")),
            ("value", json_number(*value)),
            ("age", json!(age)),
        ]);
        if warehouses.len() > 1 {
            out.insert("total_qty".into(), json_number(total));
        }
        for (warehouse, qty) in warehouses.iter().zip(quantities) {
            out.insert(scrub(warehouse), json_number(*qty));
        }
        rows.push(out);
    }
    if warehouses.len() > 1 {
        columns.push(column("total_qty", "Total Qty", "Float", None, 120));
    }
    columns.extend(
        warehouses
            .iter()
            .map(|w| column(&scrub(w), w, "Float", None, 100)),
    );
    let mut report = result(columns, rows);
    report.message = message;
    Ok(report)
}
