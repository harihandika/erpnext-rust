//! STK-04-053: validasi Serial No/Batch Number Series dibandingkan dengan `ItemSeries` Python asli
//! (`tools/golden/item_series.py`).

use erp_stock_core::DOCTYPE_JSON;
use erp_stock_core::item_series::series_problems;
use frappe_core::Registry;
use frappe_core::meta::serde_json::{self, Value};

#[test]
fn matches_python_item_series() {
    let mut reg = Registry::default();
    reg.load_json(DOCTYPE_JSON).expect("DocType");
    let cases: Vec<Value> = serde_json::from_str(include_str!("golden/item_series.json")).expect("JSON");
    assert!(cases.len() >= 500);
    for (i, case) in cases.iter().enumerate() {
        let meta = reg.get(case["doctype"].as_str().expect("doctype")).expect("meta");
        let series = case["series"].as_str().expect("series");
        let prefix = case["sample_prefix"].as_str().expect("prefix");
        let expected: Vec<String> = case["problems"]
            .as_array()
            .expect("problems")
            .iter()
            .map(|p| p.as_str().expect("teks").to_string())
            .collect();
        assert_eq!(
            series_problems(meta, series, prefix),
            expected,
            "kasus {i}: {series}"
        );
    }
}
