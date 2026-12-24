//! Stock Ageing: antrean FIFO dan angka laporan sama dengan `FIFOSlots` Python (`tools/golden/stock_ageing.py`).

use std::collections::HashSet;

use erp_stock::reports::ageing::{AgeingEntry, BatchPart, FifoSlots, Queue, age};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::num::Rounding;

fn text(value: &Value) -> String {
    value.as_str().unwrap_or("").to_string()
}

fn number(value: &Value) -> f64 {
    value.as_f64().expect("angka")
}

fn date(value: &Value) -> NaiveDate {
    NaiveDate::parse_from_str(value.as_str().expect("tanggal"), "%Y-%m-%d").expect("tanggal")
}

fn batch_part(case: &Value, batch: &str, qty: f64, value: f64) -> BatchPart {
    BatchPart {
        batch: batch.to_uppercase(),
        batchwise: case["batchwise"][batch].as_bool().expect("batchwise"),
        qty: qty.abs(),
        value: value.abs(),
    }
}

fn entries(case: &Value) -> Vec<AgeingEntry> {
    let kind = text(&case["kind"]);
    case["rows"]
        .as_array()
        .expect("baris")
        .iter()
        .map(|r| {
            let batch_no = r["batch_no"].as_str().map(|b| {
                let part = batch_part(case, b, 0.0, 0.0);
                (part.batch, part.batchwise)
            });
            let bundle = r["bundle"].as_object().map(|bundle| {
                let serials = bundle["serials"]
                    .as_array()
                    .expect("serial")
                    .iter()
                    .map(|s| text(s).to_uppercase())
                    .collect();
                let batches = bundle["batches"]
                    .as_array()
                    .expect("batch")
                    .iter()
                    .map(|b| batch_part(case, &text(&b[0]), number(&b[1]), number(&b[2])))
                    .collect();
                (serials, batches)
            });
            AgeingEntry {
                item: text(&r["item"]),
                warehouse: text(&r["warehouse"]),
                posting_date: date(&r["posting_date"]),
                actual_qty: number(&r["actual_qty"]),
                qty_after: number(&r["qty_after_transaction"]),
                value_difference: number(&r["stock_value_difference"]),
                valuation_rate: number(&r["valuation_rate"]),
                voucher_type: text(&r["voucher_type"]),
                voucher_no: text(&r["voucher_no"]),
                voucher_detail_no: text(&r["voucher_detail_no"]),
                has_serial_no: kind == "serial",
                has_batch_no: kind == "batch",
                serial_nos: erp_stock_core::batch::serial_nos(&text(&r["serial_no"])),
                batch_no,
                bundle,
            }
        })
        .collect()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn check(case: &Value, index: usize, by_warehouse: bool) {
    let methods = case["methods"].as_object().expect("metode");
    let items = |wanted: &str| -> HashSet<String> {
        methods
            .iter()
            .filter(|(_, m)| m.as_str() == Some(wanted))
            .map(|(k, _)| k.clone())
            .collect()
    };
    let queues = FifoSlots::new(
        3,
        Rounding::BankersLegacy,
        items("LIFO"),
        items("Moving Average"),
        HashSet::new(),
    )
    .generate(&entries(case), by_warehouse);
    let ranges: Vec<i64> = case["ranges"]
        .as_array()
        .expect("rentang")
        .iter()
        .map(|r| r.as_i64().expect("hari"))
        .collect();
    let to_date = date(&case["to_date"]);
    let got: Vec<(&Queue, _)> = queues
        .iter()
        .filter_map(|q| age(q, &ranges, to_date, 3, Rounding::BankersLegacy).map(|a| (q, a)))
        .collect();
    let key = if by_warehouse { "by_warehouse" } else { "by_item" };
    let expected = case[key].as_array().expect("hasil");
    let context = format!("kasus {index} {key}: {}", case["rows"]);
    assert_eq!(got.len(), expected.len(), "{context}");
    for ((queue, values), want) in got.iter().zip(expected) {
        assert_eq!(queue.item, text(&want["item"]), "{context}");
        if by_warehouse {
            assert_eq!(queue.warehouse, text(&want["warehouse"]), "{context}");
        }
        assert!(close(values.qty, number(&want["qty"])), "qty {context}");
        assert!(
            close(values.average_age, number(&want["average_age"])),
            "umur {} {context}",
            values.average_age
        );
        assert_eq!(
            values.earliest,
            want["earliest"].as_i64().expect("hari"),
            "{context}"
        );
        assert_eq!(values.latest, want["latest"].as_i64().expect("hari"), "{context}");
        let buckets: Vec<f64> = want["ranges"]
            .as_array()
            .expect("rentang")
            .iter()
            .map(number)
            .collect();
        assert_eq!(values.ranges.len(), buckets.len(), "{context}");
        for (a, b) in values.ranges.iter().zip(&buckets) {
            assert!(
                close(*a, *b),
                "rentang {:?} != {buckets:?} {context}",
                values.ranges
            );
        }
    }
}

#[test]
fn stock_ageing_matches_python() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("golden/stock_ageing.json")).expect("golden");
    for (index, case) in cases.iter().enumerate() {
        check(case, index, true);
        check(case, index, false);
    }
}
