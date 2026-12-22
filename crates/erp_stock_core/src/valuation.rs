//! Antrean valuasi FIFO dan LIFO (STK-04-042). Port `erpnext/stock/valuation.py`.
//!
//! Memakai `f64` dengan urutan operasi yang sama persis dengan Python (lihat ADR-004): antrean disimpan sebagai
//! JSON di `Stock Ledger Entry.stock_queue`, yang dibaca kedua sistem selama berbagi database.

use frappe_core::float::rounded;
use frappe_core::num::Rounding;

/// Satu bin `[qty, rate]`.
pub type StockBin = [f64; 2];

const QTY: usize = 0;
const RATE: usize = 1;

/// `round_rate`: pembulatan ke presisi database untuk mencocokkan rate bin.
#[must_use]
pub fn round_rate(rate: f64) -> f64 {
    rounded(rate, 9, Rounding::Commercial)
}

/// `round_off_if_near_zero` (presisi 7).
#[must_use]
pub fn round_off_if_near_zero(number: f64) -> f64 {
    if number.abs() < 1e-7 { 0.0 } else { number }
}

/// Metode antrean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// First in, first out.
    Fifo,
    /// Last in, first out.
    Lifo,
}

/// `FIFOValuation` / `LIFOValuation`.
#[derive(Debug, Clone, PartialEq)]
pub struct Valuation {
    /// Metode konsumsi.
    pub method: Method,
    /// Antrean bin, yang terbaru di akhir.
    pub state: Vec<StockBin>,
}

impl Valuation {
    /// Antrean dari keadaan tersimpan.
    #[must_use]
    pub fn new(method: Method, state: Vec<StockBin>) -> Self {
        Valuation { method, state }
    }

    /// `get_total_stock_and_value`.
    #[must_use]
    pub fn total_stock_and_value(&self) -> (f64, f64) {
        let (mut qty, mut value) = (0.0, 0.0);
        for bin in &self.state {
            qty += bin[QTY];
            value += bin[QTY] * bin[RATE];
        }
        (round_off_if_near_zero(qty), round_off_if_near_zero(value))
    }

    /// `add_stock`: stok masuk (sama untuk FIFO dan LIFO).
    pub fn add_stock(&mut self, qty: f64, rate: f64) {
        if self.state.is_empty() {
            self.state.push([0.0, 0.0]);
        }
        let Some(last) = self.state.last_mut() else { return };
        #[allow(clippy::float_cmp)] // Python: rate sama persis digabung
        if last[RATE] == rate {
            last[QTY] += qty;
        } else if last[QTY] > 0.0 {
            self.state.push([qty, rate]);
        } else {
            let qty = last[QTY] + qty;
            if qty > 0.0 {
                *last = [qty, rate];
            } else {
                last[QTY] = qty;
            }
        }
    }

    /// Indeks bin yang dikonsumsi berikutnya (antrean tidak kosong).
    fn next_bin(&self, outgoing_rate: f64, is_return_purchase_entry: bool) -> usize {
        let matching = round_rate(outgoing_rate);
        #[allow(clippy::float_cmp)]
        let same = |bin: &StockBin| round_rate(bin[RATE]) == matching;
        match self.method {
            Method::Fifo if outgoing_rate > 0.0 || is_return_purchase_entry => {
                self.state.iter().position(same).unwrap_or(0)
            }
            Method::Fifo => 0,
            Method::Lifo => {
                let last = self.state.len() - 1;
                if is_return_purchase_entry {
                    self.state.iter().rposition(same).unwrap_or(last)
                } else {
                    last
                }
            }
        }
    }

    /// `remove_stock`: keluarkan `qty` dan kembalikan bin yang dikonsumsi. `rate_generator` dipanggil bila antrean
    /// kosong.
    pub fn remove_stock(
        &mut self,
        qty: f64,
        outgoing_rate: f64,
        rate_generator: &mut dyn FnMut() -> f64,
        is_return_purchase_entry: bool,
    ) -> Vec<StockBin> {
        let mut qty = qty;
        let mut consumed = Vec::new();
        while qty != 0.0 && !qty.is_nan() {
            if self.state.is_empty() {
                self.state.push([0.0, rate_generator()]);
            }
            let index = self.next_bin(outgoing_rate, is_return_purchase_entry);
            let bin = self.state[index];
            if qty >= bin[QTY] {
                qty = round_off_if_near_zero(qty - bin[QTY]);
                consumed.push(self.state.remove(index));
                if self.state.is_empty() && qty != 0.0 {
                    // stok habis tetapi masih diminta: stok negatif disimpan sebagai bin negatif
                    let rate = if outgoing_rate == 0.0 {
                        bin[RATE]
                    } else {
                        outgoing_rate
                    };
                    self.state.push([-qty, rate]);
                    consumed.push([qty, rate]);
                    break;
                }
            } else {
                self.state[index][QTY] = round_off_if_near_zero(bin[QTY] - qty);
                consumed.push([qty, bin[RATE]]);
                qty = 0.0;
            }
        }
        consumed
    }
}
