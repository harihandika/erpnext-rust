//! Accounts Receivable/Payable Summary (ACC-07-005, ACC-07-003), Account Balance (ACC-07-001), dan Trial Balance
//! (Simple) (ACC-07-055).

use std::collections::{BTreeMap, HashMap};

use erp_accounts_core::controllers::get_fiscal_year;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::cint;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Result, permissions, single};

use super::ledger::{column, day, gl_rows, row, visible};
use super::receivable::{accounts_payable, accounts_receivable, ageing_labels, ranges};
use super::{date, get, list, num, number, on, throw, with_children};
use crate::common::Money;

/// Kolom jumlah yang dijumlahkan per pihak, selain kolom umur.
const AMOUNTS: [&str; 6] = [
    "invoiced",
    "paid",
    "credit_note",
    "outstanding",
    "total_due",
    "future_amount",
];

#[derive(Default)]
struct Party {
    name: String,
    party_type: String,
    totals: HashMap<String, f64>,
    advance: f64,
    currency: String,
    details: BTreeMap<&'static str, Value>,
    sales_persons: Vec<Value>,
}

/// Jumlah baris laporan rinci per pihak, urut kemunculan (`get_party_total`).
fn per_party(rows: &[Row], fields: &[String], sales_partner: bool) -> Vec<Party> {
    let mut positions: HashMap<String, usize> = HashMap::new();
    let mut parties: Vec<Party> = Vec::new();
    for r in rows {
        let name = get(r, "party");
        let position = *positions.entry(name.to_string()).or_insert_with(|| {
            parties.push(Party {
                name: name.into(),
                party_type: get(r, "party_type").into(),
                ..Party::default()
            });
            parties.len() - 1
        });
        let Some(party) = parties.get_mut(position) else {
            continue;
        };
        for field in fields {
            *party.totals.entry(field.clone()).or_default() += num(r, field);
        }
        // Voucher bukan faktur: kelebihan kredit di atas debitnya sendiri adalah uang muka.
        if !matches!(get(r, "voucher_type"), "Sales Invoice" | "Purchase Invoice") {
            party.advance += (num(r, "paid") - num(r, "invoiced")).max(0.0);
        }
        party.currency = get(r, "currency").into();
        let mut details = vec!["territory", "customer_group", "supplier_group"];
        if sales_partner {
            details.push("sales_partner");
        }
        for key in details {
            if !get(r, key).is_empty() {
                party.details.insert(key, Value::from(get(r, key)));
            }
        }
        if !get(r, "sales_person").is_empty() {
            party.sales_persons.push(Value::from(get(r, "sales_person")));
        }
    }
    parties
}

/// Saldo GL per pihak pada akun piutang/utang (`get_gl_balance`).
fn gl_balances(ctx: &mut Ctx<'_>, filters: &Row, account_type: &str) -> Result<HashMap<String, f64>> {
    let company = get(filters, "company").to_string();
    let report_date = date(filters, "report_date").unwrap_or(ctx.now().date());
    let mut party_types: Vec<String> = ctx
        .store
        .find("Party Type", &[("account_type", Value::from(account_type))])?
        .iter()
        .map(|r| get(r, "name").to_string())
        .collect();
    if party_types.is_empty() {
        let fallback = if account_type == "Receivable" {
            "Customer"
        } else {
            "Supplier"
        };
        party_types.push(fallback.into());
    }
    let accounts: Vec<String> = match get(filters, "party_account") {
        "" => ctx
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
            .collect(),
        account => vec![account.to_string()],
    };
    let cost_centers = with_children(ctx, "Cost Center", &list(filters, "cost_center"))?;
    let mut out = HashMap::new();
    for r in gl_rows(ctx, &company)? {
        let matches = date(&r, "posting_date").is_some_and(|d| d <= report_date)
            && party_types.iter().any(|t| t == get(&r, "party_type"))
            && accounts.iter().any(|a| a == get(&r, "account"))
            && (cost_centers.is_empty() || cost_centers.iter().any(|c| c == get(&r, "cost_center")));
        if matches {
            let balance = num(&r, "debit") - num(&r, "credit");
            *out.entry(get(&r, "party").to_string()).or_default() += if account_type == "Payable" {
                -balance
            } else {
                balance
            };
        }
    }
    Ok(out)
}

fn summary(ctx: &mut Ctx<'_>, filters: &Row, account_type: &str) -> Result<ReportResult> {
    let receivable = account_type == "Receivable";
    let mut detail_filters = filters.clone();
    // Subtotal per pihak pada laporan rinci akan terhitung dua kali.
    detail_filters.remove("group_by_party");
    let details = if receivable {
        accounts_receivable(ctx, &detail_filters)?
    } else {
        accounts_payable(ctx, &detail_filters)?
    };
    let ranges = ranges(filters);
    let mut fields: Vec<String> = AMOUNTS.iter().map(|f| (*f).to_string()).collect();
    fields.extend((0..=ranges.len() + 1).map(|i| format!("range{i}")));

    let (settings, naming_field, party_doctype, name_field) = if receivable {
        (
            "Selling Settings",
            "cust_master_name",
            "Customer",
            "customer_name",
        )
    } else {
        ("Buying Settings", "supp_master_name", "Supplier", "supplier_name")
    };
    let naming_series = ctx.registry.has(settings)
        && single::get_value(ctx, settings, naming_field)?.as_str() == Some("Naming Series");
    let show_gl = on(filters, "show_gl_balance");
    let gl = if show_gl {
        gl_balances(ctx, filters, account_type)?
    } else {
        HashMap::new()
    };
    let show_future = on(filters, "show_future_payments");
    let partner = !list(filters, "sales_partner").is_empty();
    let money = Money::of(ctx);

    let mut result = Vec::new();
    for party in per_party(&details.result, &fields, partner) {
        let total = |field: &str| party.totals.get(field).copied().unwrap_or(0.0);
        if money.flt(total("outstanding")) == 0.0 {
            continue;
        }
        let mut line = row([
            ("party", Value::from(party.name.as_str())),
            ("party_type", Value::from(party.party_type.as_str())),
            ("currency", Value::from(party.currency.as_str())),
            ("advance", number(party.advance)),
            ("sales_person", Value::from(party.sales_persons.clone())),
        ]);
        for field in &fields {
            line.insert(field.clone(), number(total(field)));
        }
        // Uang muka ditampilkan terpisah, bukan di kolom Paid.
        line.insert("paid".into(), number(total("paid") - party.advance));
        for (key, value) in &party.details {
            line.insert((*key).into(), value.clone());
        }
        if naming_series && ctx.registry.has(party_doctype) {
            let name = frappe_core::store::get(ctx.store, party_doctype, &party.name)?
                .map(|r| get(&r, name_field).to_string())
                .unwrap_or_default();
            line.insert("party_name".into(), Value::from(name));
        }
        if show_gl {
            let balance = gl.get(&party.name).copied();
            line.insert("gl_balance".into(), balance.map_or(Value::Null, number));
            line.insert(
                "diff".into(),
                number(total("outstanding") - balance.unwrap_or(0.0)),
            );
        }
        if show_future {
            line.insert(
                "remaining_balance".into(),
                number(total("outstanding") - total("future_amount")),
            );
        }
        result.push(line);
    }

    let mut columns = vec![
        column("party_type", "Party Type", "Link", "DocType", 100),
        column("party", "Party", "Dynamic Link", "party_type", 180),
    ];
    if naming_series {
        let label = if receivable {
            "Customer Name"
        } else {
            "Supplier Name"
        };
        columns.push(column("party_name", label, "Data", "", 120));
    }
    let amount = |columns: &mut Vec<Column>, field: &str, label: &str| {
        columns.push(column(field, label, "Currency", "currency", 120));
    };
    amount(&mut columns, "advance", "Advance Amount");
    amount(&mut columns, "invoiced", "Invoiced Amount");
    amount(&mut columns, "paid", "Paid Amount");
    let note = if receivable { "Credit Note" } else { "Debit Note" };
    amount(&mut columns, "credit_note", note);
    amount(&mut columns, "outstanding", "Outstanding Amount");
    if show_gl {
        amount(&mut columns, "gl_balance", "GL Balance");
        amount(&mut columns, "diff", "Difference");
    }
    for (i, label) in ageing_labels(&ranges).iter().enumerate() {
        amount(&mut columns, &format!("range{i}"), label);
    }
    amount(&mut columns, "total_due", "Total Amount Due");
    if show_future {
        amount(&mut columns, "future_amount", "Future Payment Amount");
        amount(&mut columns, "remaining_balance", "Remaining Balance");
    }
    if receivable {
        columns.push(column("territory", "Territory", "Link", "Territory", 120));
        columns.push(column(
            "customer_group",
            "Customer Group",
            "Link",
            "Customer Group",
            120,
        ));
        if on(filters, "show_sales_person") {
            columns.push(column("sales_person", "Sales Person", "Data", "", 120));
        }
        if partner {
            columns.push(column("sales_partner", "Sales Partner", "Data", "", 120));
        }
    } else {
        columns.push(column(
            "supplier_group",
            "Supplier Group",
            "Link",
            "Supplier Group",
            120,
        ));
    }
    columns.push(column("currency", "Currency", "Link", "Currency", 80));
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}

/// Accounts Receivable Summary.
pub fn receivable_summary(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    summary(ctx, filters, "Receivable")
}

/// Accounts Payable Summary.
pub fn payable_summary(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    summary(ctx, filters, "Payable")
}

/// Account Balance: saldo tiap akun per `report_date`; akun laba rugi sejak awal tahun buku.
pub fn account_balance(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let wanted: Vec<(&str, Value)> = ["account_type", "company", "root_type"]
        .into_iter()
        .filter(|k| !get(filters, k).is_empty())
        .map(|k| (k, Value::from(get(filters, k))))
        .collect();
    let mut accounts = permissions::get_list(ctx, "Account", &wanted)?;
    accounts.sort_by(|a, b| get(a, "name").cmp(get(b, "name")));
    let report_date = date(filters, "report_date").unwrap_or(ctx.now().date());
    let entries = ctx.store.find("GL Entry", &[("is_cancelled", Value::from(0))])?;
    let entries = visible(ctx, "GL Entry", entries)?;
    let money = Money::of(ctx);
    let mut result = Vec::new();
    for account in accounts {
        let name = get(&account, "name").to_string();
        let company = get(&account, "company").to_string();
        let currency = get(&account, "account_currency").to_string();
        let balance_sheet = get(&account, "report_type") == "Balance Sheet";
        let year_start = get_fiscal_year(ctx, report_date, Some(&company))
            .map(|y| y.1)
            .ok();
        // `get_balance_on`: tanggal di luar tahun buku mana pun dianggap bersaldo nol.
        let known = balance_sheet
            || get_fiscal_year(ctx, report_date, None).is_ok()
            || report_date > ctx.now().date();
        let start = if balance_sheet {
            None
        } else {
            year_start.filter(|_| get(&account, "report_type") == "Profit and Loss")
        };
        let group = account.get("is_group").is_some_and(|v| cint(v, 0) != 0);
        let names = if group {
            with_children(ctx, "Account", std::slice::from_ref(&name))?
        } else {
            vec![name.clone()]
        };
        let company_currency = super::company_currency(ctx, &company)?;
        let (debit, credit) = if group && currency == company_currency {
            ("debit", "credit")
        } else {
            ("debit_in_account_currency", "credit_in_account_currency")
        };
        let balance: f64 = entries
            .iter()
            .filter(|r| {
                known
                    && names.iter().any(|n| n == get(r, "account"))
                    && get(r, "finance_book").is_empty()
                    && date(r, "posting_date")
                        .is_some_and(|d| d <= report_date && start.is_none_or(|s| d >= s))
            })
            .map(|r| money.flt(num(r, debit)) - money.flt(num(r, credit)))
            .sum();
        result.push(row([
            ("account", Value::from(name)),
            ("balance", number(money.flt(balance))),
            ("currency", Value::from(currency)),
        ]));
    }
    Ok(ReportResult {
        columns: vec![
            column("account", "Account", "Link", "Account", 200),
            column("currency", "Currency", "Link", "Currency", 100),
            column("balance", "Balance", "Currency", "currency", 100),
        ],
        result,
        ..ReportResult::default()
    })
}

/// (tahun buku, tanggal, akun, finance book).
type SimpleKey = (String, Option<NaiveDate>, String, String);

/// Trial Balance (Simple): debit dan kredit per tahun buku, tanggal, akun, dan finance book.
pub fn trial_balance_simple(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let company = get(filters, "company").to_string();
    if company.is_empty() {
        return throw("Company is mandatory");
    }
    let mut totals: BTreeMap<SimpleKey, (f64, f64)> = BTreeMap::new();
    for r in gl_rows(ctx, &company)? {
        let key = (
            get(&r, "fiscal_year").to_string(),
            date(&r, "posting_date"),
            get(&r, "account").to_string(),
            get(&r, "finance_book").to_string(),
        );
        let total = totals.entry(key).or_default();
        total.0 += num(&r, "debit");
        total.1 += num(&r, "credit");
    }
    let money = Money::of(ctx);
    let result = totals
        .into_iter()
        .map(
            |((fiscal_year, posting_date, account, finance_book), (debit, credit))| {
                row([
                    ("Fiscal Year", Value::from(fiscal_year)),
                    ("Company", Value::from(company.as_str())),
                    ("Posting Date", day(posting_date)),
                    ("Account", Value::from(account)),
                    ("Debit", number(money.flt(debit))),
                    ("Credit", number(money.flt(credit))),
                    ("Finance Book", Value::from(finance_book)),
                ])
            },
        )
        .collect();
    Ok(ReportResult {
        columns: vec![
            column("Fiscal Year", "Fiscal Year", "Data", "", 80),
            column("Company", "Company", "Data", "", 220),
            column("Posting Date", "Posting Date", "Date", "", 100),
            column("Account", "Account", "Link", "Account", 380),
            column("Debit", "Debit", "Currency", "", 140),
            column("Credit", "Credit", "Currency", "", 140),
            column("Finance Book", "Finance Book", "Link", "Finance Book", 140),
        ],
        result,
        ..ReportResult::default()
    })
}
