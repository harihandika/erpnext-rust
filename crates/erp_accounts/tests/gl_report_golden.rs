//! Baris General Ledger (`general_ledger::build`) dibandingkan dengan `get_data_with_opening_closing` Python asli
//! (`tools/golden/gl_report.py`). `GL_REPORT_GOLDEN=<file>` untuk jumlah kasus lebih besar.

use erp_accounts::reports::general_ledger::{Context, build};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::{Result, Row};

const KEYS: [&str; 5] = [
    "debit",
    "credit",
    "debit_in_account_currency",
    "credit_in_account_currency",
    "balance",
];

/// (akun, tanggal, voucher, pihak, against voucher, baris total, nilai dalam sen).
type Line = (String, String, String, String, String, bool, Vec<i64>);

fn text(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or("").to_string()
}

#[allow(clippy::cast_possible_truncation)]
fn cents(v: Option<&Value>) -> i64 {
    (v.and_then(Value::as_f64).unwrap_or(0.0) * 100.0).round() as i64
}

#[test]
fn matches_python_general_ledger() -> Result<()> {
    let data = match std::env::var("GL_REPORT_GOLDEN") {
        Ok(path) => std::fs::read_to_string(path).expect("file golden"),
        Err(_) => include_str!("golden/general_ledger_report.json").to_string(),
    };
    let cases: Vec<Value> = serde_json::from_str(&data)?;
    let empty = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        let filters: Row = serde_json::from_value(case["filters"].clone())?;
        let entries: Vec<Row> = serde_json::from_value(case["entries"].clone())?;
        let info = Context {
            pl_accounts: ["Jual", "Beban"].iter().map(|a| (*a).to_string()).collect(),
            year_start: NaiveDate::from_ymd_opt(2026, 1, 1),
            account_types: [("Piutang", "Receivable"), ("Hutang", "Payable"), ("Kas", "Cash")]
                .iter()
                .map(|(a, t)| ((*a).to_string(), (*t).to_string()))
                .collect(),
            immutable_ledger: case["immutable"].as_i64() == Some(1),
            dimensions: Vec::new(),
        };
        let found: Vec<Line> = build(&filters, entries, &info)
            .iter()
            .map(|r| {
                (
                    text(r.get("account")),
                    text(r.get("posting_date")),
                    text(r.get("voucher_no")),
                    text(r.get("party")),
                    text(r.get("against_voucher")),
                    r.get("is_total_row").is_some(),
                    KEYS.iter().map(|k| cents(r.get(*k))).collect(),
                )
            })
            .collect();
        let expected: Vec<Line> = case["expected"]
            .as_array()
            .unwrap_or(&empty)
            .iter()
            .map(|r| {
                (
                    text(r.get(0)),
                    text(r.get(1)),
                    text(r.get(2)),
                    text(r.get(3)),
                    text(r.get(4)),
                    r[5].as_i64() == Some(1),
                    r[6].as_array()
                        .unwrap_or(&empty)
                        .iter()
                        .map(|v| cents(Some(v)))
                        .collect(),
                )
            })
            .collect();
        assert_eq!(found, expected, "kasus {index}: {}", case["filters"]);
    }
    Ok(())
}
