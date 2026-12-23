//! Daftar periode, saldo pembuka Trial Balance (Account Closing Balance + GL), dan Balance Sheet utuh dibandingkan
//! dengan query dan fungsi Python asli (`tools/golden/report_data.py`). `REPORT_DATA_GOLDEN=<folder>` untuk jumlah
//! kasus lebih besar.

use std::collections::BTreeMap;

use erp_accounts::reports::financial_statements::get_period_list;
use frappe_core::meta::chrono::{NaiveDate, NaiveDateTime};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::report;
use frappe_core::{CORE_DOCTYPE_JSON, Ctx, Registry, Result, Row, builtin, single, test_store};

fn text(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or("").to_string()
}

#[allow(clippy::cast_possible_truncation)]
fn cents(v: Option<&Value>) -> i64 {
    (v.and_then(Value::as_f64).unwrap_or(0.0) * 100.0).round() as i64
}

fn row(v: Value) -> Result<Row> {
    Ok(serde_json::from_value(v)?)
}

fn registry() -> Result<Registry> {
    let mut reg = Registry::default();
    reg.load_json(CORE_DOCTYPE_JSON)?;
    builtin::register(&mut reg)?;
    erp_setup::register(&mut reg)?;
    erp_accounts_core::register(&mut reg)?;
    erp_accounts::register(&mut reg)?;
    Ok(reg)
}

fn golden(name: &str, included: &str) -> Vec<Value> {
    let data = match std::env::var("REPORT_DATA_GOLDEN") {
        Ok(folder) => std::fs::read_to_string(format!("{folder}/{name}")).expect("file golden"),
        Err(_) => included.to_string(),
    };
    serde_json::from_str(&data).expect("json golden")
}

fn today() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 12, 22)
        .and_then(|d| d.and_hms_opt(8, 0, 0))
        .unwrap_or_default()
}

fn fiscal_year(ctx: &mut Ctx<'_>, name: &str, start: &str, end: &str) -> Result<()> {
    ctx.store.insert(
        "Fiscal Year",
        row(
            json!({"name": name, "year": name, "year_start_date": start, "year_end_date": end, "disabled": 0,
            "docstatus": 0}),
        )?,
    )
}

#[test]
fn matches_python_period_list() -> Result<()> {
    let cases = golden("period_list.json", include_str!("golden/period_list.json"));
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = today;
    for (name, start, end) in [
        ("2023-24", "2023-04-01", "2024-03-31"),
        ("2024-25", "2024-04-01", "2025-03-31"),
        ("2025S", "2025-04-01", "2025-12-31"),
        ("2026", "2026-01-01", "2026-12-31"),
        ("2027", "2027-01-01", "2027-12-31"),
    ] {
        fiscal_year(&mut ctx, name, start, end)?;
    }
    let empty = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        let mut filters = row(case["filters"].clone())?;
        filters.insert("company".into(), json!("_C"));
        let found: Vec<Vec<String>> = get_period_list(&mut ctx, &filters, case["accumulated"] == 1)?
            .into_iter()
            .map(|p| {
                vec![
                    p.key,
                    p.label,
                    p.from_date.to_string(),
                    p.to_date.to_string(),
                    p.year_start_date.to_string(),
                    p.year_end_date.to_string(),
                    p.to_date_fiscal_year,
                    p.from_date_fiscal_year_start_date.to_string(),
                ]
            })
            .collect();
        let expected: Vec<Vec<String>> = case["expected"]
            .as_array()
            .unwrap_or(&empty)
            .iter()
            .map(|p| {
                p.as_array()
                    .unwrap_or(&empty)
                    .iter()
                    .map(|v| text(Some(v)))
                    .collect()
            })
            .collect();
        assert_eq!(found, expected, "kasus {index}: {}", case["filters"]);
    }
    Ok(())
}

/// Akun, voucher, dan GL satu kasus; nama unik per kasus agar satu store dipakai bersama.
fn load(ctx: &mut Ctx<'_>, index: usize, case: &Value) -> Result<()> {
    let company = text(case.get("company"));
    ctx.store.insert(
        "Company",
        row(
            json!({"name": company, "company_name": company, "abbr": format!("C{index}"),
            "default_currency": "IDR", "default_finance_book": case["default_finance_book"], "docstatus": 0}),
        )?,
    )?;
    let empty = Vec::new();
    for (doctype, key) in [
        ("Account", "accounts"),
        ("GL Entry", "gl"),
        ("Period Closing Voucher", "vouchers"),
        ("Account Closing Balance", "closing"),
    ] {
        for (i, record) in case[key].as_array().unwrap_or(&empty).iter().enumerate() {
            let mut record = record.clone();
            if record.get("name").is_none() {
                record["name"] = json!(format!("{index}:{key}-{i}"));
            }
            if record.get("docstatus").is_none() {
                record["docstatus"] = json!(i64::from(doctype != "Account"));
            }
            ctx.store.insert(doctype, row(record)?)?;
        }
    }
    let settings: Vec<(&str, Value)> = [
        "ignore_account_closing_balance",
        "ignore_is_opening_check_for_reporting",
    ]
    .into_iter()
    .map(|k| (k, case["settings"][k].clone()))
    .collect();
    single::set_value(ctx, "Accounts Settings", &settings)
}

#[test]
fn matches_python_opening_balances_and_balance_sheet() -> Result<()> {
    let cases = golden("report_data.json", include_str!("golden/report_data.json"));
    let reg = registry()?;
    let mut store = test_store(&reg)?;
    let mut ctx = Ctx::new(&mut *store, &reg, "Administrator");
    ctx.clock = today;
    for year in ["2024", "2025", "2026"] {
        fiscal_year(&mut ctx, year, &format!("{year}-01-01"), &format!("{year}-12-31"))?;
    }
    for book in ["FB1", "FB2"] {
        ctx.store.insert(
            "Finance Book",
            row(json!({"name": book, "finance_book_name": book, "docstatus": 0}))?,
        )?;
    }
    let empty = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        load(&mut ctx, index, case)?;

        // saldo pembuka Trial Balance
        let mut filters = row(case["trial"].clone())?;
        filters.insert("show_zero_values".into(), json!(1));
        let out = report::run(&mut ctx, "Trial Balance", &filters)?;
        let found: BTreeMap<String, (i64, i64)> = out
            .result
            .iter()
            .filter(|r| !text(r.get("account")).is_empty() && r.get("is_total_row").is_none())
            .map(|r| {
                let value = (cents(r.get("opening_debit")), cents(r.get("opening_credit")));
                (text(r.get("account")), value)
            })
            .filter(|(_, value)| *value != (0, 0))
            .collect();
        let expected: BTreeMap<String, (i64, i64)> = case["opening"]
            .as_object()
            .map(|o| {
                o.iter()
                    .map(|(account, v)| (account.clone(), (cents(v.get(0)), cents(v.get(1)))))
                    .filter(|(_, value)| *value != (0, 0))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(found, expected, "saldo pembuka kasus {index}: {}", case["trial"]);

        // Balance Sheet
        let out = report::run(&mut ctx, "Balance Sheet", &row(case["statement"].clone())?)?;
        let keys: Vec<String> = case["keys"]
            .as_array()
            .unwrap_or(&empty)
            .iter()
            .map(|k| text(Some(k)))
            .collect();
        let found: Vec<(String, Vec<i64>)> = out
            .result
            .iter()
            .map(|r| {
                (
                    text(r.get("account")),
                    keys.iter().map(|k| cents(r.get(k))).collect(),
                )
            })
            .collect();
        let expected: Vec<(String, Vec<i64>)> = case["expected"]
            .as_array()
            .unwrap_or(&empty)
            .iter()
            .map(|r| {
                let values = r[1]
                    .as_array()
                    .unwrap_or(&empty)
                    .iter()
                    .map(|v| cents(Some(v)))
                    .collect();
                (text(r.get(0)), values)
            })
            .collect();
        assert_eq!(
            found, expected,
            "Balance Sheet kasus {index}: {}",
            case["statement"]
        );
        assert_eq!(
            out.message.unwrap_or_default(),
            text(case.get("message")),
            "pesan kasus {index}"
        );
    }
    Ok(())
}
