//! Laporan buku besar sederhana: Voucher-wise Balance (ACC-07-057), Day Book (ACC-07-024), Payment Ledger
//! (ACC-07-038), dan Trial Balance for Party (ACC-07-056).
//!
//! `build_match_conditions` diganti penyaringan baris dengan User Permission.

use std::collections::{BTreeMap, HashMap};

use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::Value;
use frappe_core::report::{Column, ReportResult};
use frappe_core::store::Row;
use frappe_core::{Ctx, Error, Perm, Result, permissions, single};

use super::{
    company_currency, date, get, list, name_map, num, number, on, throw, trial_balance, validate_date_range,
    with_children,
};
use crate::common::{Money, permitted};

const GL: &str = "GL Entry";
const PLE: &str = "Payment Ledger Entry";

pub(super) fn column(fieldname: &str, label: &str, fieldtype: &str, options: &str, width: u32) -> Column {
    Column {
        fieldname: fieldname.into(),
        label: label.into(),
        fieldtype: fieldtype.into(),
        options: Some(options.to_string()).filter(|o| !o.is_empty()),
        width: Some(width),
        ..Column::default()
    }
}

pub(super) fn row<const N: usize>(cells: [(&str, Value); N]) -> Row {
    cells.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

pub(super) fn day(value: Option<NaiveDate>) -> Value {
    value.map_or(Value::Null, |d| Value::from(d.to_string()))
}

fn mandatory_company(filters: &Row) -> Result<String> {
    match get(filters, "company") {
        "" => throw("Company is mandatory"),
        company => Ok(company.into()),
    }
}

/// `validate_company_permission`: role pada Company dan User Permission atas Company saja.
pub(super) fn company_permitted(ctx: &mut Ctx<'_>, company: &str) -> Result<()> {
    let denied = || {
        Err(Error::PermissionDenied(format!(
            "You are not permitted to view {company}"
        )))
    };
    if company.is_empty() || ctx.flags.ignore_permissions {
        return Ok(());
    }
    let allowed: Vec<String> = permissions::user_permissions(ctx)?
        .get("Company")
        .map(|rules| {
            rules
                .iter()
                .filter(|r| r.applicable_for.is_empty() || r.applicable_for == "Company")
                .map(|r| r.doc.clone())
                .collect()
        })
        .unwrap_or_default();
    if !permitted(ctx, "Company", Perm::Select, "")?
        || (!allowed.is_empty() && !allowed.iter().any(|c| c == company))
    {
        return denied();
    }
    Ok(())
}

/// Baris yang boleh dilihat pengguna (User Permission pada Link-nya).
pub(super) fn visible(ctx: &mut Ctx<'_>, doctype: &str, rows: Vec<Row>) -> Result<Vec<Row>> {
    if ctx.flags.ignore_permissions || permissions::user_permissions(ctx)?.is_empty() {
        return Ok(rows);
    }
    let mut out = Vec::new();
    for r in rows {
        if permissions::has_permission(ctx, doctype, Perm::Read, Some(&r))? {
            out.push(r);
        }
    }
    Ok(out)
}

/// GL Entry aktif satu Company.
pub(super) fn gl_rows(ctx: &mut Ctx<'_>, company: &str) -> Result<Vec<Row>> {
    let rows = ctx.store.find(GL, &[("company", Value::from(company))])?;
    let rows = rows.into_iter().filter(|r| !on(r, "is_cancelled")).collect();
    visible(ctx, GL, rows)
}

fn within(r: &Row, from: Option<NaiveDate>, to: Option<NaiveDate>) -> bool {
    let posting = date(r, "posting_date");
    from.is_none_or(|f| posting.is_some_and(|d| d >= f)) && to.is_none_or(|t| posting.is_some_and(|d| d <= t))
}

/// Voucher-wise Balance: voucher yang debit dan kreditnya tidak sama.
pub fn voucher_wise_balance(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    validate_date_range(filters)?;
    let company = mandatory_company(filters)?;
    company_permitted(ctx, &company)?;
    let (from, to) = (date(filters, "from_date"), date(filters, "to_date"));
    let voucher_type = get(filters, "voucher_type");
    let mut totals: BTreeMap<(String, String), (f64, f64)> = BTreeMap::new();
    for r in gl_rows(ctx, &company)? {
        if !within(&r, from, to) || (!voucher_type.is_empty() && get(&r, "voucher_type") != voucher_type) {
            continue;
        }
        let total = totals
            .entry((get(&r, "voucher_type").into(), get(&r, "voucher_no").into()))
            .or_default();
        total.0 += num(&r, "debit");
        total.1 += num(&r, "credit");
    }
    let money = Money::of(ctx);
    let result = totals
        .into_iter()
        .map(|(key, (debit, credit))| (key, money.flt(debit), money.flt(credit)))
        .filter(|(_, debit, credit)| debit != credit)
        .map(|((voucher_type, voucher_no), debit, credit)| {
            row([
                ("voucher_type", Value::from(voucher_type)),
                ("voucher_no", Value::from(voucher_no)),
                ("debit", number(debit)),
                ("credit", number(credit)),
            ])
        })
        .collect();
    Ok(ReportResult {
        columns: vec![
            column("voucher_type", "Voucher Type", "Link", "DocType", 300),
            column("voucher_no", "Voucher No", "Dynamic Link", "voucher_type", 300),
            column("debit", "Debit", "Currency", "currency", 300),
            column("credit", "Credit", "Currency", "currency", 300),
        ],
        result,
        ..ReportResult::default()
    })
}

/// Satu baris akun/pihak dari satu voucher.
struct Leg {
    account: String,
    party_type: String,
    party: String,
    posting_date: Option<NaiveDate>,
    creation: String,
    remarks: String,
    debit: f64,
    credit: f64,
}

struct Voucher {
    voucher_type: String,
    voucher_no: String,
    legs: Vec<Leg>,
}

/// Leg per (voucher, akun, pihak), dikelompokkan per voucher urut tanggal lalu waktu dibuat.
fn vouchers(rows: &[Row]) -> Vec<Voucher> {
    let mut legs: BTreeMap<[&str; 5], Leg> = BTreeMap::new();
    for r in rows {
        let key = ["voucher_type", "voucher_no", "account", "party_type", "party"].map(|k| get(r, k));
        let posting_date = date(r, "posting_date");
        let creation = get(r, "creation").to_string();
        let leg = legs.entry(key).or_insert_with(|| Leg {
            account: key[2].into(),
            party_type: key[3].into(),
            party: key[4].into(),
            posting_date,
            creation: creation.clone(),
            remarks: String::new(),
            debit: 0.0,
            credit: 0.0,
        });
        leg.posting_date = leg.posting_date.min(posting_date);
        leg.creation = leg.creation.clone().min(creation);
        if get(r, "remarks") > leg.remarks.as_str() {
            leg.remarks = get(r, "remarks").into();
        }
        leg.debit += num(r, "debit");
        leg.credit += num(r, "credit");
    }
    let mut ordered: Vec<([&str; 5], Leg)> = legs.into_iter().collect();
    ordered.sort_by(|a, b| (a.1.posting_date, &a.1.creation).cmp(&(b.1.posting_date, &b.1.creation)));
    let mut positions: HashMap<(&str, &str), usize> = HashMap::new();
    let mut out: Vec<Voucher> = Vec::new();
    for (key, leg) in ordered {
        let position = *positions.entry((key[0], key[1])).or_insert_with(|| {
            out.push(Voucher {
                voucher_type: key[0].into(),
                voucher_no: key[1].into(),
                legs: Vec::new(),
            });
            out.len() - 1
        });
        if let Some(voucher) = out.get_mut(position) {
            voucher.legs.push(leg);
        }
    }
    out
}

fn sides(balance: f64) -> [(&'static str, Value); 2] {
    let shown = |value: f64| if value > 0.0 { number(value) } else { Value::Null };
    [("debit", shown(balance)), ("credit", shown(-balance))]
}

/// Day Book: satu baris per voucher; `detailed` menambah baris anak per akun/pihak.
pub fn day_book(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let company = mandatory_company(filters)?;
    validate_date_range(filters)?;
    let (from, to) = (date(filters, "from_date"), date(filters, "to_date"));
    let default_book = frappe_core::store::get(ctx.store, "Company", &company)?
        .map(|r| get(&r, "default_finance_book").to_string())
        .unwrap_or_default();
    let voucher_type = get(filters, "voucher_type");
    let rows: Vec<Row> = gl_rows(ctx, &company)?
        .into_iter()
        .filter(|r| {
            let book = get(r, "finance_book");
            within(r, from, to)
                && (book.is_empty() || book == default_book)
                && (voucher_type.is_empty() || get(r, "voucher_type") == voucher_type)
        })
        .collect();
    let mut names = HashMap::new();
    for (party_type, field) in [
        ("Customer", "customer_name"),
        ("Supplier", "supplier_name"),
        ("Employee", "employee_name"),
    ] {
        names.insert(party_type, name_map(ctx, party_type, field)?);
    }
    let particulars = |leg: &Leg| {
        names
            .get(leg.party_type.as_str())
            .and_then(|m| m.get(&leg.party))
            .filter(|n| !n.is_empty())
            .cloned()
            .unwrap_or_else(|| {
                if leg.party.is_empty() {
                    leg.account.clone()
                } else {
                    leg.party.clone()
                }
            })
    };
    let money = Money::of(ctx);
    let detailed = on(filters, "detailed");
    let mut result = Vec::new();
    for voucher in vouchers(&rows) {
        let balance = |leg: &Leg| money.flt(leg.debit - leg.credit);
        // Leg utama: yang berpihak; bila tidak ada, sisi debit. Seri: yang pertama.
        let with_party = voucher.legs.iter().any(|l| !l.party.is_empty());
        let debit_side = voucher.legs.iter().any(|l| balance(l) > 0.0);
        let main = voucher
            .legs
            .iter()
            .filter(|l| {
                if with_party {
                    !l.party.is_empty()
                } else {
                    !debit_side || balance(l) > 0.0
                }
            })
            .reduce(|best, leg| {
                if balance(leg).abs() > balance(best).abs() {
                    leg
                } else {
                    best
                }
            });
        let Some(main) = main else {
            continue;
        };
        let key = format!("{}::{}", voucher.voucher_type, voucher.voucher_no);
        let mut head = row([
            ("voucher", Value::from(key.as_str())),
            ("indent", Value::from(0)),
            ("posting_date", day(main.posting_date)),
            ("particulars", Value::from(particulars(main))),
            ("voucher_type", Value::from(voucher.voucher_type.as_str())),
            ("voucher_no", Value::from(voucher.voucher_no.as_str())),
            ("remarks", Value::from(main.remarks.as_str())),
        ]);
        head.extend(sides(balance(main)).map(|(k, v)| (k.to_string(), v)));
        result.push(head);
        if !detailed {
            continue;
        }
        for (idx, leg) in voucher.legs.iter().enumerate() {
            if balance(leg) == 0.0 {
                continue;
            }
            let mut line = row([
                ("voucher", Value::from(format!("{key}::{idx}"))),
                ("parent_voucher", Value::from(key.as_str())),
                ("indent", Value::from(1)),
                ("particulars", Value::from(particulars(leg))),
                ("account", Value::from(leg.account.as_str())),
            ]);
            line.extend(sides(balance(leg)).map(|(k, v)| (k.to_string(), v)));
            result.push(line);
        }
    }
    let mut columns = vec![
        column("posting_date", "Date", "Date", "", 120),
        column("particulars", "Particulars", "Data", "", 260),
        column("voucher_type", "Voucher Type", "Link", "DocType", 140),
        column("voucher_no", "Voucher No", "Dynamic Link", "voucher_type", 200),
        column("debit", "Debit", "Currency", "", 140),
        column("credit", "Credit", "Currency", "", 140),
    ];
    if on(filters, "show_remarks") {
        columns.push(column("remarks", "Remarks", "Data", "", 300));
    }
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}

/// User Permission atas pihak: Dynamic Link tidak disaring otomatis.
fn party_permitted(ctx: &mut Ctx<'_>, rows: Vec<Row>) -> Result<Vec<Row>> {
    let rules = permissions::user_permissions(ctx)?;
    if rules.is_empty() || ctx.flags.ignore_permissions || !ctx.registry.has("Party Type") {
        return Ok(rows);
    }
    let strict = ctx.permission.strict_user_permissions;
    let mut limited: HashMap<String, Vec<String>> = HashMap::new();
    for party_type in ctx.store.find("Party Type", &[])? {
        let party_type = get(&party_type, "name");
        let allowed: Vec<String> = rules
            .get(party_type)
            .map(|rules| {
                rules
                    .iter()
                    .filter(|r| r.applicable_for.is_empty() || r.applicable_for == PLE)
                    .map(|r| r.doc.clone())
                    .collect()
            })
            .unwrap_or_default();
        if !allowed.is_empty() {
            limited.insert(party_type.to_string(), allowed);
        }
    }
    Ok(rows
        .into_iter()
        .filter(|r| {
            limited.get(get(r, "party_type")).is_none_or(|allowed| {
                let party = get(r, "party");
                (!strict && party.is_empty()) || allowed.iter().any(|p| p == party)
            })
        })
        .collect())
}

/// Payment Ledger: entri per voucher lawan (atau per pihak) beserta baris saldonya.
pub fn payment_ledger(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let (from, to) = (
        date(filters, "period_start_date"),
        date(filters, "period_end_date"),
    );
    if from.zip(to).is_some_and(|(f, t)| f > t) {
        return throw("From Date must be before To Date");
    }
    let accounts = list(filters, "account");
    let parties = list(filters, "party");
    let matches = |r: &Row, key: &str| {
        let wanted = get(filters, key);
        wanted.is_empty() || get(r, key) == wanted
    };
    let rows: Vec<Row> = ctx
        .store
        .find(PLE, &[])?
        .into_iter()
        .filter(|r| {
            matches(r, "company")
                && matches(r, "voucher_no")
                && matches(r, "party_type")
                && within(r, from, to)
                && (accounts.is_empty() || accounts.iter().any(|a| a == get(r, "account")))
                && (parties.is_empty() || parties.iter().any(|p| p == get(r, "party")))
                && (get(filters, "against_voucher_no").is_empty()
                    || get(r, "against_voucher_no") == get(filters, "against_voucher_no"))
                && (on(filters, "show_cancelled_entries") || !on(r, "delinked"))
        })
        .collect();
    let rows = party_permitted(ctx, rows)?;
    let mut rows = visible(ctx, PLE, rows)?;
    rows.sort_by(|a, b| {
        (date(a, "posting_date"), get(a, "creation")).cmp(&(date(b, "posting_date"), get(b, "creation")))
    });

    let by_party = on(filters, "group_party");
    let in_account_currency = on(filters, "include_account_currency");
    let mut positions: HashMap<Vec<String>, usize> = HashMap::new();
    // (entri naik, entri turun) per kelompok, urut kemunculan.
    let mut groups: Vec<(Vec<&Row>, Vec<&Row>)> = Vec::new();
    for r in &rows {
        let fields: &[&str] = if by_party {
            &["party_type", "party"]
        } else {
            &["against_voucher_type", "against_voucher_no", "party"]
        };
        let key = fields.iter().map(|k| get(r, k).to_string()).collect();
        let position = *positions.entry(key).or_insert_with(|| {
            groups.push((Vec::new(), Vec::new()));
            groups.len() - 1
        });
        if let Some((increase, decrease)) = groups.get_mut(position) {
            if num(r, "amount") > 0.0 {
                increase.push(r);
            } else {
                decrease.push(r);
            }
        }
    }

    let mut result = Vec::new();
    for (increase, decrease) in groups {
        let entries: Vec<&Row> = increase.into_iter().chain(decrease).collect();
        let Some(first) = entries.first() else {
            continue;
        };
        let currency = Value::from(get(first, "account_currency"));
        let company = Value::from(get(first, "company"));
        for r in &entries {
            let mut line: Row = [
                "account",
                "party_type",
                "party",
                "voucher_type",
                "voucher_no",
                "against_voucher_type",
                "against_voucher_no",
                "company",
            ]
            .iter()
            .map(|k| (k.to_string(), Value::from(get(r, k))))
            .collect();
            line.insert("posting_date".into(), day(date(r, "posting_date")));
            line.insert("amount".into(), number(num(r, "amount")));
            line.insert("currency".into(), Value::from(get(r, "account_currency")));
            if in_account_currency {
                line.insert(
                    "amount_in_account_currency".into(),
                    number(num(r, "amount_in_account_currency")),
                );
            }
            result.push(line);
        }
        let sum = |key: &str| entries.iter().map(|r| num(r, key)).sum::<f64>();
        let mut total = row([
            ("against_voucher_no", Value::from("Outstanding:")),
            ("amount", number(sum("amount"))),
            ("currency", currency.clone()),
            ("company", company.clone()),
        ]);
        if in_account_currency {
            total.insert(
                "amount_in_account_currency".into(),
                number(sum("amount_in_account_currency")),
            );
        }
        result.push(total);
        result.push(row([("currency", currency), ("company", company)]));
    }

    let mut columns = vec![
        column("posting_date", "Posting Date", "Date", "", 100),
        column("account", "Account", "data", "", 100),
        column("party_type", "Party Type", "Link", "DocType", 100),
        column("party", "Party", "Dynamic Link", "party_type", 100),
        column("voucher_type", "Voucher Type", "Link", "DocType", 100),
        column("voucher_no", "Voucher No", "Dynamic Link", "voucher_type", 100),
        column(
            "against_voucher_type",
            "Against Voucher Type",
            "Link",
            "DocType",
            100,
        ),
        column(
            "against_voucher_no",
            "Against Voucher No",
            "Dynamic Link",
            "against_voucher_type",
            100,
        ),
        column(
            "amount",
            "Amount",
            "Currency",
            "Company:company:default_currency",
            100,
        ),
    ];
    if in_account_currency {
        columns.push(column(
            "amount_in_account_currency",
            "Amount in Account Currency",
            "Currency",
            "currency",
            100,
        ));
    }
    columns.push(column("currency", "Currency", "Link", "Currency", 100));
    Ok(ReportResult {
        columns,
        result,
        ..ReportResult::default()
    })
}

/// `toggle_debit_credit`: hanya sisi yang lebih besar yang tersisa.
fn net(debit: f64, credit: f64) -> (f64, f64) {
    if debit > credit {
        (debit - credit, 0.0)
    } else {
        (0.0, credit - debit)
    }
}

/// Nama pihak ditampilkan bila penamaan master memakai naming series.
fn shows_party_name(ctx: &mut Ctx<'_>, party_type: &str) -> Result<bool> {
    let (settings, field) = match party_type {
        "Customer" => ("Selling Settings", "cust_master_name"),
        "Supplier" => ("Buying Settings", "supp_master_name"),
        _ => return Ok(true),
    };
    Ok(ctx.registry.has(settings)
        && single::get_value(ctx, settings, field)?.as_str() == Some("Naming Series"))
}

type Totals = HashMap<String, (f64, f64)>;

/// Jumlah debit dan kredit per pihak untuk baris yang lolos `keep`.
fn per_party(rows: &[Row], keep: impl Fn(&Row) -> bool) -> Totals {
    let mut out = Totals::new();
    for r in rows.iter().filter(|r| keep(r)) {
        let total = out.entry(get(r, "party").to_string()).or_default();
        total.0 += num(r, "debit");
        total.1 += num(r, "credit");
    }
    out
}

/// Trial Balance for Party: saldo awal, mutasi, dan saldo akhir per pihak.
pub fn trial_balance_for_party(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    company_permitted(ctx, get(filters, "company"))?;
    let (filters, message) = trial_balance::validate_filters(ctx, filters)?;
    let company = get(&filters, "company").to_string();
    let party_type = get(&filters, "party_type").to_string();
    if party_type.is_empty() {
        return throw("Party Type is mandatory");
    }
    let (from, to) = (date(&filters, "from_date"), date(&filters, "to_date"));
    let show_name = shows_party_name(ctx, &party_type)?;
    let name_field = match party_type.as_str() {
        "Customer" => "customer_name",
        "Supplier" => "supplier_name",
        "Employee" => "employee_name",
        "Member" => "member_name",
        "Shareholder" => "title",
        _ => "name",
    };
    let wanted = get(&filters, "party");
    let name_filter: Vec<(&str, Value)> = Some(wanted)
        .filter(|p| !p.is_empty())
        .map(|p| ("name", Value::from(p)))
        .into_iter()
        .collect();
    let mut parties = permissions::get_list(ctx, &party_type, &name_filter)?;
    parties.sort_by(|a, b| get(a, "name").cmp(get(b, "name")));

    let account = get(&filters, "account").to_string();
    let accounts = if account.is_empty() {
        Vec::new()
    } else {
        with_children(ctx, "Account", &[account])?
    };
    // Finance book hanya disaring bila ada Finance Book.
    let books = if ctx.registry.has("Finance Book") && !ctx.store.find("Finance Book", &[])?.is_empty() {
        let chosen = get(&filters, "finance_book").to_string();
        let mut books = vec![chosen.clone()];
        if on(&filters, "include_default_book_entries") {
            let fb = frappe_core::store::get(ctx.store, "Company", &company)?
                .map(|r| get(&r, "default_finance_book").to_string())
                .unwrap_or_default();
            if !chosen.is_empty() && !fb.is_empty() && chosen != fb {
                return throw("To use a different finance book, please uncheck 'Include Default FB Entries'");
            }
            books.push(fb);
        }
        Some(books)
    } else {
        None
    };
    let rows: Vec<Row> = gl_rows(ctx, &company)?
        .into_iter()
        .filter(|r| {
            let book = get(r, "finance_book");
            get(r, "party_type") == party_type
                && !get(r, "party").is_empty()
                && (accounts.is_empty() || accounts.iter().any(|a| a == get(r, "account")))
                && books
                    .as_ref()
                    .is_none_or(|b| book.is_empty() || b.iter().any(|x| x == book))
        })
        .collect();
    let opening = |r: &Row| get(r, "is_opening") == "Yes";
    let before = per_party(&rows, |r| {
        date(r, "posting_date").is_some_and(|d| from.is_some_and(|f| d < f))
            || (opening(r) && within(r, None, to))
    });
    let during = per_party(&rows, |r| !opening(r) && within(r, from, to));

    let currency = company_currency(ctx, &company)?;
    let money = Money::of(ctx);
    let exclude_zero = on(&filters, "exclude_zero_balance_parties");
    let show_zero = on(&filters, "show_zero_values");
    const AMOUNTS: [&str; 6] = [
        "opening_debit",
        "opening_credit",
        "debit",
        "credit",
        "closing_debit",
        "closing_credit",
    ];
    let mut totals = [0.0; 6];
    let mut result = Vec::new();
    for party in parties {
        let name = get(&party, "name");
        let (debit_before, credit_before) = before.get(name).copied().unwrap_or_default();
        let (opening_debit, opening_credit) = net(debit_before, credit_before);
        let (opening_debit, opening_credit) = (money.flt(opening_debit), money.flt(opening_credit));
        let (debit, credit) = during.get(name).copied().unwrap_or_default();
        let (debit, credit) = (money.flt(debit), money.flt(credit));
        let (closing_debit, closing_credit) = net(opening_debit + debit, opening_credit + credit);
        let values = [
            opening_debit,
            opening_credit,
            debit,
            credit,
            money.flt(closing_debit),
            money.flt(closing_credit),
        ];
        if exclude_zero && values[4] == 0.0 && values[5] == 0.0 {
            continue;
        }
        if !show_zero && values.iter().all(|v| *v == 0.0) {
            continue;
        }
        let mut line = row([
            ("party", Value::from(name)),
            ("currency", Value::from(currency.as_str())),
        ]);
        if show_name {
            line.insert("party_name".into(), Value::from(get(&party, name_field)));
        }
        for ((field, value), total) in AMOUNTS.iter().zip(values).zip(totals.iter_mut()) {
            line.insert((*field).into(), number(value));
            *total += value;
        }
        result.push(line);
    }
    let mut total_row = row([
        ("party", Value::from("'Totals'")),
        ("currency", Value::from(currency.as_str())),
    ]);
    for (field, total) in AMOUNTS.iter().zip(totals) {
        total_row.insert((*field).into(), number(total));
    }
    result.push(total_row);

    let mut columns = vec![column("party", &party_type, "Link", &party_type, 200)];
    if show_name {
        columns.push(column(
            "party_name",
            &format!("{party_type} Name"),
            "Data",
            "",
            200,
        ));
    }
    for (field, label) in AMOUNTS.iter().zip([
        "Opening (Dr)",
        "Opening (Cr)",
        "Debit",
        "Credit",
        "Closing (Dr)",
        "Closing (Cr)",
    ]) {
        columns.push(column(field, label, "Currency", "currency", 120));
    }
    columns.push(column("currency", "Currency", "Link", "Currency", 100));
    Ok(ReportResult {
        columns,
        result,
        message,
        ..ReportResult::default()
    })
}
