//! Aritmetika `float` persis seperti Python Frappe (`flt`, `rounded`, `remainder`, `sum`).
//!
//! Dipakai oleh perhitungan yang hasilnya harus identik dengan Python selama kedua sistem berbagi database
//! (pajak dan total, [ADR-004](../../../docs/keputusan/ADR-004-float-perhitungan.md)). Untuk hitungan lain tetap
//! pakai [`crate::num`] (`Decimal`).

use crate::num::Rounding;

/// `round(x, digits)` Python: pembulatan setengah-genap atas nilai biner yang tepat.
pub fn py_round(x: f64, digits: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{x:.digits$}").parse().unwrap_or(x)
}

fn pow10(precision: u32) -> f64 {
    10f64.powi(i32::try_from(precision).unwrap_or(0))
}

fn bankers_legacy(num: f64, precision: u32) -> f64 {
    let multiplier = pow10(precision);
    let num = py_round(if precision > 0 { num * multiplier } else { num }, 8);
    let floor = num.floor();
    let decimal = num - floor;
    let num = if precision == 0 && decimal == 0.5 {
        if floor.rem_euclid(2.0) == 0.0 {
            floor
        } else {
            floor + 1.0
        }
    } else if decimal == 0.5 {
        floor + 1.0
    } else {
        num.round_ties_even()
    };
    if precision > 0 { num / multiplier } else { num }
}

/// `Decimal(num).quantize(..., ROUND_HALF_UP)` untuk angka yang langkah float-nya sudah kasar.
fn exact_half_up(num: f64, precision: u32) -> f64 {
    let digits = precision as usize;
    // 1100 digit desimal mencakup nilai tepat semua `f64`.
    let exact = format!("{:.*}", digits + 1100, num.abs());
    let Some(dot) = exact.find('.') else { return num };
    let keep = dot + 1 + digits;
    let up = exact.as_bytes().get(keep).is_some_and(|d| *d >= b'5');
    let truncated: f64 = exact[..keep].trim_end_matches('.').parse().unwrap_or(num.abs());
    let out = if up {
        py_round(truncated + 1.0 / pow10(precision), digits)
    } else {
        truncated
    };
    out.copysign(num)
}

fn away_from_zero(num: f64, precision: u32) -> f64 {
    if num == 0.0 {
        return 0.0;
    }
    let abs = num.abs();
    let epsilon = f64::from_bits(abs.to_bits() + 1) - abs; // math.ulp
    let step = 10f64.powi(-i32::try_from(precision).unwrap_or(0));
    if num.is_finite() && epsilon >= step / 4.0 {
        return exact_half_up(num, precision);
    }
    py_round(num + epsilon.copysign(num), precision as usize)
}

fn bankers(num: f64, precision: u32) -> f64 {
    if num == 0.0 {
        return 0.0;
    }
    let sign = if num < 0.0 { -1.0 } else { 1.0 };
    let multiplier = pow10(precision);
    let num = py_round(num.abs() * multiplier, 12);
    if num == 0.0 {
        return 0.0;
    }
    let floor = num.floor();
    let decimal = num - floor;
    let epsilon = 2f64.powf(num.ln() / 2f64.ln() - 52.0);
    let num = if epsilon < 0.5 && (decimal - 0.5).abs() < epsilon {
        if floor.rem_euclid(2.0) == 0.0 {
            floor
        } else {
            floor + 1.0
        }
    } else {
        num.round_ties_even()
    };
    sign * num / multiplier
}

/// `frappe.utils.rounded(num, precision, rounding_method)`.
pub fn rounded(num: f64, precision: u32, method: Rounding) -> f64 {
    if !num.is_finite() {
        return num;
    }
    match method {
        Rounding::BankersLegacy => bankers_legacy(num, precision),
        Rounding::Bankers => bankers(num, precision),
        Rounding::Commercial => away_from_zero(num, precision),
    }
}

/// `remainder(numerator, denominator, precision)`: sisa bagi bertanda seperti `%` Python (denominator positif).
pub fn remainder(numerator: f64, denominator: f64, precision: u32, method: Rounding) -> f64 {
    let value = if precision > 0 {
        let multiplier = pow10(precision);
        (numerator * multiplier).rem_euclid(denominator * multiplier) / multiplier
    } else {
        numerator.rem_euclid(denominator)
    };
    rounded(value, precision, method)
}

/// `repr(x)` Python untuk float (juga dipakai `json.dumps`): digit terpendek yang kembali ke nilai yang sama,
/// notasi ilmiah bila eksponen < -4 atau >= 16 (`1e-05`, `1e+16`), dan `.0` untuk bilangan bulat.
pub fn py_repr(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if x == 0.0 {
        return if x.is_sign_negative() {
            "-0.0".into()
        } else {
            "0.0".into()
        };
    }
    let sci = format!("{:e}", x.abs());
    let (mantissa, exp) = sci.split_once('e').unwrap_or((sci.as_str(), "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let sign = if x < 0.0 { "-" } else { "" };
    if (-4..16).contains(&exp) {
        let n = i32::try_from(digits.len()).unwrap_or(i32::MAX);
        let body = if exp < 0 {
            format!("0.{}{digits}", "0".repeat(usize::try_from(-exp - 1).unwrap_or(0)))
        } else if exp + 1 >= n {
            format!(
                "{digits}{}.0",
                "0".repeat(usize::try_from(exp + 1 - n).unwrap_or(0))
            )
        } else {
            let point = usize::try_from(exp + 1).unwrap_or(0);
            format!("{}.{}", &digits[..point], &digits[point..])
        };
        format!("{sign}{body}")
    } else {
        let tail = if digits.len() > 1 {
            format!(".{}", &digits[1..])
        } else {
            String::new()
        };
        let esign = if exp < 0 { '-' } else { '+' };
        format!("{sign}{}{tail}e{esign}{:02}", &digits[..1], exp.abs())
    }
}

/// `sum()` Python (3.12+) atas float: penjumlahan terkompensasi Neumaier.
pub fn py_sum(values: impl IntoIterator<Item = f64>) -> f64 {
    let (mut total, mut compensation) = (0.0f64, 0.0f64);
    for x in values {
        let t = total + x;
        compensation += if total.abs() >= x.abs() {
            (total - t) + x
        } else {
            (x - t) + total
        };
        total = t;
    }
    if compensation != 0.0 && compensation.is_finite() {
        total + compensation
    } else {
        total
    }
}

#[cfg(test)]
mod tests {
    use super::py_repr;

    #[test]
    fn repr_matches_python() {
        let cases = [
            (10.0, "10.0"),
            (0.1, "0.1"),
            (-2.5, "-2.5"),
            (12.345, "12.345"),
            (1e-4, "0.0001"),
            (1e-5, "1e-05"),
            (1.5e-7, "1.5e-07"),
            (123456789012345.0, "123456789012345.0"),
            (1e16, "1e+16"),
            (1.25e20, "1.25e+20"),
            (0.0, "0.0"),
            (100.0, "100.0"),
            (1.0 / 3.0, "0.3333333333333333"),
        ];
        for (x, want) in cases {
            assert_eq!(py_repr(x), want, "{x}");
        }
    }
}
