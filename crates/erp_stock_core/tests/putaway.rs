//! Golden test `putaway::allocate` terhadap `_apply_putaway_rule` ERPNext (`tools/golden/putaway.py`).

use std::collections::HashMap;

use erp_stock_core::putaway::{Line, Rule, allocate};
use frappe_core::Result;
use frappe_core::meta::serde_json::{self, Value};

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or("").to_string()
}

fn number(value: &Value) -> f64 {
    value.to_string().trim_matches('"').parse().unwrap_or(0.0)
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

#[test]
fn allocation_matches_python() -> Result<()> {
    let cases: Value = serde_json::from_str(include_str!("golden/putaway.json"))?;
    let cases = list(&cases);
    assert!(cases.len() >= 300);
    for (index, case) in cases.iter().enumerate() {
        let mut rules = HashMap::new();
        for (item, rows) in case["rules"].as_object().expect("rules") {
            let rows: Vec<Rule> = list(rows)
                .iter()
                .map(|r| Rule {
                    name: text(r, "name"),
                    warehouse: text(r, "warehouse"),
                    free_space: number(&r["free_space"]),
                    priority: r["priority"].as_i64().unwrap_or(1),
                })
                .collect();
            rules.insert(item.clone(), rows);
        }
        let lines: Vec<Line> = list(&case["lines"])
            .iter()
            .map(|l| Line {
                item_code: text(l, "item_code"),
                qty: number(&l["qty"]),
                conversion_factor: number(&l["conversion_factor"]),
                whole_number_uom: l["whole"].as_bool().unwrap_or(false),
                source: text(l, "source"),
                warehouse: text(l, "warehouse"),
                target: text(l, "target"),
                serial_nos: list(&l["serial_nos"])
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect(),
            })
            .collect();
        let plan = allocate(&lines, &mut rules);

        let unassigned = list(&case["unassigned"]);
        assert_eq!(plan.unassigned.len(), unassigned.len(), "kasus {index}");
        for ((item, qty), expected) in plan.unassigned.iter().zip(unassigned) {
            assert_eq!(Some(item.as_str()), expected[0].as_str(), "kasus {index}");
            assert!((qty - number(&expected[1])).abs() < 1e-9, "kasus {index}");
        }
        if !case["changed"].as_bool().unwrap_or(false) {
            continue;
        }
        let rows = list(&case["rows"]);
        assert_eq!(plan.rows.len(), rows.len(), "kasus {index}");
        for (got, expected) in plan.rows.iter().zip(rows) {
            assert_eq!(
                got.line as u64,
                expected["line"].as_u64().unwrap_or(0),
                "kasus {index}"
            );
            assert!((got.qty - number(&expected["qty"])).abs() < 1e-9, "kasus {index}");
            assert_eq!(got.warehouse, text(expected, "warehouse"), "kasus {index}");
            assert_eq!(got.rule, text(expected, "rule"), "kasus {index}");
            let serials = got.serial_nos.as_ref().unwrap_or(&lines[got.line].serial_nos);
            assert_eq!(serials.join("\n"), text(expected, "serial_no"), "kasus {index}");
        }
    }
    Ok(())
}
