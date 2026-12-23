//! Trial Balance dan bagian Balance Sheet / Profit and Loss dibandingkan dengan fungsi Python asli
//! (`tools/golden/financial_reports.py`). `FS_GOLDEN=<file>` untuk jumlah kasus lebih besar.

use erp_accounts::reports::financial_statements::{Entry, Period, build_section};
use erp_accounts::reports::trial_balance::{Balances, build};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::num::Rounding;
use frappe_core::{Result, Row};

const TB_KEYS: [&str; 6] = [
    "opening_debit",
    "opening_credit",
    "debit",
    "credit",
    "closing_debit",
    "closing_credit",
];

/// (akun, label, indent, nilai dalam sen).
type Line = (String, String, i64, Vec<i64>);

fn text(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or("").to_string()
}

#[allow(clippy::cast_possible_truncation)]
fn cents(v: Option<&Value>) -> i64 {
    (v.and_then(Value::as_f64).unwrap_or(0.0) * 100.0).round() as i64
}

#[allow(clippy::cast_possible_truncation)]
fn lines(rows: &[Row], keys: &[String]) -> Vec<Line> {
    rows.iter()
        .map(|r| {
            (
                text(r.get("account")),
                text(r.get("account_name")),
                r.get("indent").and_then(Value::as_f64).unwrap_or(0.0) as i64,
                keys.iter().map(|k| cents(r.get(k))).collect(),
            )
        })
        .collect()
}

fn expected(case: &Value) -> Vec<Line> {
    let empty = Vec::new();
    case["expected"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .map(|r| {
            (
                text(r.get(0)),
                text(r.get(1)),
                r[2].as_i64().unwrap_or(0),
                r[3].as_array()
                    .unwrap_or(&empty)
                    .iter()
                    .map(|v| cents(Some(v)))
                    .collect(),
            )
        })
        .collect()
}

fn balances(v: &Value) -> Balances {
    v.as_object()
        .map(|o| {
            o.iter()
                .map(|(name, pair)| {
                    let of = |i: usize| pair[i].as_f64().unwrap_or(0.0);
                    (name.clone(), (of(0), of(1)))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn day(v: &Value) -> NaiveDate {
    v.as_str().and_then(|s| s.parse().ok()).expect("tanggal")
}

fn run_section(case: &Value, accounts: Vec<Row>) -> Vec<Line> {
    let empty = Vec::new();
    let periods: Vec<Period> = case["periods"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .map(|p| Period {
            key: text(p.get("key")),
            label: text(p.get("key")),
            from_date: day(&p["from_date"]),
            to_date: day(&p["to_date"]),
            year_start_date: day(&p["year_start_date"]),
            year_end_date: day(&p["year_end_date"]),
            to_date_fiscal_year: text(p.get("to_date_fiscal_year")),
            from_date_fiscal_year_start_date: day(&p["year_start_date"]),
        })
        .collect();
    let entries: Vec<Entry> = case["entries"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .map(|e| Entry {
            account: text(e.get("account")),
            posting_date: day(&e["posting_date"]),
            debit: e["debit"].as_f64().unwrap_or(0.0),
            credit: e["credit"].as_f64().unwrap_or(0.0),
            fiscal_year: text(e.get("fiscal_year")),
        })
        .collect();
    let flag = |k: &str| case[k].as_i64() == Some(1);
    let rows = build_section(
        accounts,
        &entries,
        &periods,
        &text(case.get("root_type")),
        &text(case.get("balance_must_be")),
        flag("accumulated_values"),
        flag("ignore_accumulated_values_for_fy"),
        flag("show_zero_values"),
        "IDR",
        0.005,
        Rounding::default(),
    );
    let mut keys: Vec<String> = periods.iter().map(|p| p.key.clone()).collect();
    keys.extend(["total".to_string(), "opening_balance".to_string()]);
    lines(&rows, &keys)
}

#[test]
fn matches_python_trial_balance_and_statements() -> Result<()> {
    let data = match std::env::var("FS_GOLDEN") {
        Ok(path) => std::fs::read_to_string(path).expect("file golden"),
        Err(_) => include_str!("golden/financial_reports.json").to_string(),
    };
    let cases: Vec<Value> = serde_json::from_str(&data)?;
    for (index, case) in cases.iter().enumerate() {
        let accounts: Vec<Row> = serde_json::from_value(case["accounts"].clone())?;
        let found = if case["kind"] == "tb" {
            let filters: Row = serde_json::from_value(case["filters"].clone())?;
            let rows = build(
                &filters,
                accounts,
                &balances(&case["opening"]),
                &balances(&case["period"]),
                "IDR",
                0.005,
            );
            lines(&rows, &TB_KEYS.map(String::from))
        } else {
            run_section(case, accounts)
        };
        assert_eq!(found, expected(case), "kasus {index}");
    }
    Ok(())
}
