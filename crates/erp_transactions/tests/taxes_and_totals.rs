//! Differential test `taxes_and_totals` terhadap kelas Python asli ERPNext.
//!
//! `golden/taxes_and_totals.json` dibuat oleh `tools/golden/taxes_and_totals.py`. Untuk uji lebih besar, buat file
//! lain dan jalankan dengan `TAXES_GOLDEN=<file>`.

use std::collections::HashMap;

use erp_transactions::taxes_and_totals::{Document, Settings, calculate};
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::num::Rounding;

fn leak(text: &str) -> &'static str {
    Box::leak(text.to_string().into_boxed_str())
}

fn settings(v: &Value, names: &mut HashMap<String, &'static str>) -> Settings {
    let mut name = |s: &str| *names.entry(s.to_string()).or_insert_with(|| leak(s));
    let precisions = v["precisions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let p = p.as_array()?;
            let key = (name(p[0].as_str()?), name(p[1].as_str()?));
            Some((key, u32::try_from(p[2].as_u64()?).ok()?))
        })
        .collect();
    Settings {
        company_currency: "IDR".into(),
        rounding: Rounding::from_setting(v["rounding"].as_str().unwrap_or_default()).unwrap_or_default(),
        currency_precision: v["currency_precision"].as_u64().unwrap_or(2) as u32,
        float_precision: 3,
        precisions,
        round_row_wise_tax: v["round_row_wise_tax"] == Value::Bool(true),
        round_off_accounts: serde_json::from_value(v["round_off"].clone()).unwrap_or_default(),
        smallest_currency_fraction_value: v["smallest"].as_f64().unwrap_or(0.0),
        previous_return_discount: v["previous_return_discount"].as_f64().unwrap_or(0.0),
        saving: v["saving"] == Value::Bool(true),
        ignore_validate: false,
    }
}

/// Nilai yang berbeda antara harapan Python dan hasil Rust (`-0.0` sama dengan `0.0`).
fn compare(path: &str, expected: &Value, got: &Value, out: &mut Vec<String>) {
    match (expected, got) {
        (Value::Object(e), _) => {
            for (k, v) in e {
                if k != "item_wise" {
                    compare(&format!("{path}.{k}"), v, &got[k], out);
                }
            }
        }
        (Value::Array(e), Value::Array(g)) if e.len() == g.len() => {
            for (i, (a, b)) in e.iter().zip(g).enumerate() {
                compare(&format!("{path}[{i}]"), a, b, out);
            }
        }
        (Value::Number(a), Value::Number(b)) if a.as_f64() == b.as_f64() => {}
        (a, b) if a == b => {}
        // `margin_type` kosong di Python bernilai None.
        (Value::Null, Value::String(b)) if b.is_empty() => {}
        (a, b) => out.push(format!("{path}: Python {a}, Rust {b}")),
    }
}

#[test]
fn matches_python_on_random_documents() {
    let text = match std::env::var("TAXES_GOLDEN") {
        Ok(path) => std::fs::read_to_string(path).unwrap_or_default(),
        Err(_) => include_str!("golden/taxes_and_totals.json").to_string(),
    };
    let cases: Vec<Value> = serde_json::from_str(&text).unwrap_or_default();
    assert!(cases.len() > 500, "golden kosong");
    let mut names = HashMap::new();
    let mut failures = Vec::new();
    for (n, case) in cases.iter().enumerate() {
        let settings = settings(&case["settings"], &mut names);
        let mut doc: Document = match serde_json::from_value(case["doc"].clone()) {
            Ok(doc) => doc,
            Err(e) => panic!("kasus {n}: {e}: {}", case["doc"]),
        };
        let result = calculate(&mut doc, &settings);
        match (case.get("error"), result) {
            (Some(_), Err(_)) => {}
            (Some(e), Ok(())) => failures.push(format!("kasus {n}: Python gagal ({e}), Rust berhasil")),
            (None, Err(e)) => failures.push(format!("kasus {n}: Rust gagal ({e})")),
            (None, Ok(())) => {
                let mut got = serde_json::to_value(&doc).unwrap_or_default();
                let mut out = Vec::new();
                compare("doc", &case["expected"], &got, &mut out);
                let wise: Vec<Value> = doc
                    .item_wise_tax_details
                    .iter()
                    .map(|d| serde_json::json!([d.item, d.tax, d.rate, d.amount, d.taxable_amount]))
                    .collect();
                got = Value::Array(wise);
                compare("item_wise", &case["expected"]["item_wise"], &got, &mut out);
                if let Some(first) = out.first() {
                    failures.push(format!("kasus {n} ({} beda): {first}", out.len()));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} dari {} kasus beda:\n{}",
        failures.len(),
        cases.len(),
        failures[..failures.len().min(12)].join("\n")
    );
}
