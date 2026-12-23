//! Invalid Ledger Entries (ACC-07-034) dan General and Payment Ledger Comparison (ACC-07-030): pemeriksaan
//! keutuhan buku besar.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use frappe_core::meta::serde_json::Value;
use frappe_core::report::ReportResult;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Result, permissions};

use super::ledger::{column, row};
use super::{date, get, list, name_map, num, number, throw, validate_date_range};

const GL: &str = "GL Entry";
const PLE: &str = "Payment Ledger Entry";

fn within(r: &Row, filters: &Row, from: &str, to: &str) -> bool {
    let posting = date(r, "posting_date");
    date(filters, from).is_none_or(|f| posting.is_some_and(|d| d >= f))
        && date(filters, to).is_none_or(|t| posting.is_some_and(|d| d <= t))
}

/// Invalid Ledger Entries: voucher yang masih punya baris buku besar aktif padahal tidak tersubmit atau sudah
/// dihapus.
pub fn invalid_ledger_entries(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let company = get(filters, "company").to_string();
    if company.is_empty() {
        return throw("Company is mandatory");
    }
    validate_date_range(filters)?;
    let accounts = list(filters, "account");
    let wanted = get(filters, "voucher_no");
    let mut active: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (ledger, inactive, against_no) in [
        (GL, "is_cancelled", "against_voucher"),
        (PLE, "delinked", "against_voucher_no"),
    ] {
        for r in ctx
            .store
            .find(ledger, &[("company", Value::from(company.as_str()))])?
        {
            if num(&r, inactive) != 0.0
                || !within(&r, filters, "from_date", "to_date")
                || (!accounts.is_empty() && !accounts.iter().any(|a| a == get(&r, "account")))
            {
                continue;
            }
            for (kind, number_field) in [
                ("voucher_type", "voucher_no"),
                ("against_voucher_type", against_no),
            ] {
                let (kind, name) = (get(&r, kind), get(&r, number_field));
                if !kind.is_empty() && !name.is_empty() && (wanted.is_empty() || name == wanted) {
                    active.entry(kind.into()).or_default().insert(name.into());
                }
            }
        }
    }
    let mut result = Vec::new();
    for (voucher_type, names) in active {
        if !ctx.registry.has(&voucher_type) {
            continue;
        }
        let submitted: HashSet<String> = ctx
            .store
            .find(&voucher_type, &[("docstatus", Value::from(1))])?
            .iter()
            .map(|r| get(r, "name").to_string())
            .collect();
        for name in names.into_iter().filter(|n| !submitted.contains(n)) {
            result.push(row([
                ("voucher_type", Value::from(voucher_type.as_str())),
                ("voucher_no", Value::from(name)),
            ]));
        }
    }
    Ok(ReportResult {
        columns: vec![
            column("voucher_type", "Voucher Type", "Link", "DocType", 140),
            column("voucher_no", "Voucher No", "Dynamic Link", "voucher_type", 180),
        ],
        result,
        ..ReportResult::default()
    })
}

/// (company, account, voucher_type, voucher_no, party_type, party, against_voucher_type, against_voucher_no).
type Key = [String; 8];
/// Saldo dalam mata uang company dan mata uang akun.
type Amounts = (f64, f64);

fn add(map: &mut BTreeMap<Key, Amounts>, key: Key, amounts: Amounts) {
    let total = map.entry(key).or_default();
    total.0 += amounts.0;
    total.1 += amounts.1;
}

/// Akun piutang (`true`) dan utang (`false`) yang diperiksa.
fn party_accounts(ctx: &mut Ctx<'_>, filters: &Row, company: &str) -> Result<HashMap<String, bool>> {
    let chosen = list(filters, "account");
    let rows = if chosen.is_empty() {
        ctx.store.find("Account", &[("company", Value::from(company))])?
    } else {
        ctx.store.find("Account", &[])?
    };
    Ok(rows
        .iter()
        .filter_map(|a| {
            let (name, kind) = (get(a, "name"), get(a, "account_type"));
            let included = if chosen.is_empty() {
                matches!(kind, "Receivable" | "Payable")
            } else {
                chosen.iter().any(|c| c == name)
            };
            included.then(|| (name.to_string(), kind == "Receivable"))
        })
        .collect())
}

/// Saldo aktif satu buku besar per kunci.
fn ledger_balances(
    ctx: &mut Ctx<'_>,
    filters: &Row,
    company: &str,
    ledger: &str,
    accounts: &HashMap<String, bool>,
) -> Result<BTreeMap<Key, Amounts>> {
    let general = ledger == GL;
    let inactive = if general { "is_cancelled" } else { "delinked" };
    let mut out = BTreeMap::new();
    for r in ctx.store.find(ledger, &[("company", Value::from(company))])? {
        let Some(receivable) = accounts.get(get(&r, "account")) else {
            continue;
        };
        let matches = |key: &str| get(filters, key).is_empty() || get(&r, key) == get(filters, key);
        if num(&r, inactive) != 0.0
            || !matches("voucher_no")
            || !matches("party_type")
            || !matches("party")
            || !within(&r, filters, "period_start_date", "period_end_date")
        {
            continue;
        }
        let fields = [
            "company",
            "account",
            "voucher_type",
            "voucher_no",
            "party_type",
            "party",
        ];
        let mut key: Key = Default::default();
        for (slot, field) in key.iter_mut().zip(fields) {
            *slot = get(&r, field).into();
        }
        let amounts = if general {
            // Sisa tak teralokasi tidak punya lawan di GL tetapi menunjuk dirinya di Payment Ledger.
            let or_own = |against: &str, own: &str| match get(&r, against) {
                "" => get(&r, own).to_string(),
                value => value.to_string(),
            };
            key[6] = or_own("against_voucher_type", "voucher_type");
            key[7] = or_own("against_voucher", "voucher_no");
            let amounts = (
                num(&r, "debit") - num(&r, "credit"),
                num(&r, "debit_in_account_currency") - num(&r, "credit_in_account_currency"),
            );
            if *receivable {
                amounts
            } else {
                (-amounts.0, -amounts.1)
            }
        } else {
            key[6] = get(&r, "against_voucher_type").into();
            key[7] = get(&r, "against_voucher_no").into();
            (num(&r, "amount"), num(&r, "amount_in_account_currency"))
        };
        add(&mut out, key, amounts);
    }
    Ok(out)
}

/// Alokasi hasil rekonsiliasi (Payment Ledger pindah ke invoice, GL tetap tak teralokasi) dihitung pada baris
/// tak teralokasi voucher itu.
fn fold_reconciled(gl: &BTreeMap<Key, Amounts>, ple: BTreeMap<Key, Amounts>) -> BTreeMap<Key, Amounts> {
    let mut out = BTreeMap::new();
    for (key, amounts) in ple {
        let mut unallocated = key.clone();
        unallocated[6] = key[2].clone();
        unallocated[7] = key[3].clone();
        let key = if !gl.contains_key(&key) && gl.contains_key(&unallocated) {
            unallocated
        } else {
            key
        };
        add(&mut out, key, amounts);
    }
    out
}

/// Pihak yang boleh dibaca pengguna; baris tanpa pihak ikut dibuang.
fn permitted_parties(ctx: &mut Ctx<'_>, keys: &[Key]) -> Result<HashSet<(String, String)>> {
    let types: BTreeSet<&str> = keys.iter().map(|k| k[4].as_str()).collect();
    let mut out = HashSet::new();
    for party_type in types {
        if party_type.is_empty()
            || !ctx.registry.has(party_type)
            || !permissions::has_permission(ctx, party_type, Perm::Read, None)?
        {
            continue;
        }
        for party in permissions::get_list(ctx, party_type, &[])? {
            out.insert((party_type.to_string(), get(&party, "name").to_string()));
        }
    }
    Ok(out)
}

/// General and Payment Ledger Comparison: voucher yang saldonya berbeda antara GL dan Payment Ledger.
pub fn ledger_comparison(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let (from, to) = (
        date(filters, "period_start_date"),
        date(filters, "period_end_date"),
    );
    if from.zip(to).is_some_and(|(f, t)| f > t) {
        return throw("From Date must be before To Date");
    }
    let company = get(filters, "company").to_string();
    let accounts = party_accounts(ctx, filters, &company)?;
    let gl = ledger_balances(ctx, filters, &company, GL, &accounts)?;
    let ple = ledger_balances(ctx, filters, &company, PLE, &accounts)?;
    let ple = fold_reconciled(&gl, ple);

    let same = |a: &Amounts, b: &Amounts| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6;
    let keys: BTreeSet<&Key> = gl.keys().chain(ple.keys()).collect();
    let different: Vec<Key> = keys
        .into_iter()
        .filter(|k| !matches!((gl.get(*k), ple.get(*k)), (Some(a), Some(b)) if same(a, b)))
        .cloned()
        .collect();
    let permitted = permitted_parties(ctx, &different)?;
    let currencies = name_map(ctx, "Account", "account_currency")?;
    let mut result = Vec::new();
    for key in different {
        if !permitted.contains(&(key[4].clone(), key[5].clone())) {
            continue;
        }
        // Tanpa baris GL saldo GL dianggap nol; tanpa baris Payment Ledger kolomnya kosong.
        let general = gl.get(&key).copied().unwrap_or_default();
        let payment = ple.get(&key).copied();
        let mut line: Row = [
            "company",
            "account",
            "voucher_type",
            "voucher_no",
            "party_type",
            "party",
            "against_voucher_type",
            "against_voucher_no",
        ]
        .iter()
        .zip(key.iter())
        .map(|(field, value)| ((*field).to_string(), Value::from(value.as_str())))
        .collect();
        line.insert("gl_balance".into(), number(general.0));
        line.insert("gl_balance_in_account_currency".into(), number(general.1));
        line.insert("pl_balance".into(), payment.map_or(Value::Null, |p| number(p.0)));
        line.insert(
            "pl_balance_in_account_currency".into(),
            payment.map_or(Value::Null, |p| number(p.1)),
        );
        line.insert(
            "account_currency".into(),
            Value::from(currencies.get(&key[1]).cloned().unwrap_or_default()),
        );
        result.push(line);
    }
    let base = "Company:company:default_currency";
    Ok(ReportResult {
        columns: vec![
            column("company", "Company", "Link", "Company", 100),
            column("account", "Account", "Link", "Account", 100),
            column("voucher_type", "Voucher Type", "Link", "DocType", 100),
            column("voucher_no", "Voucher No", "Dynamic Link", "voucher_type", 100),
            column("party_type", "Party Type", "Link", "DocType", 100),
            column("party", "Party", "Dynamic Link", "party_type", 100),
            column(
                "against_voucher_type",
                "Against Voucher Type",
                "Link",
                "DocType",
                100,
            ),
            column(
                "against_voucher_no",
                "Against Voucher",
                "Dynamic Link",
                "against_voucher_type",
                100,
            ),
            column("gl_balance", "GL Balance", "Currency", base, 100),
            column("pl_balance", "Payment Ledger Balance", "Currency", base, 100),
            column(
                "gl_balance_in_account_currency",
                "GL Balance (Account Currency)",
                "Currency",
                "account_currency",
                200,
            ),
            column(
                "pl_balance_in_account_currency",
                "Payment Ledger Balance (Account Currency)",
                "Currency",
                "account_currency",
                200,
            ),
        ],
        result,
        ..ReportResult::default()
    })
}
