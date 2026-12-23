//! Golden test Stock Ledger Invariant Check terhadap `add_invariant_check_fields` ERPNext
//! (`tools/golden/invariant_check.py`).

use erp_stock::reports::integrity::{Check, add_invariant_fields, is_correct};
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::num::Rounding;
use frappe_core::{Result, Row};

#[test]
fn invariant_fields_match_python() -> Result<()> {
    let cases: Value = serde_json::from_str(include_str!("golden/invariant_check.json"))?;
    let cases = cases.as_array().map_or(&[][..], Vec::as_slice);
    assert!(cases.len() >= 150);
    for (index, case) in cases.iter().enumerate() {
        let mut rows: Vec<Row> = serde_json::from_value(case["rows"].clone())?;
        let check = Check {
            moving_average: case["method"] == Value::from("Moving Average"),
            reco_qty: serde_json::from_value(case["reco"].clone())?,
            batchwise: serde_json::from_value::<std::collections::HashMap<String, i64>>(
                case["batchwise"].clone(),
            )?
            .into_iter()
            .map(|(k, v)| (k, v != 0))
            .collect(),
            float_precision: 3,
            currency_precision: 2,
            rounding: Rounding::BankersLegacy,
        };
        add_invariant_fields(&mut rows, (0.0, 0.0), &check);
        for (i, row) in rows.iter().enumerate() {
            let expected = case["expected"][i]
                .as_object()
                .map_or_else(Row::new, Clone::clone);
            for (field, want) in &expected {
                let got = row.get(field).cloned().unwrap_or(Value::Null);
                let same = match (got.as_f64(), want.as_f64()) {
                    (Some(a), Some(b)) => (a - b).abs() < 1e-9,
                    _ => got.is_null() && want.is_null(),
                };
                assert!(same, "kasus {index} baris {i} {field}: {got} != {want}");
            }
            assert_eq!(
                Value::from(is_correct(row, &check)),
                case["correct"][i],
                "kasus {index} baris {i}"
            );
        }
    }
    Ok(())
}
