//! Accounts Receivable dan Accounts Payable. Port inti `accounts/report/accounts_receivable/accounts_receivable.py`
//! (`ReceivablePayableReport`) dari Payment Ledger Entry: saldo per voucher (invoiced, paid, credit note,
//! outstanding), retur dilipat ke faktur asalnya, umur piutang per rentang, dan detail faktur/pihak.
//!
//! Belum: `based_on_payment_terms`, `group_by_party`, future payments, filter sales person/partner,
//! delivery notes, Employee Advance/Payroll, revaluasi kurs (`err_journals`), dan chart. Filter yang belum
//! didukung ditolak "not supported yet".

use std::collections::HashMap;

use frappe_core::float::rounded;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::Value;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result};

use super::{company_currency, date, get, list, num, number, on, throw, with_children};

/// Laporan Accounts Receivable.
pub fn accounts_receivable(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    run(ctx, filters, "Receivable")
}

/// Laporan Accounts Payable.
pub fn accounts_payable(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    run(ctx, filters, "Payable")
}

/// Satu baris saldo voucher (`build_voucher_dict`).
#[derive(Debug, Clone, Default)]
struct Balance {
    voucher_type: String,
    voucher_no: String,
    party: String,
    party_type: String,
    account: String,
    posting_date: Option<NaiveDate>,
    account_currency: String,
    cost_center: String,
    project: String,
    remarks: String,
    invoiced: f64,
    paid: f64,
    credit_note: f64,
    invoiced_ac: f64,
    paid_ac: f64,
    credit_note_ac: f64,
}

/// Rentang umur dari teks filter `range` (`"30, 60, 90, 120"`).
fn ranges(filters: &Row) -> Vec<String> {
    let text = match get(filters, "range") {
        "" => "30, 60, 90, 120",
        t => t,
    };
    text.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        .map(str::to_string)
        .collect()
}

/// Nilai umur per rentang (`set_ageing` dan `get_ageing_data`).
pub fn ageing(
    outstanding: f64,
    entry_date: Option<NaiveDate>,
    age_as_on: NaiveDate,
    ranges: &[String],
) -> (i64, Vec<f64>, f64) {
    // indeks 0 = "<0", 1..=len+1 = rentang
    let mut buckets = vec![0.0; ranges.len() + 2];
    let Some(entry) = entry_date else {
        return (0, buckets, 0.0);
    };
    let age = (age_as_on - entry).num_days();
    let index = ranges
        .iter()
        .position(|days| age <= days.parse::<i64>().unwrap_or(0))
        .unwrap_or(ranges.len());
    buckets[index + 1] = outstanding;
    if entry > age_as_on {
        let mut buckets = vec![0.0; ranges.len() + 2];
        buckets[0] = outstanding;
        return (age, buckets, 0.0);
    }
    let total_due = buckets[1..].iter().sum();
    (age, buckets, total_due)
}

fn unsupported(filters: &Row) -> Result<()> {
    for key in [
        "based_on_payment_terms",
        "group_by_party",
        "show_future_payments",
        "show_delivery_notes",
        "show_sales_person",
        "handle_employee_advances",
        "for_revaluation_journals",
        "in_party_currency",
    ] {
        if on(filters, key) {
            return throw(format!("Filter {key} is not supported yet"));
        }
    }
    for key in [
        "sales_person",
        "sales_partner",
        "customer_group",
        "supplier_group",
        "territory",
    ] {
        if !get(filters, key).is_empty() {
            return throw(format!("Filter {key} is not supported yet"));
        }
    }
    Ok(())
}

fn run(ctx: &mut Ctx<'_>, filters: &Row, account_type: &str) -> Result<ReportResult> {
    unsupported(filters)?;
    let today = ctx.now().date();
    let report_date = date(filters, "report_date").unwrap_or(today);
    let age_as_on = match get(filters, "age_as_on") {
        "" | "Today" => today,
        _ => report_date,
    };
    let ranges = ranges(filters);
    let company = get(filters, "company").to_string();
    let currency = company_currency(ctx, &company)?;
    let precision = 2;
    let rounding = ctx.numbers.rounding;
    let (invoice_doctype, party_doctype) = if account_type == "Receivable" {
        ("Sales Invoice", "Customer")
    } else {
        ("Purchase Invoice", "Supplier")
    };

    // get_invoice_details dan get_return_entries
    let mut invoice_details: HashMap<String, Row> = HashMap::new();
    let mut return_entries: HashMap<String, String> = HashMap::new();
    let issued = |r: &Row| date(r, "posting_date").is_some_and(|d| d <= report_date);
    if ctx.registry.has(invoice_doctype) {
        for r in ctx.store.find(
            invoice_doctype,
            &[
                ("company", Value::from(company.as_str())),
                ("docstatus", Value::from(1)),
            ],
        )? {
            if !issued(&r) {
                continue;
            }
            if on(&r, "is_return") && !on(&r, "update_outstanding_for_self") {
                return_entries.insert(get(&r, "name").to_string(), get(&r, "return_against").to_string());
            }
            invoice_details.insert(get(&r, "name").to_string(), r);
        }
    }
    for r in ctx.store.find(
        "Journal Entry",
        &[
            ("company", Value::from(company.as_str())),
            ("docstatus", Value::from(1)),
        ],
    )? {
        if issued(&r) && !get(&r, "bill_no").is_empty() {
            invoice_details.entry(get(&r, "name").to_string()).or_insert(r);
        }
    }

    // prepare_ple_query
    let party_account = get(filters, "party_account").to_string();
    let accounts: Vec<String> = ctx
        .store
        .find(
            "Account",
            &[
                ("account_type", Value::from(account_type)),
                ("company", Value::from(company.as_str())),
            ],
        )?
        .iter()
        .map(|a| get(a, "name").to_string())
        .collect();
    let parties = list(filters, "party");
    let cost_centers = with_children(ctx, "Cost Center", &list(filters, "cost_center"))?;
    let projects = list(filters, "project");
    let mut ple: Vec<Row> = ctx
        .store
        .find("Payment Ledger Entry", &[("delinked", Value::from(0))])?
        .into_iter()
        .filter(|r| {
            let inside = |values: &[String], v: &str| values.is_empty() || values.iter().any(|x| x == v);
            (company.is_empty() || get(r, "company") == company)
                && (get(filters, "finance_book").is_empty()
                    || get(r, "finance_book") == get(filters, "finance_book"))
                && (get(filters, "party_type").is_empty()
                    || get(r, "party_type") == get(filters, "party_type"))
                && inside(&parties, get(r, "party"))
                && if party_account.is_empty() {
                    accounts.is_empty() || accounts.iter().any(|a| a == get(r, "account"))
                } else {
                    get(r, "account") == party_account
                }
                && inside(&cost_centers, get(r, "cost_center"))
                && inside(&projects, get(r, "project"))
                && date(r, "posting_date").is_some_and(|d| d <= report_date)
                && (account_type != "Receivable" || get(r, "party_type") != "Employee")
        })
        .collect();
    ple.sort_by(|a, b| {
        (date(a, "posting_date"), get(a, "party")).cmp(&(date(b, "posting_date"), get(b, "party")))
    });

    let ignore_accounts = on(filters, "ignore_accounts");
    let key = |account: &str, vt: &str, vn: &str, party: &str| -> (String, String, String, String) {
        let account = if ignore_accounts { "" } else { account };
        (account.into(), vt.into(), vn.into(), party.into())
    };
    // init_voucher_balance
    let mut order: Vec<(String, String, String, String)> = Vec::new();
    let mut balances: HashMap<(String, String, String, String), Balance> = HashMap::new();
    for r in &ple {
        let k = key(
            get(r, "account"),
            get(r, "voucher_type"),
            get(r, "voucher_no"),
            get(r, "party"),
        );
        let entry = balances.entry(k.clone()).or_insert_with(|| {
            order.push(k.clone());
            Balance {
                voucher_type: get(r, "voucher_type").into(),
                voucher_no: get(r, "voucher_no").into(),
                party: get(r, "party").into(),
                account: get(r, "account").into(),
                posting_date: date(r, "posting_date"),
                account_currency: get(r, "account_currency").into(),
                cost_center: get(r, "cost_center").into(),
                remarks: get(r, "remarks").into(),
                ..Balance::default()
            }
        });
        if get(r, "voucher_type") == get(r, "against_voucher_type")
            && get(r, "voucher_no") == get(r, "against_voucher_no")
        {
            entry.cost_center = get(r, "cost_center").into();
            entry.project = get(r, "project").into();
        }
    }
    // update_voucher_balance
    let is_invoice = |vt: &str| vt == "Sales Invoice" || vt == "Purchase Invoice";
    let use_account_currency = !party_account.is_empty();
    for r in &ple {
        let against_type = get(r, "against_voucher_type");
        let against_no = get(r, "against_voucher_no");
        // Pembayaran ke nota retur dihitung ke faktur asalnya.
        let against_no = match return_entries.get(against_no) {
            Some(original) if is_invoice(against_type) && !original.is_empty() => original.clone(),
            _ => against_no.to_string(),
        };
        let k = key(get(r, "account"), against_type, &against_no, get(r, "party"));
        let k = if balances.contains_key(&k) {
            k
        } else {
            key(
                get(r, "account"),
                get(r, "voucher_type"),
                get(r, "voucher_no"),
                get(r, "party"),
            )
        };
        let Some(row) = balances.get_mut(&k) else {
            continue;
        };
        row.party_type = get(r, "party_type").into();
        let amount_ac = num(r, "amount_in_account_currency");
        let amount = if use_account_currency {
            amount_ac
        } else {
            num(r, "amount")
        };
        let voucher_type = get(r, "voucher_type");
        let voucher_no = get(r, "voucher_no");
        if num(r, "amount") > 0.0 {
            if matches!(voucher_type, "Journal Entry" | "Payment Entry")
                && voucher_no != get(r, "against_voucher_no")
                && against_type != "Payroll Entry"
            {
                row.paid -= amount;
                row.paid_ac -= amount_ac;
            } else {
                row.invoiced += amount;
                row.invoiced_ac += amount_ac;
            }
        } else if is_invoice(voucher_type) {
            let is_return = invoice_details
                .get(voucher_no)
                .is_some_and(|d| on(d, "is_return"));
            if row.voucher_no == voucher_no && voucher_no == get(r, "against_voucher_no") && !is_return {
                row.paid -= amount;
                row.paid_ac -= amount_ac;
            } else {
                row.credit_note -= amount;
                row.credit_note_ac -= amount_ac;
            }
        } else {
            row.paid -= amount;
            row.paid_ac -= amount_ac;
        }
    }

    // build_data
    let cutoff = 1.0 / 10f64.powi(precision as i32);
    let mut party_details: HashMap<String, Row> = HashMap::new();
    let mut data = Vec::new();
    for k in &order {
        let Some(b) = balances.get(k) else {
            continue;
        };
        let outstanding = rounded(b.invoiced - b.paid - b.credit_note, precision, rounding);
        let outstanding_ac = rounded(b.invoiced_ac - b.paid_ac - b.credit_note_ac, precision, rounding);
        if outstanding.abs() < cutoff || outstanding_ac.abs() < cutoff {
            continue;
        }
        let mut row = Row::new();
        let text = |s: &str| if s.is_empty() { Value::Null } else { Value::from(s) };
        row.insert("voucher_type".into(), Value::from(b.voucher_type.as_str()));
        row.insert("voucher_no".into(), Value::from(b.voucher_no.as_str()));
        row.insert("party".into(), Value::from(b.party.as_str()));
        row.insert("party_type".into(), Value::from(b.party_type.as_str()));
        row.insert("party_account".into(), Value::from(b.account.as_str()));
        row.insert(
            "posting_date".into(),
            b.posting_date.map_or(Value::Null, |d| Value::from(d.to_string())),
        );
        row.insert(
            "account_currency".into(),
            Value::from(b.account_currency.as_str()),
        );
        row.insert("cost_center".into(), text(&b.cost_center));
        row.insert("project".into(), text(&b.project));
        if on(filters, "show_remarks") {
            row.insert("remarks".into(), text(&b.remarks));
        }
        for (field, value) in [
            ("invoiced", b.invoiced),
            ("paid", b.paid),
            ("credit_note", b.credit_note),
            ("outstanding", outstanding),
            ("invoiced_in_account_currency", b.invoiced_ac),
            ("paid_in_account_currency", b.paid_ac),
            ("credit_note_in_account_currency", b.credit_note_ac),
            ("outstanding_in_account_currency", outstanding_ac),
            ("invoice_grand_total", b.invoiced),
        ] {
            row.insert(field.into(), number(value));
        }
        // set_invoice_details
        if let Some(details) = invoice_details.get(&b.voucher_no) {
            let fields: &[&str] = if account_type == "Receivable" && b.voucher_type == "Sales Invoice" {
                &["due_date", "po_no", "sales_partner", "is_return"]
            } else if b.voucher_type == "Journal Entry" || account_type == "Payable" {
                &["due_date", "bill_no", "bill_date", "is_return"]
            } else {
                &["due_date", "is_return"]
            };
            for f in fields {
                if let Some(v) = details.get(*f) {
                    row.insert((*f).into(), v.clone());
                }
            }
        }
        // set_party_details
        if !b.party.is_empty() && ctx.registry.has(party_doctype) {
            let details = match party_details.get(&b.party) {
                Some(details) => details.clone(),
                None => {
                    let found =
                        frappe_core::store::get(ctx.store, party_doctype, &b.party)?.unwrap_or_default();
                    party_details.insert(b.party.clone(), found.clone());
                    found
                }
            };
            let fields: &[&str] = if account_type == "Receivable" {
                &[
                    "customer_name",
                    "territory",
                    "customer_group",
                    "customer_primary_contact",
                ]
            } else {
                &["supplier_name", "supplier_group"]
            };
            for f in fields {
                row.insert((*f).into(), details.get(*f).cloned().unwrap_or(Value::Null));
            }
        }
        row.insert(
            "currency".into(),
            Value::from(if use_account_currency {
                b.account_currency.as_str()
            } else {
                currency.as_str()
            }),
        );
        // set_ageing
        let entry_date = match get(filters, "ageing_based_on") {
            "Due Date" => date(&row, "due_date").or(b.posting_date),
            "Supplier Invoice Date" => date(&row, "bill_date").or(b.posting_date),
            _ => b.posting_date,
        };
        let (age, buckets, total_due) = ageing(outstanding, entry_date, age_as_on, &ranges);
        row.insert("age".into(), Value::from(age));
        for (i, value) in buckets.iter().enumerate() {
            row.insert(format!("range{i}"), number(*value));
        }
        row.insert("total_due".into(), number(total_due));
        data.push(row);
    }
    Ok(ReportResult {
        columns: columns(account_type, &ranges, on(filters, "show_remarks")),
        result: data,
        ..ReportResult::default()
    })
}

fn columns(account_type: &str, ranges: &[String], show_remarks: bool) -> Vec<Column> {
    let mut columns = Vec::new();
    let mut add = |label: &str, fieldname: &str, fieldtype: &str, options: Option<&str>, width: u32| {
        let mut c = Column::new(fieldname, label, fieldtype);
        c.options = if fieldtype == "Currency" {
            Some("currency".into())
        } else {
            options.map(str::to_string)
        };
        c.width = Some(if fieldtype == "Date" { 90 } else { width });
        columns.push(c);
    };
    add("Posting Date", "posting_date", "Date", None, 120);
    add("Party Type", "party_type", "Link", Some("DocType"), 100);
    add("Party", "party", "Dynamic Link", Some("party_type"), 180);
    let label = match account_type {
        "Receivable" => "Receivable Account",
        "Payable" => "Payable Account",
        _ => "Party Account",
    };
    add(label, "party_account", "Link", Some("Account"), 180);
    if account_type == "Receivable" {
        add(
            "Customer Contact",
            "customer_primary_contact",
            "Link",
            Some("Contact"),
            120,
        );
    }
    add("Cost Center", "cost_center", "Data", None, 120);
    add("Project", "project", "Link", Some("Project"), 120);
    add("Voucher Type", "voucher_type", "Link", Some("DocType"), 120);
    add(
        "Voucher No",
        "voucher_no",
        "Dynamic Link",
        Some("voucher_type"),
        180,
    );
    add("Due Date", "due_date", "Date", None, 120);
    if account_type == "Payable" {
        add("Bill No", "bill_no", "Data", None, 120);
        add("Bill Date", "bill_date", "Date", None, 120);
    }
    add("Invoiced Amount", "invoiced", "Currency", None, 120);
    add("Paid Amount", "paid", "Currency", None, 120);
    let note = if account_type == "Receivable" {
        "Credit Note"
    } else {
        "Debit Note"
    };
    add(note, "credit_note", "Currency", None, 120);
    add("Outstanding Amount", "outstanding", "Currency", None, 120);
    add("Age (Days)", "age", "Int", None, 80);
    // setup_ageing_columns
    add("<0", "range0", "Currency", None, 120);
    let mut previous = 0i64;
    let labels: Vec<String> = ranges.iter().cloned().chain(["Above".to_string()]).collect();
    for (i, current) in labels.iter().enumerate() {
        add(
            &format!("{previous}-{current}"),
            &format!("range{}", i + 1),
            "Currency",
            None,
            120,
        );
        if let Ok(value) = current.parse::<i64>() {
            previous = value + 1;
        }
    }
    add("Currency", "currency", "Link", Some("Currency"), 80);
    if account_type == "Receivable" {
        add("Customer LPO", "po_no", "Data", None, 120);
        add("Territory", "territory", "Link", Some("Territory"), 120);
        add(
            "Customer Group",
            "customer_group",
            "Link",
            Some("Customer Group"),
            120,
        );
    } else {
        add(
            "Supplier Group",
            "supplier_group",
            "Link",
            Some("Supplier Group"),
            120,
        );
    }
    if show_remarks {
        add("Remarks", "remarks", "Text", None, 200);
    }
    columns
}
