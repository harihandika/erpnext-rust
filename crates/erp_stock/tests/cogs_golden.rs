//! Golden test pohon COGS By Item Group terhadap ERPNext (`tools/golden/cogs_tree.py`).

use std::collections::HashMap;

use erp_stock::reports::accounting::cogs_rows;
use frappe_core::Result;
use frappe_core::meta::serde_json::{self, Value};

#[test]
fn cogs_tree_matches_python() -> Result<()> {
    let cases: Value = serde_json::from_str(include_str!("golden/cogs_tree.json"))?;
    let cases = cases.as_array().map_or(&[][..], Vec::as_slice);
    assert!(cases.len() >= 100);
    for (index, case) in cases.iter().enumerate() {
        let groups: Vec<(String, bool, i64, i64)> = case["groups"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|g| {
                (
                    g["name"].as_str().unwrap_or("").to_string(),
                    g["is_group"] != 0,
                    g["lft"].as_i64().unwrap_or(0),
                    g["rgt"].as_i64().unwrap_or(0),
                )
            })
            .collect();
        let values: HashMap<String, f64> = serde_json::from_value(case["values"].clone())?;
        let rows = cogs_rows(&groups, &values);
        let expected = case["expected"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(rows.len(), expected.len(), "kasus {index}: {rows:?}");
        for (row, want) in rows.iter().zip(expected) {
            assert_eq!(row["item_group"], want["item_group"], "kasus {index}");
            assert_eq!(
                row["cogs_debit"].as_f64(),
                want["cogs_debit"].as_f64(),
                "kasus {index}"
            );
            assert_eq!(row["indent"].as_i64(), want["indent"].as_i64(), "kasus {index}");
        }
    }
    Ok(())
}
