//! `frappe_core::float` terhadap hasil Python asli (`tools/golden/rounding.py`).

use frappe_core::float::{py_sum, remainder, rounded};
use frappe_core::num::Rounding;

fn number(text: Option<&str>) -> f64 {
    text.and_then(|t| t.parse().ok()).unwrap_or(f64::NAN)
}

#[test]
fn rounding_matches_python() {
    let mut failures = Vec::new();
    let mut count = 0;
    for line in include_str!("golden/rounding.tsv").lines() {
        let mut parts = line.split('\t');
        let value = number(parts.next());
        let precision = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        for method in [Rounding::BankersLegacy, Rounding::Bankers, Rounding::Commercial] {
            let expected = number(parts.next());
            let got = rounded(value, precision, method);
            if got != expected {
                failures.push(format!(
                    "rounded({value}, {precision}, {method:?}) = {got}, Python {expected}"
                ));
            }
        }
        let denominator = parts.next().unwrap_or("");
        if !denominator.is_empty() {
            let expected = number(parts.next());
            let got = remainder(
                value,
                number(Some(denominator)),
                precision,
                Rounding::BankersLegacy,
            );
            if got != expected {
                failures.push(format!(
                    "remainder({value}, {denominator}, {precision}) = {got}, Python {expected}"
                ));
            }
        }
        count += 1;
    }
    assert!(count > 1000);
    assert!(
        failures.is_empty(),
        "{}: {:?}",
        failures.len(),
        &failures[..failures.len().min(10)]
    );
}

#[test]
fn sum_matches_python() {
    for line in include_str!("golden/sum.tsv").lines() {
        let mut parts = line.split('\t').map(|p| number(Some(p)));
        let expected = parts.next().unwrap_or(f64::NAN);
        assert_eq!(py_sum(parts), expected, "{line}");
    }
}
