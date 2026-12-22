//! STK-04-042: antrean FIFO/LIFO dibandingkan bit-per-bit dengan kelas Python asli
//! (`tools/golden/valuation.py`). `VALUATION_GOLDEN=<file>` untuk jumlah kasus lebih besar.

use erp_stock_core::valuation::{Method, StockBin, Valuation};
use frappe_core::meta::serde_json::{self, Value};

fn num(v: &Value) -> f64 {
    v.as_str().and_then(|s| s.parse().ok()).expect("angka")
}

fn bins(v: &Value) -> Vec<StockBin> {
    v.as_array()
        .expect("daftar bin")
        .iter()
        .map(|b| [num(&b[0]), num(&b[1])])
        .collect()
}

fn bits(rows: &[StockBin]) -> Vec<[u64; 2]> {
    rows.iter().map(|r| [r[0].to_bits(), r[1].to_bits()]).collect()
}

#[test]
fn matches_python_valuation() {
    let text = match std::env::var("VALUATION_GOLDEN") {
        Ok(path) => std::fs::read_to_string(path).expect("file golden"),
        Err(_) => include_str!("golden/valuation.json").to_string(),
    };
    let cases: Vec<Value> = serde_json::from_str(&text).expect("JSON");
    let mut steps = 0;
    for (i, case) in cases.iter().enumerate() {
        let method = if case["method"] == "FIFO" {
            Method::Fifo
        } else {
            Method::Lifo
        };
        let mut queue = Valuation::new(method, Vec::new());
        for (j, op) in case["ops"].as_array().expect("ops").iter().enumerate() {
            if let Some(add) = op.get("add") {
                queue.add_stock(num(&add[0]), num(&add[1]));
            } else {
                let remove = &op["remove"];
                let generated = num(&remove[2]);
                let consumed = queue.remove_stock(
                    num(&remove[0]),
                    num(&remove[1]),
                    &mut || generated,
                    op["return"] == true,
                );
                assert_eq!(
                    bits(&consumed),
                    bits(&bins(&op["consumed"])),
                    "kasus {i} langkah {j}"
                );
            }
            assert_eq!(
                bits(&queue.state),
                bits(&bins(&op["state"])),
                "kasus {i} langkah {j}"
            );
            let (qty, value) = queue.total_stock_and_value();
            assert_eq!(
                [qty.to_bits(), value.to_bits()],
                [num(&op["total"][0]).to_bits(), num(&op["total"][1]).to_bits()],
                "kasus {i} langkah {j}: {qty} {value}"
            );
            steps += 1;
        }
    }
    assert!(steps > 1000, "{steps}");
}
