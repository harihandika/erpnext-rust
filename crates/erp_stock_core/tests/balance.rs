//! Saldo stok dibandingkan bit-per-bit dengan `process_sle` Python asli (`tools/golden/stock_balance.py`).
//! `BALANCE_GOLDEN=<file>` untuk jumlah kasus lebih besar.

use erp_stock_core::balance::{Balance, Movement, Rules, ValuationMethod, apply};
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::num::Rounding;

fn num(v: &Value) -> f64 {
    v.as_str().and_then(|s| s.parse().ok()).expect("angka")
}

/// `-0.0` dan `0.0` dianggap sama (keduanya disimpan sebagai 0).
fn bits(v: f64) -> u64 {
    (v + 0.0).to_bits()
}

#[test]
fn matches_python_process_sle() {
    let text = match std::env::var("BALANCE_GOLDEN") {
        Ok(path) => std::fs::read_to_string(path).expect("file golden"),
        Err(_) => include_str!("golden/balance.json").to_string(),
    };
    let cases: Vec<Value> = serde_json::from_str(&text).expect("JSON");
    let mut count = 0;
    for (i, case) in cases.iter().enumerate() {
        let method = match case["method"].as_str() {
            Some("FIFO") => ValuationMethod::Fifo,
            Some("LIFO") => ValuationMethod::Lifo,
            _ => ValuationMethod::MovingAverage,
        };
        let precision = |k: &str| u32::try_from(case[k].as_u64().expect("presisi")).expect("presisi");
        let rules = Rules {
            method,
            float_precision: precision("precision"),
            currency_precision: precision("currency_precision"),
            rounding: Rounding::BankersLegacy,
            allow_negative_stock: case["allow_negative"] == true,
        };
        let fallback = num(&case["fallback"]);
        let mut balance = Balance::default();
        for (j, step) in case["steps"].as_array().expect("steps").iter().enumerate() {
            let movement = Movement {
                actual_qty: num(&step["in"][0]),
                incoming_rate: num(&step["in"][1]),
                outgoing_rate: num(&step["in"][2]),
                reconcile: step.get("reco").map(|r| (num(&r[0]), num(&r[1]))),
                is_return_purchase_entry: step["return"] == true,
                has_voucher_detail: step["detail"] == true,
            };
            let outcome = apply(&rules, &mut balance, &movement, &mut || fallback);
            count += 1;
            let context = format!("kasus {i} langkah {j}: {balance:?} {outcome:?}");
            match outcome {
                Err(shortage) => assert_eq!(bits(shortage), bits(num(&step["short"])), "{context}"),
                Ok(outcome) => {
                    let got = [
                        balance.qty,
                        balance.rate,
                        balance.value,
                        outcome.stock_value_difference,
                        outcome.incoming_rate,
                    ];
                    let out = &step["out"];
                    for (k, value) in got.iter().enumerate() {
                        assert_eq!(bits(*value), bits(num(&out[k])), "{context} kolom {k}");
                    }
                    let queue: Vec<[u64; 2]> =
                        balance.queue.iter().map(|b| [bits(b[0]), bits(b[1])]).collect();
                    let expected: Vec<[u64; 2]> = step["queue"]
                        .as_array()
                        .expect("queue")
                        .iter()
                        .map(|b| [bits(num(&b[0])), bits(num(&b[1]))])
                        .collect();
                    assert_eq!(queue, expected, "{context}");
                }
            }
        }
    }
    assert!(count > 1000, "{count}");
}
