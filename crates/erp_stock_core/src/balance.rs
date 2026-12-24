//! Perhitungan saldo satu (item, gudang): inti `update_entries_after.process_sle` dari
//! `erpnext/stock/stock_ledger.py` untuk item tanpa serial/batch.
//!
//! `f64` dengan urutan operasi yang sama seperti Python (ADR-004); dibandingkan dengan kode Python asli oleh
//! `tools/golden/stock_balance.py`.

use frappe_core::float::rounded;
use frappe_core::num::Rounding;

use crate::valuation::{Method, StockBin, Valuation, round_off_if_near_zero};

/// Metode valuasi item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValuationMethod {
    /// Antrean FIFO.
    Fifo,
    /// Tumpukan LIFO.
    Lifo,
    /// Rata-rata bergerak.
    MovingAverage,
    /// Rate tetap dari Item Standard Cost.
    StandardCost,
}

/// Saldo yang dibawa dari satu Stock Ledger Entry ke berikutnya.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Balance {
    /// `qty_after_transaction`.
    pub qty: f64,
    /// `valuation_rate`.
    pub rate: f64,
    /// `stock_value`.
    pub value: f64,
    /// `stock_queue`.
    pub queue: Vec<StockBin>,
}

/// Satu pergerakan stok.
#[derive(Debug, Clone, Copy, Default)]
pub struct Movement {
    /// `actual_qty`.
    pub actual_qty: f64,
    /// `incoming_rate`.
    pub incoming_rate: f64,
    /// `outgoing_rate`.
    pub outgoing_rate: f64,
    /// Stock Reconciliation: `(qty_after_transaction, valuation_rate)` yang ditetapkan.
    pub reconcile: Option<(f64, f64)>,
    /// Retur Purchase Invoice/Receipt: ambil dari bin dengan rate yang sama.
    pub is_return_purchase_entry: bool,
    /// Ada `voucher_detail_no` (syarat rate cadangan pada Moving Average).
    pub has_voucher_detail: bool,
}

/// Aturan perhitungan.
#[derive(Debug, Clone, Copy)]
pub struct Rules {
    /// Metode valuasi.
    pub method: ValuationMethod,
    /// `float_precision`.
    pub float_precision: u32,
    /// Presisi `stock_value`.
    pub currency_precision: u32,
    /// Metode pembulatan sistem.
    pub rounding: Rounding,
    /// Stok negatif diizinkan.
    pub allow_negative_stock: bool,
}

impl Rules {
    fn flt(&self, value: f64, precision: u32) -> f64 {
        rounded(value, precision, self.rounding)
    }
}

/// Hasil pergerakan yang disimpan di Stock Ledger Entry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Outcome {
    /// `incoming_rate` (0 untuk barang keluar).
    pub incoming_rate: f64,
    /// `stock_value_difference`.
    pub stock_value_difference: f64,
}

/// Terapkan satu pergerakan ke saldo. `fallback` memberi rate bila saldo tidak punya (stok negatif). Bila stok
/// menjadi negatif padahal tidak diizinkan, hanya `qty` yang diubah dan kekurangannya dikembalikan sebagai `Err`.
pub fn apply(
    rules: &Rules,
    balance: &mut Balance,
    movement: &Movement,
    fallback: &mut dyn FnMut() -> f64,
) -> Result<Outcome, f64> {
    let actual = movement.actual_qty;
    if !rules.allow_negative_stock {
        let shortage = rules.flt(balance.qty + actual, rules.float_precision);
        if shortage < 0.0 {
            balance.qty += actual;
            return Err(shortage);
        }
    }
    let previous_value = balance.value;
    if let Some((qty, rate)) = movement.reconcile {
        balance.rate = rate;
        balance.qty = qty;
        balance.value = qty * rate;
        if rules.method != ValuationMethod::MovingAverage {
            balance.queue = vec![[qty, rate]];
        }
    } else if rules.method == ValuationMethod::MovingAverage {
        moving_average(balance, movement, fallback);
        balance.qty += actual;
        balance.value = balance.qty * balance.rate;
        if rules.flt(balance.qty, rules.float_precision) != 0.0 {
            balance.rate = rules.flt(balance.value, rules.currency_precision)
                / rules.flt(balance.qty, rules.float_precision);
        }
    } else {
        queue_values(rules, balance, movement, fallback);
    }
    balance.value = rules.flt(balance.value, rules.currency_precision);
    if rules.flt(balance.qty, rules.float_precision) == 0.0 {
        balance.value = 0.0;
    }
    balance.qty = rules.flt(balance.qty, rules.float_precision);
    Ok(Outcome {
        incoming_rate: if actual < 0.0 { 0.0 } else { movement.incoming_rate },
        stock_value_difference: balance.value - previous_value,
    })
}

/// Entri dengan Serial and Batch Bundle: nilai perubahannya sudah dihitung per batch/nomor seri (`amount`).
/// Kekurangan stok dikembalikan sebagai `Err` seperti [`apply`].
pub fn apply_amount(
    rules: &Rules,
    balance: &mut Balance,
    actual_qty: f64,
    incoming_rate: f64,
    amount: f64,
) -> Result<Outcome, f64> {
    if !rules.allow_negative_stock {
        let shortage = rules.flt(balance.qty + actual_qty, rules.float_precision);
        if shortage < 0.0 {
            balance.qty += actual_qty;
            return Err(shortage);
        }
    }
    let previous_value = balance.value;
    balance.value = round_off_if_near_zero(balance.value + amount);
    balance.qty = rules.flt(balance.qty + actual_qty, rules.float_precision);
    if balance.qty != 0.0 {
        balance.rate = rules.flt(balance.value, rules.float_precision) / balance.qty;
    }
    balance.value = rules.flt(balance.value, rules.currency_precision);
    if balance.qty == 0.0 {
        balance.value = 0.0;
    }
    Ok(Outcome {
        incoming_rate: if actual_qty < 0.0 { 0.0 } else { incoming_rate },
        stock_value_difference: balance.value - previous_value,
    })
}

/// `get_moving_average_values`.
fn moving_average(balance: &mut Balance, movement: &Movement, fallback: &mut dyn FnMut() -> f64) {
    let actual = movement.actual_qty;
    let new_qty = balance.qty + actual;
    let (incoming, outgoing) = (movement.incoming_rate, movement.outgoing_rate);
    if new_qty >= 0.0 {
        if actual > 0.0 {
            if balance.qty <= 0.0 {
                balance.rate = incoming;
            } else {
                balance.rate = (balance.qty * balance.rate + actual * incoming) / new_qty;
            }
        } else if outgoing != 0.0 {
            if new_qty != 0.0 {
                let value = balance.qty * balance.rate + actual * outgoing;
                balance.rate = value.max(0.0) / new_qty;
            } else {
                balance.rate = outgoing;
            }
        }
    } else {
        if balance.qty >= 0.0 && outgoing != 0.0 {
            balance.rate = outgoing;
        }
        if balance.rate == 0.0 && actual > 0.0 {
            balance.rate = incoming;
        }
        if balance.rate == 0.0 && movement.has_voucher_detail {
            balance.rate = fallback();
        }
    }
}

/// `update_queue_values` (FIFO/LIFO).
fn queue_values(
    rules: &Rules,
    balance: &mut Balance,
    movement: &Movement,
    fallback: &mut dyn FnMut() -> f64,
) {
    let actual = movement.actual_qty;
    balance.qty = round_off_if_near_zero(balance.qty + actual);
    let method = if rules.method == ValuationMethod::Lifo {
        Method::Lifo
    } else {
        Method::Fifo
    };
    let mut queue = Valuation::new(method, std::mem::take(&mut balance.queue));
    let (_, previous_value) = queue.total_stock_and_value();
    if actual > 0.0 {
        queue.add_stock(actual, movement.incoming_rate);
    } else {
        queue.remove_stock(
            actual.abs(),
            movement.outgoing_rate,
            fallback,
            movement.is_return_purchase_entry,
        );
    }
    let (queue_qty, queue_value) = queue.total_stock_and_value();
    balance.queue = queue.state;
    balance.value = round_off_if_near_zero(balance.value + (queue_value - previous_value));
    if balance.queue.is_empty() {
        let rate = [movement.incoming_rate, movement.outgoing_rate]
            .into_iter()
            .find(|r| *r != 0.0)
            .unwrap_or(balance.rate);
        balance.queue.push([0.0, rate]);
    }
    if rules.flt(queue_qty, rules.float_precision) != 0.0 {
        balance.rate = queue_value / queue_qty;
    }
}
