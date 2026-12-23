//! Sales Payment Summary (ACC-07-047): penjualan per tanggal dan pembuat, dengan cara bayarnya.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use frappe_core::meta::serde_json::Value;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use super::ledger::{column, row, visible};
use super::{date, get, num, number, on, validate_date_range};

/// (owner, posting_date): urutan laporan.
type Key = (String, String);

fn key(r: &Row) -> Key {
    (get(r, "owner").to_string(), get(r, "posting_date").to_string())
}

fn all(ctx: &mut Ctx<'_>, doctype: &str) -> Result<Vec<Row>> {
    if !ctx.registry.has(doctype) {
        return Ok(Vec::new());
    }
    ctx.store.find(doctype, &[])
}

fn columns(pos: bool) -> Vec<Column> {
    let money = |f: &str, label: &str| column(f, label, "Currency", "currency", 120);
    let mut out = vec![
        column("date", "Date", "Date", "", 80),
        column("owner", "Owner", "Link", "User", 200),
        column("payment_mode", "Payment Mode", "Data", "", 240),
        money("sales_and_returns", "Sales and Returns"),
        money("taxes", "Taxes"),
        money("payments", "Payments"),
    ];
    if pos {
        out.push(column("warehouse", "Warehouse", "Data", "", 200));
        out.push(column("cost_center", "Cost Center", "Data", "", 200));
    }
    out
}

fn line(k: &Key, mode: &str, net: f64, taxes: f64, payments: f64) -> Row {
    row([
        ("date", Value::from(k.1.as_str())),
        ("owner", Value::from(k.0.as_str())),
        ("payment_mode", Value::from(mode)),
        ("sales_and_returns", number(net)),
        ("taxes", number(taxes)),
        ("payments", number(payments)),
    ])
}

pub fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let pos = on(filters, "is_pos");
    let (from, to) = (date(filters, "from_date"), date(filters, "to_date"));
    let found = ctx
        .store
        .find("Sales Invoice", &[("docstatus", Value::from(1))])?;
    let invoices: HashMap<String, Row> = visible(ctx, "Sales Invoice", found)?
        .into_iter()
        .filter(|r| {
            let posting = date(r, "posting_date");
            let same = |f: &str| get(filters, f).is_empty() || get(r, f) == get(filters, f);
            from.is_none_or(|f| posting.is_some_and(|d| d >= f))
                && to.is_none_or(|t| posting.is_some_and(|d| d <= t))
                && same("company")
                && same("customer")
                && same("owner")
                && (!pos || on(r, "is_pos"))
        })
        .map(|r| (get(&r, "name").to_string(), r))
        .collect();
    let columns = columns(pos);
    let result = if pos {
        pos_rows(ctx, &invoices)?
    } else {
        sales_rows(ctx, &invoices, on(filters, "payment_detail"))?
    };
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}

/// Baris pertama (`idx` terkecil) tiap induk.
fn first_child(ctx: &mut Ctx<'_>, doctype: &str) -> Result<HashMap<String, Row>> {
    let mut out: HashMap<String, Row> = HashMap::new();
    for r in all(ctx, doctype)? {
        if get(&r, "parenttype") != "Sales Invoice" {
            continue;
        }
        let parent = get(&r, "parent").to_string();
        if out
            .get(&parent)
            .is_none_or(|old| num(&r, "idx") < num(old, "idx"))
        {
            out.insert(parent, r);
        }
    }
    Ok(out)
}

fn pos_rows(ctx: &mut Ctx<'_>, invoices: &HashMap<String, Row>) -> Result<Vec<Row>> {
    let items = first_child(ctx, "Sales Invoice Item")?;
    let payments = first_child(ctx, "Sales Invoice Payment")?;
    // (owner, tanggal, gudang) -> jumlah dan label dari faktur tertua
    struct Group {
        net: f64,
        taxes: f64,
        paid: f64,
        oldest: (String, String),
        mode: String,
        cost_center: String,
    }
    let mut groups: BTreeMap<(String, String, String), Group> = BTreeMap::new();
    for (name, invoice) in invoices {
        let Some(item) = items.get(name) else {
            continue;
        };
        let (owner, day) = key(invoice);
        let oldest = (get(invoice, "creation").to_string(), name.clone());
        let mode = payments
            .get(name)
            .map(|p| get(p, "mode_of_payment").to_string())
            .unwrap_or_default();
        let cost_center = get(item, "cost_center").to_string();
        let group = groups
            .entry((owner, day, get(item, "warehouse").to_string()))
            .or_insert_with(|| Group {
                net: 0.0,
                taxes: 0.0,
                paid: 0.0,
                oldest: oldest.clone(),
                mode: mode.clone(),
                cost_center: cost_center.clone(),
            });
        group.net += num(invoice, "base_net_total");
        group.taxes += num(invoice, "base_total_taxes_and_charges");
        group.paid += num(invoice, "base_paid_amount") - num(invoice, "base_change_amount");
        if oldest < group.oldest {
            group.oldest = oldest;
            group.mode = mode;
            group.cost_center = cost_center;
        }
    }
    Ok(groups
        .into_iter()
        .map(|((owner, day, warehouse), g)| {
            let mut out = line(&(owner, day), &g.mode, g.net, g.taxes, g.paid);
            out.insert("warehouse".into(), Value::from(warehouse));
            out.insert("cost_center".into(), Value::from(g.cost_center));
            out
        })
        .collect())
}

fn sales_rows(ctx: &mut Ctx<'_>, invoices: &HashMap<String, Row>, detail: bool) -> Result<Vec<Row>> {
    let mut totals: BTreeMap<Key, (f64, f64)> = BTreeMap::new();
    for invoice in invoices.values() {
        let entry = totals.entry(key(invoice)).or_default();
        entry.0 += num(invoice, "base_net_total");
        entry.1 += num(invoice, "base_total_taxes_and_charges");
    }
    // cara bayar (unik) dan jumlahnya dari faktur, Payment Entry, dan Journal Entry
    let mut modes: BTreeMap<Key, BTreeSet<String>> = BTreeMap::new();
    let mut amounts: BTreeMap<Key, BTreeMap<String, f64>> = BTreeMap::new();
    let mut pay = |k: Key, mode: &str, amount: f64| {
        modes.entry(k.clone()).or_default().insert(mode.to_string());
        *amounts.entry(k).or_default().entry(mode.to_string()).or_default() += amount;
    };
    let direct: Vec<Row> = all(ctx, "Sales Invoice Payment")?;
    let mut change: BTreeMap<(Key, String), f64> = BTreeMap::new();
    for payment in &direct {
        let Some(invoice) = invoices.get(get(payment, "parent")) else {
            continue;
        };
        let mode = get(payment, "mode_of_payment");
        pay(key(invoice), mode, num(payment, "base_amount"));
        let back = num(invoice, "base_change_amount");
        if get(payment, "type") == "Cash" && back > 0.0 {
            *change.entry((key(invoice), mode.to_string())).or_default() += back;
        }
    }
    let entries: HashMap<String, Row> = all(ctx, "Payment Entry")?
        .into_iter()
        .filter(|r| num(r, "docstatus") as i64 == 1)
        .map(|r| (get(&r, "name").to_string(), r))
        .collect();
    for reference in all(ctx, "Payment Entry Reference")? {
        let (Some(invoice), Some(entry)) = (
            invoices.get(get(&reference, "reference_name")),
            entries.get(get(&reference, "parent")),
        ) else {
            continue;
        };
        let rate = if get(entry, "payment_type") == "Receive" {
            num(entry, "source_exchange_rate")
        } else {
            num(entry, "target_exchange_rate")
        };
        pay(
            key(invoice),
            get(entry, "mode_of_payment"),
            num(&reference, "allocated_amount") * rate,
        );
    }
    let journals: HashMap<String, Row> = all(ctx, "Journal Entry")?
        .into_iter()
        .filter(|r| num(r, "docstatus") as i64 == 1 && get(r, "voucher_type") != "Exchange Gain Or Loss")
        .map(|r| (get(&r, "name").to_string(), r))
        .collect();
    for line in all(ctx, "Journal Entry Account")? {
        if get(&line, "reference_type") != "Sales Invoice" {
            continue;
        }
        let (Some(invoice), Some(journal)) = (
            invoices.get(get(&line, "reference_name")),
            journals.get(get(&line, "parent")),
        ) else {
            continue;
        };
        pay(key(invoice), get(journal, "voucher_type"), num(&line, "credit"));
    }
    for ((k, mode), back) in change {
        if let Some(amount) = amounts.get_mut(&k).and_then(|m| m.get_mut(&mode)) {
            *amount -= back;
        }
    }

    let mut out = Vec::new();
    for (k, (net, taxes)) in totals {
        if detail {
            out.push(line(&k, " ", net, taxes, 0.0));
            for (mode, amount) in amounts.get(&k).into_iter().flatten() {
                out.push(line(&k, mode, 0.0, 0.0, *amount));
            }
        } else {
            let listed: Vec<&str> = modes.get(&k).into_iter().flatten().map(String::as_str).collect();
            let paid = amounts.get(&k).map_or(0.0, |m| m.values().sum());
            out.push(line(&k, &listed.join(", "), net, taxes, paid));
        }
    }
    Ok(out)
}
