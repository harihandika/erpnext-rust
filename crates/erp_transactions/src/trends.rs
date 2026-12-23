//! Laporan tren transaksi (`erpnext/controllers/trends.py`, TRX-04-012): [`get_columns`] lalu [`get_data`], dipakai
//! laporan "... Trends" di crate modul. Endpoint `get_period_date_ranges` ada di [`crate::api`].
//!
//! Query agregat Python dihitung di memori: transaksi diambil dengan `get_list` (User Permission berlaku seperti
//! `build_match_conditions`), lalu baris item dikelompokkan. Urutan teks memakai urutan byte (MariaDB tidak
//! membedakan huruf besar/kecil).

use std::collections::BTreeMap;

use erp_accounts_core::controllers::get_fiscal_year;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::query::{Filter, ListQuery, get_all, get_list};
use frappe_core::{Ctx, Result, defaults, store};

use crate::api::{PeriodDateRanges, get_period_date_ranges};
use crate::value::{date, float, record, set, text, throw};

/// Transaksi yang tanggal periodenya `posting_date` (selain itu `transaction_date`).
const POSTED: [&str; 4] = [
    "Sales Invoice",
    "Purchase Invoice",
    "Purchase Receipt",
    "Delivery Note",
];

/// Filter laporan tren.
#[derive(Debug, Clone, Default)]
pub struct TrendFilters {
    /// `Monthly`, `Quarterly`, `Half-Yearly`, atau `Yearly`.
    pub period: String,
    /// Dasar pengelompokan.
    pub based_on: String,
    /// Rincian di bawah `based_on`.
    pub group_by: Option<String>,
    /// Tahun buku; diisi tahun buku hari ini bila kosong.
    pub fiscal_year: String,
    /// Company; diisi default pengguna bila kosong.
    pub company: String,
    /// `posting_date` atau `bill_date` (invoice).
    pub period_based_on: Option<String>,
    /// Sales/Purchase Order berstatus Closed ikut dihitung.
    pub include_closed_orders: bool,
    /// Hanya item ini (kosong: semua).
    pub item_code: Vec<String>,
}

/// Hasil [`get_columns`].
#[derive(Debug, Clone)]
pub struct Conditions {
    /// Kolom laporan: objek kolom `based_on`/`group_by` dan teks `Label:Tipe:Lebar` untuk periode.
    pub columns: Vec<Value>,
    /// DocType transaksi.
    pub trans: String,
    /// Mata uang company.
    pub company_currency: Option<String>,
    /// Banyaknya kolom `based_on` termasuk Currency.
    based_on_width: usize,
}

fn link(label: &str, options: &str, fieldname: &str, width: u32) -> Value {
    json!({"label": label, "fieldtype": "Link", "options": options, "width": width, "fieldname": fieldname})
}

fn data_column(label: &str, fieldname: &str) -> Value {
    json!({"label": label, "fieldtype": "Data", "width": 120, "fieldname": fieldname})
}

/// `based_wise_columns_query`: kolom `based_on`, ditambah Currency.
fn based_on_columns(based_on: &str, trans: &str) -> Result<Vec<Value>> {
    let mut columns = match based_on {
        "Item" => vec![
            link("Item", "Item", "item", 120),
            data_column("Item Name", "item_name"),
        ],
        "Item Group" => vec![link("Item Group", "Item Group", "item_group", 120)],
        "Customer" if trans == "Quotation" => vec![
            link("Party", "Customer", "party", 120),
            data_column("Party Name", "party_name"),
            link("Territory", "Territory", "territory", 120),
        ],
        "Customer" => vec![
            link("Customer", "Customer", "customer", 120),
            data_column("Customer Name", "customer_name"),
            link("Territory", "Territory", "territory", 120),
        ],
        "Customer Group" if trans == "Quotation" => {
            vec![json!({"label": "Customer Group", "fieldtype": "Data", "fieldname": "customer_group"})]
        }
        "Customer Group" => vec![json!({"label": "Customer Group", "fieldtype": "Link",
            "options": "Customer Group", "fieldname": "customer_group"})],
        "Supplier" => vec![
            link("Supplier", "Supplier", "supplier", 120),
            data_column("Supplier Name", "supplier_name"),
            link("Supplier Group", "Supplier Group", "supplier_group", 140),
        ],
        "Supplier Group" => vec![link("Supplier Group", "Supplier Group", "supplier_group", 140)],
        "Territory" => vec![link("Territory", "Territory", "territory", 120)],
        "Project" => {
            if trans == "Quotation" {
                return throw("Project-wise data is not available for Quotation");
            }
            vec![link("Project", "Project", "project", 120)]
        }
        _ => return throw("Based On is mandatory"),
    };
    columns.push(link("Currency", "Currency", "currency", 120));
    Ok(columns)
}

/// `validate_filters`.
fn validate_filters(ctx: &mut Ctx<'_>, filters: &mut TrendFilters) -> Result<()> {
    if filters.fiscal_year.is_empty() {
        let today = ctx.now().date();
        filters.fiscal_year = get_fiscal_year(ctx, today, None)?.0;
    }
    if filters.company.is_empty() {
        let user = ctx.user.clone();
        filters.company = match defaults::get_default(ctx, "Company", &user)? {
            Some(company) => company,
            None => defaults::get_default(ctx, "company", "__default")?.unwrap_or_default(),
        };
    }
    for (label, value) in [
        ("Fiscal Year", &filters.fiscal_year),
        ("Based On", &filters.based_on),
        ("Period", &filters.period),
        ("Company", &filters.company),
    ] {
        if value.is_empty() {
            return throw(format!("{label} is mandatory"));
        }
    }
    if store::get(ctx.store, "Fiscal Year", &filters.fiscal_year)?.is_none() {
        return throw(format!("Fiscal Year {} does not exist", filters.fiscal_year));
    }
    if Some(&filters.based_on) == filters.group_by.as_ref() {
        return throw("'Based On' and 'Group By' can not be the same");
    }
    if let Some(on) = filters.period_based_on.as_deref().filter(|p| !p.is_empty()) {
        if !matches!(on, "bill_date" | "posting_date") {
            return throw("Period based On can be either Posting Date or Billing Date.");
        }
    }
    Ok(())
}

fn period_ranges(ctx: &mut Ctx<'_>, filters: &TrendFilters) -> Result<Vec<(NaiveDate, NaiveDate)>> {
    let args = PeriodDateRanges {
        period: filters.period.clone(),
        fiscal_year: Some(filters.fiscal_year.clone()),
        year_start_date: None,
    };
    let parse = |t: &str| NaiveDate::parse_from_str(t, "%Y-%m-%d").unwrap_or_default();
    Ok(get_period_date_ranges(ctx, args)?
        .iter()
        .map(|[start, end]| (parse(start), parse(end)))
        .collect())
}

/// `get_period_month_ranges`: nama bulan tiap periode.
pub fn get_period_month_ranges(
    ctx: &mut Ctx<'_>,
    period: &str,
    fiscal_year: &str,
) -> Result<Vec<Vec<String>>> {
    let filters = TrendFilters {
        period: period.to_string(),
        fiscal_year: fiscal_year.to_string(),
        ..TrendFilters::default()
    };
    Ok(period_ranges(ctx, &filters)?
        .into_iter()
        .map(|(mut start, end)| {
            let mut months = Vec::new();
            while start <= end {
                months.push(start.format("%B").to_string());
                start = frappe_core::dates::add_months(start, 1);
            }
            months
        })
        .collect())
}

/// `period_wise_columns_query` dan `get_period_wise_columns`.
fn period_columns(filters: &TrendFilters, ranges: &[(NaiveDate, NaiveDate)]) -> Vec<Value> {
    let pair = |label: &str| {
        [
            Value::from(format!("{label} (Qty):Float:120")),
            Value::from(format!("{label} (Amt):Currency/currency:120")),
        ]
    };
    let mut columns: Vec<Value> = if filters.period == "Yearly" {
        pair(&filters.fiscal_year).to_vec()
    } else {
        ranges
            .iter()
            .flat_map(|(start, end)| {
                let start = start.format("%b").to_string();
                if filters.period == "Monthly" {
                    pair(&start)
                } else {
                    pair(&format!("{start}-{}", end.format("%b")))
                }
            })
            .collect()
    };
    columns.push(Value::from("Total(Qty):Float:120"));
    columns.push(Value::from("Total(Amt):Currency/currency:120"));
    columns
}

/// `get_columns(filters, trans)`; `filters` yang kosong dilengkapi.
pub fn get_columns(ctx: &mut Ctx<'_>, filters: &mut TrendFilters, trans: &str) -> Result<Conditions> {
    validate_filters(ctx, filters)?;
    let mut columns = based_on_columns(&filters.based_on, trans)?;
    let based_on_width = columns.len();
    if let Some(group) = filters.group_by.as_deref().filter(|g| !g.is_empty()) {
        if trans == "Quotation" && group == "Customer" {
            columns.push(data_column("Party", "party"));
        } else {
            let fieldname = group.to_lowercase().replace(' ', "_");
            columns.push(link(group, group, &fieldname, 120));
        }
    }
    let ranges = period_ranges(ctx, filters)?;
    columns.extend(period_columns(filters, &ranges));
    let company_currency =
        record(ctx, "Company", &filters.company)?.map(|c| text(&c, "default_currency").to_string());
    Ok(Conditions {
        columns,
        trans: trans.to_string(),
        company_currency,
        based_on_width,
    })
}

/// Kunci pengelompokan `based_on` satu baris, beserta nilai yang ditampilkan.
type Grouping = (GroupKey, Vec<Value>);

/// Nilai kolom `GROUP BY`.
type GroupKey = Vec<Option<String>>;

/// Kunci rincian `group_by`: nilai `based_on`, mata uang, nilai `group_by`.
type DetailKey = (Option<String>, Option<String>, Option<String>);

fn nullable(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or(Value::Null)
}

fn key_of(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

fn master(ctx: &mut Ctx<'_>, doctype: &str, name: &str, field: &str) -> Result<Value> {
    Ok(record(ctx, doctype, name)?.map_or(Value::Null, |r| nullable(&r, field)))
}

/// Nama pihak Quotation menurut `quotation_to` (`quotation_party_name_expr`).
fn quotation_party_name(ctx: &mut Ctx<'_>, header: &Value) -> Result<Value> {
    let party = text(header, "party_name");
    Ok(match text(header, "quotation_to") {
        "Customer" => master(ctx, "Customer", party, "customer_name")?,
        "Lead" => record(ctx, "Lead", party)?.map_or(Value::Null, |lead| {
            set(&lead, "company_name").map_or_else(|| nullable(&lead, "lead_name"), Value::from)
        }),
        "Prospect" => Value::from(party),
        "CRM Deal" => master(ctx, "CRM Deal", party, "organization")?,
        _ => Value::Null,
    })
}

/// `based_on_select` dan `based_on_group_by` satu baris; `None` bila master yang di-join tidak ada.
fn grouping(
    ctx: &mut Ctx<'_>,
    filters: &TrendFilters,
    trans: &str,
    header: &Value,
    item: &Value,
) -> Result<Option<Grouping>> {
    let (key, mut shown): (Vec<Value>, Vec<Value>) = match filters.based_on.as_str() {
        "Item" => {
            let Some(found) = record(ctx, "Item", text(item, "item_code"))? else {
                return Ok(None);
            };
            let values = vec![nullable(item, "item_code"), nullable(&found, "item_name")];
            (values.clone(), values)
        }
        "Item Group" => (
            vec![nullable(item, "item_group")],
            vec![nullable(item, "item_group")],
        ),
        "Customer" if trans == "Quotation" => {
            let name = quotation_party_name(ctx, header)?;
            let to = text(header, "quotation_to");
            let territory = if matches!(to, "Customer" | "Lead" | "Prospect") {
                master(ctx, to, text(header, "party_name"), "territory")?
            } else {
                Value::Null
            };
            (
                vec![nullable(header, "party_name"), nullable(header, "quotation_to")],
                vec![nullable(header, "party_name"), name, territory],
            )
        }
        "Customer" => {
            let Some(found) = record(ctx, "Customer", text(header, "customer"))? else {
                return Ok(None);
            };
            let values = vec![
                nullable(header, "customer"),
                nullable(&found, "customer_name"),
                nullable(&found, "territory"),
            ];
            (values.clone(), values)
        }
        "Customer Group" => {
            let mut group = nullable(header, "customer_group");
            if trans == "Quotation" && group.is_null() {
                group = Value::from("");
            }
            (vec![group.clone()], vec![group])
        }
        "Supplier" | "Supplier Group" => {
            let Some(found) = record(ctx, "Supplier", text(header, "supplier"))? else {
                return Ok(None);
            };
            let group = nullable(&found, "supplier_group");
            if filters.based_on == "Supplier" {
                let values = vec![
                    nullable(header, "supplier"),
                    nullable(&found, "supplier_name"),
                    group,
                ];
                (values.clone(), values)
            } else {
                (vec![group.clone()], vec![group])
            }
        }
        "Territory" => (
            vec![nullable(header, "territory")],
            vec![nullable(header, "territory")],
        ),
        _ => {
            let source = if matches!(trans, "Sales Invoice" | "Delivery Note" | "Sales Order") {
                header
            } else {
                item
            };
            if text(source, "project").is_empty() {
                return Ok(None);
            }
            (
                vec![nullable(source, "project")],
                vec![nullable(source, "project")],
            )
        }
    };
    let currency = master(ctx, "Company", &filters.company, "default_currency")?;
    let mut key: Vec<Option<String>> = key.iter().map(key_of).collect();
    key.push(key_of(&currency));
    shown.push(currency);
    Ok(Some((key, shown)))
}

/// `Sum` SQL: kosong sampai ada nilai.
#[derive(Debug, Clone)]
struct Sums(Vec<Option<f64>>);

impl Sums {
    fn new(width: usize) -> Sums {
        Sums(vec![None; width])
    }

    fn add(&mut self, column: usize, value: &Value, field: &str) {
        if value.get(field).is_some_and(|v| !v.is_null()) {
            if let Some(slot) = self.0.get_mut(column) {
                *slot = Some(slot.unwrap_or(0.0) + float(value, field));
            }
        }
    }

    fn values(&self) -> impl Iterator<Item = Value> + '_ {
        self.0.iter().map(|v| v.map_or(Value::Null, Value::from))
    }
}

/// Transaksi submitted dalam tahun buku beserta baris itemnya yang lolos `get_conditions`.
fn transaction_rows(
    ctx: &mut Ctx<'_>,
    filters: &TrendFilters,
    trans: &str,
    year: (NaiveDate, NaiveDate),
) -> Result<Vec<(Value, Value, NaiveDate)>> {
    let query = ListQuery::filtered(vec![
        Filter::eq("company", filters.company.as_str()),
        Filter::eq("docstatus", 1),
    ])
    .fields(&["*"]);
    let mut headers = BTreeMap::new();
    for header in get_list(ctx, trans, &query)? {
        let header = Value::Object(header);
        let skip_closed = !filters.include_closed_orders
            && matches!(trans, "Sales Order" | "Purchase Order")
            && text(&header, "status") == "Closed";
        let on = if !POSTED.contains(&trans) {
            date(&header, "transaction_date")
        } else if filters.period_based_on.as_deref() == Some("bill_date")
            && matches!(trans, "Sales Invoice" | "Purchase Invoice")
        {
            date(&header, "bill_date").or_else(|| date(&header, "posting_date"))
        } else {
            date(&header, "posting_date")
        };
        if let Some(on) = on.filter(|d| !skip_closed && year.0 <= *d && *d <= year.1) {
            headers.insert(text(&header, "name").to_string(), (header, on));
        }
    }
    if headers.is_empty() {
        return Ok(Vec::new());
    }
    let names: Vec<Value> = headers.keys().map(|n| Value::from(n.as_str())).collect();
    let query = ListQuery::filtered(vec![
        Filter::new("parent", "in", Value::Array(names)),
        Filter::eq("parenttype", trans),
    ])
    .fields(&["*"]);
    let mut rows = Vec::new();
    for item in get_all(ctx, &format!("{trans} Item"), &query)? {
        let item = Value::Object(item);
        if !filters.item_code.is_empty() && !filters.item_code.iter().any(|c| c == text(&item, "item_code")) {
            continue;
        }
        if let Some((header, on)) = headers.get(text(&item, "parent")) {
            rows.push((header.clone(), item, *on));
        }
    }
    Ok(rows)
}

/// Baris total: jumlah kolom periode (kolom objek dikosongkan).
fn total_row(data: &[Vec<Value>], columns: &[Value]) -> Vec<Value> {
    let mut total = vec![Value::from("'Total'")];
    for (index, column) in columns.iter().enumerate().skip(1) {
        let numeric = column
            .as_str()
            .is_some_and(|c| c.contains("Float") || c.contains("Currency/currency"));
        total.push(if numeric {
            let sum: f64 = data
                .iter()
                .map(|row| row.get(index).map_or(0.0, crate::value::to_float))
                .sum();
            Value::from(sum)
        } else {
            Value::Null
        });
    }
    total
}

/// `get_data(filters, conditions)`: baris laporan termasuk baris total.
pub fn get_data(
    ctx: &mut Ctx<'_>,
    filters: &TrendFilters,
    conditions: &Conditions,
) -> Result<Vec<Vec<Value>>> {
    let trans = conditions.trans.as_str();
    let ranges = period_ranges(ctx, filters)?;
    let (Some(first), Some(last)) = (ranges.first(), ranges.last()) else {
        return Ok(Vec::new());
    };
    let year = (first.0, last.1);
    // Periode Yearly hanya satu; semua lainnya diikuti pasangan total.
    let width = ranges.len() * 2 + 2;
    let group_by = filters.group_by.as_deref().filter(|g| !g.is_empty());

    let mut groups: BTreeMap<GroupKey, (Vec<Value>, Sums)> = BTreeMap::new();
    let mut details: BTreeMap<DetailKey, Sums> = BTreeMap::new();
    for (header, item, on) in transaction_rows(ctx, filters, trans, year)? {
        let Some((key, shown)) = grouping(ctx, filters, trans, &header, &item)? else {
            continue;
        };
        let selected = match group_by {
            Some("Item") => key_of(&nullable(&item, "item_code")),
            Some("Customer") if trans == "Quotation" => {
                match (set(&header, "quotation_to"), set(&header, "party_name")) {
                    (Some(to), Some(party)) => Some(format!("{to}: {party}")),
                    _ => None,
                }
            }
            Some("Customer") => key_of(&nullable(&header, "customer")),
            Some("Supplier") => key_of(&nullable(&header, "supplier")),
            _ => None,
        };
        let buckets: Vec<usize> = ranges
            .iter()
            .enumerate()
            .filter(|(_, (start, end))| *start <= on && on <= *end)
            .map(|(index, _)| index * 2)
            .chain([width - 2])
            .collect();
        let detail_key = (
            key.first().cloned().flatten(),
            key.last().cloned().flatten(),
            selected,
        );
        let group = groups.entry(key).or_insert_with(|| (shown, Sums::new(width)));
        for column in &buckets {
            group.1.add(*column, &item, "stock_qty");
            group.1.add(*column + 1, &item, "base_net_amount");
        }
        if detail_key.0.is_some() && detail_key.2.is_some() {
            let sums = details.entry(detail_key).or_insert_with(|| Sums::new(width));
            for column in &buckets {
                sums.add(*column, &item, "stock_qty");
                sums.add(*column + 1, &item, "base_net_amount");
            }
        }
    }

    let empty_label =
        (trans == "Quotation" && filters.based_on == "Customer Group").then_some("No Customer Group");
    let mut data = Vec::new();
    let mut heads = Vec::new();
    for (key, (shown, sums)) in groups {
        let mut row = shown;
        if group_by.is_some() {
            row.push(Value::from(""));
        }
        row.extend(sums.values());
        heads.push(row.clone());
        if let Some(label) = empty_label {
            let blank = |v: &&mut Value| key_of(v).is_none_or(|k| k.is_empty());
            if let Some(slot) = row.first_mut().filter(blank) {
                *slot = Value::from(label);
            }
        }
        data.push(row);
        if group_by.is_none() {
            continue;
        }
        let based_on_key = key.first().cloned().flatten();
        for ((_, currency, selected), sums) in details.iter().filter(|(d, _)| d.0 == based_on_key) {
            let mut row = vec![Value::from(""); conditions.columns.len()];
            let at = conditions.based_on_width;
            if let Some(slot) = row.get_mut(at) {
                *slot = selected.clone().map_or(Value::Null, Value::from);
            }
            if let Some(slot) = row.get_mut(at.saturating_sub(1)) {
                *slot = currency.clone().map_or(Value::Null, Value::from);
            }
            for (slot, value) in row.iter_mut().skip(at + 1).zip(sums.values()) {
                *slot = value;
            }
            data.push(row);
        }
    }
    let total = total_row(&heads, &conditions.columns);
    data.push(total);
    Ok(data)
}
