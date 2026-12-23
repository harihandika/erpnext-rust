//! Customer Ledger Summary (ACC-07-023) dan Supplier Ledger Summary (ACC-07-051).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use erp_accounts_core::general_ledger::dimension_fields;
use frappe_core::meta::serde_json::Value;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result, single};

use super::ledger::{column, company_permitted, gl_rows, visible};
use super::{
    company_currency, date, get, list, name_map, num, number, on, throw, validate_date_range, with_children,
};

/// Nilai yang dikumpulkan per pihak.
#[derive(Default)]
struct Totals {
    opening: f64,
    invoiced: f64,
    paid: f64,
    returned: f64,
    closing: f64,
}

pub fn customer(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    execute(ctx, filters, "Customer")
}

pub fn supplier(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    execute(ctx, filters, "Supplier")
}

/// Pihak yang lolos saringan master (`get_party_details`).
fn parties(ctx: &mut Ctx<'_>, filters: &Row, party_type: &str) -> Result<HashMap<String, Row>> {
    let group_field = if party_type == "Customer" {
        "customer_group"
    } else {
        "supplier_group"
    };
    let group_type = if party_type == "Customer" {
        "Customer Group"
    } else {
        "Supplier Group"
    };
    let groups = with_children(ctx, group_type, &list(filters, group_field))?;
    let territories = with_children(ctx, "Territory", &list(filters, "territory"))?;
    let sales_persons = with_children(ctx, "Sales Person", &list(filters, "sales_person"))?;
    let by_sales_person: Option<HashSet<String>> = if sales_persons.is_empty() {
        None
    } else {
        let mut found = HashSet::new();
        for team in ctx.store.find("Sales Team", &[])? {
            if !sales_persons.iter().any(|p| p == get(&team, "sales_person")) {
                continue;
            }
            match get(&team, "parenttype") {
                "Customer" => {
                    found.insert(get(&team, "parent").to_string());
                }
                "Sales Invoice" => {
                    if let Some(invoice) =
                        frappe_core::store::get(ctx.store, "Sales Invoice", get(&team, "parent"))?
                    {
                        found.insert(get(&invoice, "customer").to_string());
                    }
                }
                _ => {}
            }
        }
        Some(found)
    };
    let rows = ctx.store.find(party_type, &[])?;
    let rows = visible(ctx, party_type, rows)?;
    let same = |r: &Row, field: &str, filter: &str| {
        get(filters, filter).is_empty() || get(r, field) == get(filters, filter)
    };
    Ok(rows
        .into_iter()
        .filter(|r| {
            let name = get(r, "name");
            same(r, "name", "party")
                && same(r, "payment_terms", "payment_terms_template")
                && same(r, "default_sales_partner", "sales_partner")
                && (groups.is_empty() || groups.iter().any(|g| g == get(r, group_field)))
                && (territories.is_empty() || territories.iter().any(|t| t == get(r, "territory")))
                && by_sales_person.as_ref().is_none_or(|set| set.contains(name))
        })
        .map(|r| (get(&r, "name").to_string(), r))
        .collect())
}

/// GL Entry satu Company dengan saringan `prepare_conditions`.
fn entries(ctx: &mut Ctx<'_>, filters: &Row) -> Result<Vec<Row>> {
    let cost_centers = with_children(ctx, "Cost Center", &list(filters, "cost_center"))?;
    let projects = list(filters, "project");
    let mut dimensions: Vec<(String, Vec<String>)> = Vec::new();
    for field in dimension_fields(ctx)? {
        let values = list(filters, &field);
        if !values.is_empty() {
            dimensions.push((field, values));
        }
    }
    let finance_book = get(filters, "finance_book").to_string();
    let rows = gl_rows(ctx, get(filters, "company"))?;
    let within = |values: &[String], v: &str| values.is_empty() || values.iter().any(|x| x == v);
    Ok(rows
        .into_iter()
        .filter(|r| {
            (finance_book.is_empty() || get(r, "finance_book") == finance_book)
                && within(&cost_centers, get(r, "cost_center"))
                && within(&projects, get(r, "project"))
                && dimensions
                    .iter()
                    .all(|(field, values)| within(values, get(r, field)))
        })
        .collect())
}

/// `get_party_adjustment_amounts`: bagian pembayaran yang sebenarnya beban/pendapatan penyesuaian.
fn adjustments(
    ctx: &mut Ctx<'_>,
    filters: &Row,
    party_type: &str,
    period: &[&Row],
    others: &[Row],
) -> Result<HashMap<String, BTreeMap<String, f64>>> {
    let (account_type, invoice_side, reverse_side) = if party_type == "Customer" {
        ("Expense Account", "debit", "credit")
    } else {
        ("Income Account", "credit", "debit")
    };
    let round_off = frappe_core::store::get(ctx.store, "Company", get(filters, "company"))?
        .map(|r| get(&r, "round_off_account").to_string())
        .unwrap_or_default();
    let account_types = name_map(ctx, "Account", "account_type")?;
    let mut vouchers: BTreeMap<(&str, &str), Vec<&Row>> = BTreeMap::new();
    for &r in period {
        vouchers
            .entry((get(r, "voucher_type"), get(r, "voucher_no")))
            .or_default()
            .push(r);
    }
    let (from, to) = (date(filters, "from_date"), date(filters, "to_date"));
    for r in others {
        let posting = date(r, "posting_date");
        if !get(r, "party").is_empty() || posting < from || posting > to {
            continue;
        }
        if let Some(found) = vouchers.get_mut(&(get(r, "voucher_type"), get(r, "voucher_no"))) {
            found.push(r);
        }
    }
    let mut out: HashMap<String, BTreeMap<String, f64>> = HashMap::new();
    for rows in vouchers.values() {
        let mut by_party: BTreeMap<&str, f64> = BTreeMap::new();
        let mut by_account: BTreeMap<&str, f64> = BTreeMap::new();
        let mut irrelevant = false;
        for r in rows {
            let account = get(r, "account");
            if account == round_off {
                continue;
            }
            if !get(r, "party").is_empty() {
                *by_party.entry(get(r, "party")).or_default() += num(r, reverse_side) - num(r, invoice_side);
            } else if account_types.get(account).is_some_and(|t| t == account_type) {
                *by_account.entry(account).or_default() += num(r, invoice_side) - num(r, reverse_side);
            } else {
                irrelevant = true;
            }
        }
        if by_party.is_empty() || by_account.is_empty() {
            continue;
        }
        let pairs: Vec<(&str, &str, f64)> = if by_party.len() == 1 {
            by_party
                .keys()
                .flat_map(|p| by_account.iter().map(move |(a, v)| (*p, *a, *v)))
                .collect()
        } else if by_account.len() == 1 && !irrelevant {
            by_account
                .keys()
                .flat_map(|a| by_party.iter().map(move |(p, v)| (*p, *a, *v)))
                .collect()
        } else {
            Vec::new()
        };
        for (party, account, amount) in pairs {
            *out.entry(party.to_string())
                .or_default()
                .entry(account.to_string())
                .or_default() += amount;
        }
    }
    Ok(out)
}

fn scrub(account: &str) -> String {
    account.replace([' ', '-'], "_").to_lowercase()
}

fn columns(party_type: &str, with_name: bool, accounts: &BTreeSet<String>) -> Vec<Column> {
    let money = |fieldname: &str, label: &str| column(fieldname, label, "Currency", "currency", 120);
    let mut out = vec![column("party", party_type, "Link", party_type, 200)];
    if with_name {
        out.push(column(
            "party_name",
            &format!("{party_type} Name"),
            "Data",
            "",
            150,
        ));
    }
    if party_type == "Customer" {
        out.push(column(
            "customer_group",
            "Customer Group",
            "Link",
            "Customer Group",
            120,
        ));
        out.push(column("territory", "Territory", "Link", "Territory", 120));
    } else {
        out.push(column(
            "supplier_group",
            "Supplier Group",
            "Link",
            "Supplier Group",
            120,
        ));
    }
    let note = if party_type == "Customer" {
        "Credit Note"
    } else {
        "Debit Note"
    };
    out.extend([
        money("opening_balance", "Opening Balance"),
        money("invoiced_amount", "Invoiced Amount"),
        money("paid_amount", "Paid Amount"),
        money("return_amount", note),
    ]);
    for account in accounts {
        out.push(money(&format!("adj_{}", scrub(account)), account));
    }
    out.extend([
        money("closing_balance", "Closing Balance"),
        column("currency", "Currency", "Link", "Currency", 50),
        column("dr_or_cr", "Dr/Cr", "Data", "", 100),
    ]);
    out
}

fn execute(ctx: &mut Ctx<'_>, filters: &Row, party_type: &str) -> Result<ReportResult> {
    let mut filters = filters.clone();
    let today = ctx.now().date().to_string();
    for key in ["from_date", "to_date"] {
        if get(&filters, key).is_empty() {
            filters.insert(key.into(), Value::from(today.as_str()));
        }
    }
    let company = get(&filters, "company").to_string();
    if company.is_empty() {
        return throw("Company is mandatory");
    }
    company_permitted(ctx, &company)?;
    validate_date_range(&filters)?;

    let details = parties(ctx, &filters, party_type)?;
    if details.is_empty() {
        return Ok(ReportResult::default());
    }
    let (from, to) = (date(&filters, "from_date"), date(&filters, "to_date"));
    let mut all = entries(ctx, &filters)?;
    if on(&filters, "ignore_cr_dr_notes") && ctx.registry.has("Journal Entry") {
        let system: HashSet<String> = ctx
            .store
            .find(
                "Journal Entry",
                &[
                    ("company", Value::from(company.as_str())),
                    ("docstatus", Value::from(1)),
                ],
            )?
            .iter()
            .filter(|r| matches!(get(r, "voucher_type"), "Credit Note" | "Debit Note"))
            .filter(|r| on(r, "is_system_generated"))
            .filter(|r| date(r, "posting_date") >= from && date(r, "posting_date") <= to)
            .map(|r| get(r, "name").to_string())
            .collect();
        all.retain(|r| !system.contains(get(r, "voucher_no")));
    }
    let gl: Vec<&Row> = all
        .iter()
        .filter(|r| {
            get(r, "party_type") == party_type
                && details.contains_key(get(r, "party"))
                && date(r, "posting_date") <= to
        })
        .collect();

    let invoice_type = if party_type == "Customer" {
        "Sales Invoice"
    } else {
        "Purchase Invoice"
    };
    let returns: HashSet<String> = ctx
        .store
        .find(invoice_type, &[("docstatus", Value::from(1))])?
        .iter()
        .filter(|r| on(r, "is_return") && date(r, "posting_date") <= to)
        .map(|r| get(r, "name").to_string())
        .collect();

    let period: Vec<&Row> = gl
        .iter()
        .copied()
        .filter(|r| get(r, "is_opening") != "Yes" && date(r, "posting_date") >= from)
        .collect();
    let adjusted = adjustments(ctx, &filters, party_type, &period, &all)?;
    let accounts: BTreeSet<String> = adjusted.values().flat_map(|m| m.keys().cloned()).collect();

    let (invoice_side, reverse_side) = if party_type == "Customer" {
        ("debit", "credit")
    } else {
        ("credit", "debit")
    };
    let mut order: Vec<&str> = Vec::new();
    let mut totals: HashMap<&str, Totals> = HashMap::new();
    for r in &gl {
        let party = get(r, "party");
        let t = totals.entry(party).or_insert_with(|| {
            order.push(party);
            Totals::default()
        });
        let amount = num(r, invoice_side) - num(r, reverse_side);
        t.closing += amount;
        if date(r, "posting_date") < from || get(r, "is_opening") == "Yes" {
            t.opening += amount;
        } else if returns.contains(get(r, "voucher_no")) {
            t.returned -= amount;
        } else if returns.contains(get(r, "against_voucher")) {
            if amount > 0.0 {
                t.paid -= amount;
            } else {
                t.invoiced += amount;
            }
        } else if amount > 0.0 {
            t.invoiced += amount;
        } else {
            t.paid -= amount;
        }
    }

    let naming = if party_type == "Customer" {
        ("Selling Settings", "cust_master_name")
    } else {
        ("Buying Settings", "supp_master_name")
    };
    let with_name = ctx.registry.has(naming.0)
        && single::get_value(ctx, naming.0, naming.1)?.as_str() == Some("Naming Series");
    let currency = company_currency(ctx, &company)?;
    let mut result = Vec::new();
    for party in order {
        let (Some(t), Some(master)) = (totals.get(party), details.get(party)) else {
            continue;
        };
        if t.opening == 0.0 && t.invoiced == 0.0 && t.paid == 0.0 && t.returned == 0.0 && t.closing == 0.0 {
            continue;
        }
        let mine = adjusted.get(party);
        let adjustment: f64 = mine.map_or(0.0, |m| m.values().sum());
        let name_field = format!("{}_name", party_type.to_lowercase());
        let mut row = Row::new();
        let mut put = |key: &str, value: Value| {
            row.insert(key.into(), value);
        };
        put("party", Value::from(party));
        put("party_name", Value::from(get(master, &name_field)));
        put(&name_field, Value::from(get(master, &name_field)));
        for key in ["customer_group", "territory", "supplier_group"] {
            if !get(master, key).is_empty() {
                put(key, Value::from(get(master, key)));
            }
        }
        put("opening_balance", number(t.opening));
        put("invoiced_amount", number(t.invoiced));
        put("paid_amount", number(t.paid - adjustment));
        put("return_amount", number(t.returned));
        for account in &accounts {
            let value = mine.and_then(|m| m.get(account)).copied().unwrap_or(0.0);
            put(&format!("adj_{}", scrub(account)), number(value));
        }
        put("closing_balance", number(t.closing));
        put("currency", Value::from(currency.as_str()));
        let (positive, negative) = if party_type == "Customer" {
            ("Dr", "Cr")
        } else {
            ("Cr", "Dr")
        };
        let side = if t.closing > 0.0 {
            positive
        } else if t.closing < 0.0 {
            negative
        } else {
            ""
        };
        put("dr_or_cr", Value::from(side));
        result.push(row);
    }
    Ok(ReportResult {
        columns: columns(party_type, with_name, &accounts),
        result,
        ..ReportResult::default()
    })
}
