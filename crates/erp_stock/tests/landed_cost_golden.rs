//! Golden test `landed_cost::distribute` terhadap `set_applicable_charges_on_item` ERPNext
//! (`tools/golden/landed_cost.py`).

use erp_stock::landed_cost::distribute;
use frappe_core::Result;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::num::Rounding;

fn number(value: &Value) -> f64 {
    value.to_string().trim_matches('"').parse().unwrap_or(0.0)
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

#[test]
fn distribution_matches_python() -> Result<()> {
    let cases: Value = serde_json::from_str(include_str!("golden/landed_cost.json"))?;
    let cases = list(&cases);
    assert!(cases.len() >= 400);
    for (index, case) in cases.iter().enumerate() {
        let basis: Vec<f64> = list(&case["basis"]).iter().map(number).collect();
        let precision = u32::try_from(case["basis_precision"].as_u64().unwrap_or(2)).unwrap_or(2);
        let got = distribute(
            &basis,
            number(&case["total"]),
            precision,
            2,
            Rounding::BankersLegacy,
        );
        let expected: Option<Vec<f64>> = case["charges"].as_array().map(|a| a.iter().map(number).collect());
        match (got, expected) {
            (Some(got), Some(expected)) => {
                for (i, (a, b)) in got.iter().zip(&expected).enumerate() {
                    assert!(
                        (a - b).abs() < 1e-9,
                        "kasus {index} baris {i}: {got:?} != {expected:?}"
                    );
                }
                assert_eq!(got.len(), expected.len(), "kasus {index}");
            }
            (got, expected) => assert_eq!(got, expected, "kasus {index}"),
        }
    }
    Ok(())
}
