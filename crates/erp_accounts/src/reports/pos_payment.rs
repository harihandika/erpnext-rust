//! POS Register (ACC-07-037) dan Payment Period Based On Invoice Date (ACC-07-039).

use std::collections::{BTreeMap, HashSet};

use frappe_core::meta::serde_json::Value;
use frappe_core::report::ReportResult;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Result, permissions};

use super::ledger::{column, day, row, visible};
use super::{date, get, num, number, on, throw, validate_date_range};

fn group_field(group_by: &str) -> &'static str {
    match group_by {
        "POS Profile" => "pos_profile",
        "Cashier" => "owner",
        "Customer" => "customer",
        "Payment Method" => "mode_of_payment",
        _ => "",
    }
}

/// Entri POS dari satu DocType invoice.
fn pos_entries(ctx: &mut Ctx<'_>, doctype: &str, filters: &Row, group: &str) -> Result<Vec<Row>> {
    if !ctx.registry.has(doctype) || !permissions::has_permission(ctx, doctype, Perm::Select, None)? {
        return Ok(Vec::new());
    }
    let (from, to) = (date(filters, "from_date"), date(filters, "to_date"));
    let found = permissions::get_list(
        ctx,
        doctype,
        &[
            ("company", Value::from(get(filters, "company"))),
            ("docstatus", Value::from(1)),
        ],
    )?;
    let wanted = |r: &Row, field: &str, filter: &str| {
        let value = get(filters, filter);
        value.is_empty() || get(r, field) == value
    };
    let mode = get(filters, "mode_of_payment");
    let mut out = Vec::new();
    for invoice in found {
        let posting = date(&invoice, "posting_date");
        if posting < from
            || posting > to
            || !wanted(&invoice, "pos_profile", "pos_profile")
            || !wanted(&invoice, "owner", "owner")
            || !wanted(&invoice, "customer", "customer")
            || (on(filters, "is_return") && !on(&invoice, "is_return"))
            || (doctype == "Sales Invoice" && (!on(&invoice, "is_pos") || on(&invoice, "is_consolidated")))
        {
            continue;
        }
        let payments = ctx.store.find(
            "Sales Invoice Payment",
            &[
                ("parent", Value::from(get(&invoice, "name"))),
                ("parenttype", Value::from(doctype)),
            ],
        )?;
        if !mode.is_empty() && !payments.iter().any(|p| get(p, "mode_of_payment") == mode) {
            continue;
        }
        let change = num(&invoice, "base_change_amount");
        let base = |paid: f64, mode_of_payment: &str| {
            row([
                ("posting_date", day(posting)),
                ("invoice_type", Value::from(doctype)),
                ("pos_invoice", Value::from(get(&invoice, "name"))),
                ("pos_profile", Value::from(get(&invoice, "pos_profile"))),
                ("company", Value::from(get(&invoice, "company"))),
                ("owner", Value::from(get(&invoice, "owner"))),
                ("customer", Value::from(get(&invoice, "customer"))),
                (
                    "is_return",
                    invoice.get("is_return").cloned().unwrap_or(Value::from(0)),
                ),
                ("grand_total", number(num(&invoice, "base_grand_total"))),
                ("paid_amount", number(paid)),
                ("mode_of_payment", Value::from(mode_of_payment)),
            ])
        };
        if group == "mode_of_payment" {
            for payment in &payments {
                let cash = get(payment, "type") == "Cash";
                let paid = num(payment, "base_amount") - if cash { change } else { 0.0 };
                if paid != 0.0 {
                    out.push(base(paid, get(payment, "mode_of_payment")));
                }
            }
        } else {
            let mut modes: Vec<&str> = Vec::new();
            for payment in &payments {
                let name = get(payment, "mode_of_payment");
                if !modes.contains(&name) {
                    modes.push(name);
                }
            }
            out.push(base(
                num(&invoice, "base_paid_amount") - change,
                &modes.join(", "),
            ));
        }
    }
    Ok(out)
}

pub fn pos_register(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    if filters.is_empty() {
        return Ok(ReportResult::default());
    }
    if get(filters, "company").is_empty() {
        return throw("Company is mandatory");
    }
    if get(filters, "from_date").is_empty() || get(filters, "to_date").is_empty() {
        return throw("From Date and To Date are mandatory");
    }
    validate_date_range(filters)?;
    let group_by = get(filters, "group_by");
    for (filter, label, message) in [
        ("pos_profile", "POS Profile", "POS Profile"),
        ("customer", "Customer", "Customer"),
        ("owner", "Cashier", "Cashier"),
        ("mode_of_payment", "Payment Method", "Payment Method"),
    ] {
        if !get(filters, filter).is_empty() && group_by == label {
            return throw(format!(
                "Can not filter based on {message}, if grouped by {message}"
            ));
        }
    }
    let group = group_field(group_by);
    let mut entries = pos_entries(ctx, "POS Invoice", filters, group)?;
    entries.extend(pos_entries(ctx, "Sales Invoice", filters, group)?);
    let sort = if group.is_empty() { "posting_date" } else { group };
    entries
        .sort_by(|a, b| (get(a, "posting_date"), get(a, sort)).cmp(&(get(b, "posting_date"), get(b, sort))));
    if group == "mode_of_payment" {
        let mut seen: HashSet<(String, String)> = HashSet::new();
        for entry in &mut entries {
            let key = (
                get(entry, "invoice_type").to_string(),
                get(entry, "pos_invoice").to_string(),
            );
            if !seen.insert(key) {
                entry.insert("grand_total".into(), number(0.0));
            }
        }
    }
    let currency = "Company:company:default_currency";
    let mut columns = vec![
        column("posting_date", "Posting Date", "Date", "", 90),
        column("invoice_type", "Invoice Type", "Link", "DocType", 120),
        column("pos_invoice", "Invoice", "Dynamic Link", "invoice_type", 120),
        column("customer", "Customer", "Link", "Customer", 120),
        column("pos_profile", "POS Profile", "Link", "POS Profile", 160),
        column("owner", "Cashier", "Link", "User", 140),
        column("grand_total", "Grand Total", "Currency", currency, 120),
        column("paid_amount", "Paid Amount", "Currency", currency, 120),
        column("mode_of_payment", "Payment Method", "Data", "", 150),
        column("is_return", "Is Return", "Data", "", 80),
        column("company", "Company", "Link", "Company", 120),
    ];
    if group.is_empty() {
        return Ok(ReportResult {
            columns,
            result: entries,
            ..ReportResult::default()
        });
    }
    // kelompok dalam urutan kemunculan pertama
    let mut order: Vec<String> = Vec::new();
    let mut groups: BTreeMap<String, Vec<Row>> = BTreeMap::new();
    for entry in entries {
        let key = get(&entry, group).to_string();
        if !groups.contains_key(&key) {
            order.push(key.clone());
        }
        groups.entry(key).or_default().push(entry);
    }
    let mut data = Vec::new();
    for key in order {
        let rows = groups.remove(&key).unwrap_or_default();
        let sum = |field: &str| rows.iter().map(|r| num(r, field)).sum::<f64>();
        let mut total = row([
            ("grand_total", number(sum("grand_total"))),
            ("paid_amount", number(sum("paid_amount"))),
            (
                "company",
                Value::from(rows.first().map_or("", |r| get(r, "company"))),
            ),
            ("bold", Value::from(1)),
        ]);
        total.insert(group.into(), Value::from(key.as_str()));
        data.extend(rows);
        data.push(total);
        data.push(Row::new());
    }
    if let Some(i) = columns.iter().position(|c| c.fieldname == group) {
        let moved = columns.remove(i);
        columns.insert(0, moved);
    }
    Ok(ReportResult {
        columns,
        result: data,
        ..ReportResult::default()
    })
}

struct Paid {
    voucher_type: String,
    voucher_no: String,
    party: String,
    posting_date: String,
    amount: f64,
    remarks: String,
    against: String,
}

pub fn payment_period(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let (kind, party_type) = (get(filters, "payment_type"), get(filters, "party_type"));
    if (kind == "Incoming" && party_type == "Supplier") || (kind == "Outgoing" && party_type == "Customer") {
        return throw(format!(
            "{kind} payment entries can not be filtered by {party_type}"
        ));
    }
    let outgoing = kind == "Outgoing";
    let (invoice_doctype, party_type, party_field) = if outgoing {
        ("Purchase Invoice", "Supplier", "supplier")
    } else {
        ("Sales Invoice", "Customer", "customer")
    };
    let (from, to) = (date(filters, "from_date"), date(filters, "to_date"));
    let inside = |r: &Row| {
        let posting = date(r, "posting_date");
        from.is_none_or(|f| posting.is_some_and(|d| d >= f))
            && to.is_none_or(|t| posting.is_some_and(|d| d <= t))
    };
    let company = get(filters, "company");
    let party = get(filters, "party");
    let mut query = vec![
        ("delinked", Value::from(0)),
        ("against_voucher_type", Value::from(invoice_doctype)),
        ("party_type", Value::from(party_type)),
    ];
    if !company.is_empty() {
        query.push(("company", Value::from(company)));
    }
    if !party.is_empty() {
        query.push(("party", Value::from(party)));
    }
    let ledger = ctx.store.find("Payment Ledger Entry", &query)?;
    let mut entries: Vec<Paid> = visible(ctx, "Payment Ledger Entry", ledger)?
        .into_iter()
        .filter(|r| matches!(get(r, "voucher_type"), "Payment Entry" | "Journal Entry") && inside(r))
        .map(|r| Paid {
            voucher_type: get(&r, "voucher_type").into(),
            voucher_no: get(&r, "voucher_no").into(),
            party: get(&r, "party").into(),
            posting_date: get(&r, "posting_date").into(),
            amount: -num(&r, "amount"),
            remarks: get(&r, "remarks").into(),
            against: get(&r, "against_voucher_no").into(),
        })
        .collect();
    let invoices = ctx.store.find(
        invoice_doctype,
        &[("company", Value::from(company)), ("docstatus", Value::from(1))],
    )?;
    // pembayaran yang tercatat pada invoice sendiri (POS dan Purchase Invoice tunai)
    let paid_flag = if outgoing { "is_paid" } else { "is_pos" };
    for invoice in visible(ctx, invoice_doctype, invoices.clone())? {
        let mut amount = num(&invoice, "base_paid_amount");
        if !outgoing {
            amount -= num(&invoice, "base_change_amount") + num(&invoice, "base_change_adjustment");
        }
        if !on(&invoice, paid_flag)
            || amount == 0.0
            || !inside(&invoice)
            || (!party.is_empty() && get(&invoice, party_field) != party)
        {
            continue;
        }
        let name = get(&invoice, "name");
        let against = if on(&invoice, "is_return")
            && !get(&invoice, "return_against").is_empty()
            && !on(&invoice, "update_outstanding_for_self")
        {
            get(&invoice, "return_against")
        } else {
            name
        };
        entries.push(Paid {
            voucher_type: invoice_doctype.into(),
            voucher_no: name.into(),
            party: get(&invoice, party_field).into(),
            posting_date: get(&invoice, "posting_date").into(),
            amount,
            remarks: get(&invoice, "remarks").into(),
            against: against.into(),
        });
    }
    let by_name: BTreeMap<&str, &Row> = invoices.iter().map(|r| (get(r, "name"), r)).collect();

    let columns = vec![
        column(
            "payment_document",
            "Payment Document Type",
            "Link",
            "DocType",
            100,
        ),
        column(
            "payment_entry",
            "Payment Document",
            "Dynamic Link",
            "payment_document",
            160,
        ),
        column("party_type", "Party Type", "Link", "DocType", 100),
        column("party", "Party", "Dynamic Link", "party_type", 160),
        column("posting_date", "Posting Date", "Date", "", 100),
        column("invoice", "Invoice", "Link", invoice_doctype, 160),
        column("invoice_posting_date", "Invoice Posting Date", "Date", "", 100),
        column("due_date", "Payment Due Date", "Date", "", 100),
        column("amount", "Amount", "Currency", "", 140),
        column("remarks", "Remarks", "Data", "", 200),
        column("age", "Age", "Int", "", 50),
        column("range1", "0-30", "Currency", "", 140),
        column("range2", "30-60", "Currency", "", 140),
        column("range3", "60-90", "Currency", "", 140),
        column("range4", "90 Above", "Currency", "", 140),
        column("delay_in_payment", "Delay in payment (Days)", "Int", "", 100),
    ];
    let mut data = Vec::new();
    for entry in entries {
        let invoice = by_name.get(entry.against.as_str()).copied();
        let invoice_date = invoice.and_then(|r| date(r, "posting_date"));
        let due = invoice.and_then(|r| date(r, "due_date"));
        let posting = date(&row([("d", Value::from(entry.posting_date.as_str()))]), "d");
        let age = match (posting, invoice_date) {
            (Some(paid), Some(billed)) => (paid - billed).num_days(),
            _ => 0,
        };
        let bucket = [30, 60, 90].iter().position(|limit| age <= *limit).unwrap_or(3);
        let mut ranges = [0.0; 4];
        if !entry.against.is_empty() {
            ranges[bucket] = entry.amount;
        }
        let mut line = row([
            ("payment_document", Value::from(entry.voucher_type)),
            ("payment_entry", Value::from(entry.voucher_no)),
            ("party_type", Value::from(party_type)),
            ("party", Value::from(entry.party)),
            ("posting_date", day(posting)),
            ("invoice", Value::from(entry.against)),
            ("invoice_posting_date", day(invoice_date)),
            ("due_date", day(due)),
            ("amount", number(entry.amount)),
            ("remarks", Value::from(entry.remarks)),
            ("age", Value::from(age)),
            ("range1", number(ranges[0])),
            ("range2", number(ranges[1])),
            ("range3", number(ranges[2])),
            ("range4", number(ranges[3])),
        ]);
        if let (Some(paid), Some(due)) = (posting, due) {
            line.insert("delay_in_payment".into(), Value::from((paid - due).num_days()));
        }
        data.push(line);
    }
    Ok(ReportResult {
        columns,
        result: data,
        ..ReportResult::default()
    })
}
