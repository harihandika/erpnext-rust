//! Stock Ageing (STK-07-040): antrean FIFO umur stok per item-gudang (`FIFOSlots`).
//!
//! Sama dengan Python: slot qty `[qty, tanggal, nilai]`, slot serial, dan slot batch; transfer dalam satu
//! voucher memindahkan slot; retur pembelian memakan slot seharga returnya; Stock Reconciliation menghitung
//! selisih qty. Belum: Stock Closing Balance, netting Adjustment Entry, dan retur subkontrak.

use std::collections::{HashMap, HashSet};

use frappe_core::float::rounded;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::prelude::ToPrimitive;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::num::{Rounding, cint};
use frappe_core::report::{Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

use erp_stock_core::balance::ValuationMethod;
use erp_stock_core::batch::serial_nos;
use erp_stock_core::ledger::valuation_method;

use super::inventory::{inside, row};
use super::{allowed_companies, allowed_warehouses, column, filter, flag, in_subtrees, list, number, text};

/// Satu slot antrean.
#[derive(Debug, Clone, PartialEq)]
pub enum Slot {
    /// Stok tanpa serial/batch.
    Qty {
        /// Qty slot.
        qty: f64,
        /// Tanggal masuk.
        date: Option<NaiveDate>,
        /// Nilai slot.
        value: f64,
    },
    /// Satu nomor seri.
    Serial {
        /// Nomor seri (huruf besar).
        serial: String,
        /// Tanggal pertama masuk.
        date: Option<NaiveDate>,
        /// Nilai.
        value: f64,
    },
    /// Stok sebuah batch.
    Batch {
        /// Batch (huruf besar).
        batch: String,
        /// `use_batchwise_valuation`.
        batchwise: bool,
        /// Qty slot.
        qty: f64,
        /// Tanggal batch pertama masuk.
        date: Option<NaiveDate>,
        /// Nilai slot.
        value: f64,
    },
}

impl Slot {
    /// Qty slot; satu nomor seri = 1.
    pub fn qty(&self) -> f64 {
        match self {
            Slot::Qty { qty, .. } | Slot::Batch { qty, .. } => *qty,
            Slot::Serial { .. } => 1.0,
        }
    }

    /// Nilai slot.
    pub fn value(&self) -> f64 {
        match self {
            Slot::Qty { value, .. } | Slot::Serial { value, .. } | Slot::Batch { value, .. } => *value,
        }
    }

    /// Tanggal masuk.
    pub fn date(&self) -> Option<NaiveDate> {
        match self {
            Slot::Qty { date, .. } | Slot::Serial { date, .. } | Slot::Batch { date, .. } => *date,
        }
    }

    /// `flt(slot[0])`: qty hanya untuk slot qty (teks serial/batch bernilai 0).
    fn head_qty(&self) -> f64 {
        match self {
            Slot::Qty { qty, .. } => *qty,
            _ => 0.0,
        }
    }
}

/// Bagian batch sebuah entri ledger: qty dan nilai tanpa tanda.
#[derive(Debug, Clone)]
pub struct BatchPart {
    /// Batch (huruf besar).
    pub batch: String,
    /// `use_batchwise_valuation`.
    pub batchwise: bool,
    /// Qty.
    pub qty: f64,
    /// Nilai.
    pub value: f64,
}

/// Satu Stock Ledger Entry yang diolah, urut waktu posting.
#[derive(Debug, Clone, Default)]
pub struct AgeingEntry {
    /// Item.
    pub item: String,
    /// Gudang.
    pub warehouse: String,
    /// Tanggal posting.
    pub posting_date: NaiveDate,
    /// `actual_qty`.
    pub actual_qty: f64,
    /// `qty_after_transaction`.
    pub qty_after: f64,
    /// `stock_value_difference`.
    pub value_difference: f64,
    /// `valuation_rate`.
    pub valuation_rate: f64,
    /// `voucher_type`.
    pub voucher_type: String,
    /// `voucher_no`.
    pub voucher_no: String,
    /// `voucher_detail_no`.
    pub voucher_detail_no: String,
    /// Item memakai nomor seri.
    pub has_serial_no: bool,
    /// Item memakai batch.
    pub has_batch_no: bool,
    /// Kolom `serial_no` lama (huruf besar).
    pub serial_nos: Vec<String>,
    /// Kolom `batch_no` lama (huruf besar) dan `use_batchwise_valuation`-nya.
    pub batch_no: Option<(String, bool)>,
    /// Entri Serial and Batch Bundle: nomor seri (huruf besar) dan batch.
    pub bundle: Option<(Vec<String>, Vec<BatchPart>)>,
}

/// Antrean sebuah item-gudang (atau item).
#[derive(Debug, Clone, Default)]
pub struct Queue {
    /// Item.
    pub item: String,
    /// Gudang; kosong bila digabung per item.
    pub warehouse: String,
    /// Slot.
    pub slots: Vec<Slot>,
    /// Total `actual_qty`.
    pub total_qty: f64,
    /// Item memakai nomor seri.
    pub has_serial_no: bool,
    /// Item memakai batch.
    pub has_batch_no: bool,
    qty_after: f64,
    valuation_rate: f64,
    batch_dates: HashMap<String, NaiveDate>,
}

type TransferKey = (String, String, String);

/// `FIFOSlots`.
#[derive(Debug)]
pub struct FifoSlots {
    precision: u32,
    rounding: Rounding,
    queues: Vec<Queue>,
    index: HashMap<(String, String), usize>,
    transferred: HashMap<TransferKey, Vec<Slot>>,
    transfer_date: Option<NaiveDate>,
    serial_dates: HashMap<(String, String), NaiveDate>,
    negative_batches: HashSet<(String, String)>,
    lifo: HashSet<String>,
    moving_average: HashSet<String>,
    reco_resets: HashSet<String>,
}

fn round_near_zero(value: f64) -> f64 {
    if value.abs() < 1e-2 { 0.0 } else { value }
}

impl FifoSlots {
    /// `lifo` dan `moving_average` berisi item dengan metode itu; `reco_resets` berisi `voucher_detail_no`
    /// Stock Reconciliation lama berserial yang hanya punya satu entri.
    pub fn new(
        precision: u32,
        rounding: Rounding,
        lifo: HashSet<String>,
        moving_average: HashSet<String>,
        reco_resets: HashSet<String>,
    ) -> Self {
        Self {
            precision,
            rounding,
            queues: Vec::new(),
            index: HashMap::new(),
            transferred: HashMap::new(),
            transfer_date: None,
            serial_dates: HashMap::new(),
            negative_batches: HashSet::new(),
            lifo,
            moving_average,
            reco_resets,
        }
    }

    fn round(&self, value: f64) -> f64 {
        rounded(value, self.precision, self.rounding)
    }

    /// Memproses seluruh entri lalu menghasilkan antrean per item-gudang, atau per item bila `by_warehouse`
    /// salah.
    pub fn generate(mut self, entries: &[AgeingEntry], by_warehouse: bool) -> Vec<Queue> {
        for entry in entries {
            self.process(entry);
        }
        for queue in &mut self.queues {
            if !queue.has_serial_no && !queue.has_batch_no && self.moving_average.contains(&queue.item) {
                let rate = queue.valuation_rate;
                for slot in &mut queue.slots {
                    if let Slot::Qty { qty, value, .. } = slot {
                        *value = *qty * rate;
                    }
                }
            }
            if queue.has_batch_no {
                rebalance(&mut queue.slots);
            }
        }
        if by_warehouse {
            return self.queues;
        }
        let mut out: Vec<Queue> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        for queue in self.queues {
            let at = *index.entry(queue.item.clone()).or_insert_with(|| {
                out.push(Queue {
                    item: queue.item.clone(),
                    ..Queue::default()
                });
                out.len() - 1
            });
            let total = &mut out[at];
            total.slots.extend(queue.slots);
            total.total_qty += queue.total_qty;
            total.has_serial_no = queue.has_serial_no;
            total.has_batch_no = queue.has_batch_no;
        }
        out
    }

    fn process(&mut self, entry: &AgeingEntry) {
        let key = (entry.item.clone(), entry.warehouse.clone());
        let at = *self.index.entry(key).or_insert_with(|| {
            self.queues.push(Queue {
                item: entry.item.clone(),
                warehouse: entry.warehouse.clone(),
                ..Queue::default()
            });
            self.queues.len() - 1
        });
        if self.transfer_date != Some(entry.posting_date) {
            self.transferred.clear();
            self.transfer_date = Some(entry.posting_date);
        }
        let transfer = (
            entry.voucher_no.clone(),
            entry.item.clone(),
            entry.warehouse.clone(),
        );
        let mut queue = std::mem::take(&mut self.queues[at]);
        let mut transferred = self.transferred.remove(&transfer).unwrap_or_default();

        let mut actual_qty = entry.actual_qty;
        let mut value_difference = entry.value_difference;
        let serial_reco = entry.has_serial_no
            && (entry.batch_no.is_none() || !entry.serial_nos.is_empty() || entry.bundle.is_some());
        if entry.voucher_type == "Stock Reconciliation" {
            if serial_reco && self.reco_resets.contains(&entry.voucher_detail_no) {
                value_difference = entry.qty_after * entry.valuation_rate;
                actual_qty = entry.qty_after;
                queue.qty_after = 0.0;
                queue.total_qty = 0.0;
                queue.slots.clear();
            } else {
                actual_qty = entry.qty_after - queue.qty_after;
            }
        }

        let mut serials = entry.serial_nos.clone();
        let mut batches: Vec<BatchPart> = entry
            .batch_no
            .iter()
            .map(|(batch, batchwise)| BatchPart {
                batch: batch.clone(),
                batchwise: *batchwise,
                qty: actual_qty.abs(),
                value: value_difference.abs(),
            })
            .collect();
        if let Some((bundle_serials, bundle_batches)) = &entry.bundle {
            if entry.has_serial_no {
                serials = bundle_serials.clone();
            } else if entry.has_batch_no {
                batches = bundle_batches.clone();
            }
        }

        if actual_qty > 0.0 {
            self.incoming(
                entry,
                &mut queue,
                &mut transferred,
                (actual_qty, value_difference),
                &serials,
                &batches,
            );
        } else if !serials.is_empty() {
            queue.slots.retain(|slot| match slot {
                Slot::Serial { serial, .. } => !serials.contains(serial),
                _ => true,
            });
        } else {
            let from_end = self.lifo.contains(&entry.item);
            if batches.is_empty() {
                self.consume(
                    entry,
                    &mut queue.slots,
                    &mut transferred,
                    (actual_qty.abs(), value_difference.abs()),
                    from_end,
                );
            } else {
                self.consume_batches(entry, &mut queue.slots, &mut transferred, &batches, from_end);
            }
        }

        if entry.voucher_type == "Stock Reconciliation" && !entry.has_serial_no {
            if entry.has_batch_no {
                if actual_qty > 0.0 {
                    self.revalue_batches(&mut queue.slots, &batches);
                }
            } else {
                for slot in &mut queue.slots {
                    if let Slot::Qty { qty, value, .. } = slot {
                        *value = *qty * entry.valuation_rate;
                    }
                }
            }
        }

        queue.qty_after = entry.qty_after;
        queue.total_qty += actual_qty;
        queue.has_serial_no = entry.has_serial_no;
        queue.has_batch_no = entry.has_batch_no;
        queue.valuation_rate = entry.valuation_rate;
        if entry.has_serial_no {
            let held = cint(&json!(queue.qty_after), 0);
            if held <= 0 {
                queue.slots.clear();
            } else if let Ok(held) = usize::try_from(held) {
                queue.slots.truncate(held);
            }
        }
        self.queues[at] = queue;
        self.transferred.insert(transfer, transferred);
    }

    fn incoming(
        &mut self,
        entry: &AgeingEntry,
        queue: &mut Queue,
        transferred: &mut Vec<Slot>,
        (actual_qty, value_difference): (f64, f64),
        serials: &[String],
        batches: &[BatchPart],
    ) {
        if !transferred.is_empty() {
            let serials = if entry.has_serial_no {
                serials.to_vec()
            } else {
                Vec::new()
            };
            self.transfer_in(
                entry,
                &mut queue.slots,
                transferred,
                (actual_qty, value_difference),
                batches.to_vec(),
                serials,
            );
        } else if !serials.is_empty() && entry.has_serial_no {
            let rate = value_difference / actual_qty;
            for serial in serials {
                let date = self.serial_date(serial, &entry.warehouse, entry.posting_date);
                queue.slots.push(Slot::Serial {
                    serial: serial.clone(),
                    date: Some(date),
                    value: rate,
                });
            }
        } else if !batches.is_empty() && entry.has_batch_no {
            for part in batches.iter() {
                let (qty, value) = self.neutralize(&mut queue.slots, entry, part);
                if qty == 0.0 {
                    continue;
                }
                let date = *queue
                    .batch_dates
                    .entry(part.batch.clone())
                    .or_insert(entry.posting_date);
                queue.slots.push(Slot::Batch {
                    batch: part.batch.clone(),
                    batchwise: part.batchwise,
                    qty,
                    date: Some(date),
                    value,
                });
            }
        } else {
            match queue.slots.first_mut() {
                Some(Slot::Qty { qty, date, value }) if *qty <= 0.0 => {
                    *qty += actual_qty;
                    *date = Some(entry.posting_date);
                    *value += value_difference;
                }
                _ => queue.slots.push(Slot::Qty {
                    qty: actual_qty,
                    date: Some(entry.posting_date),
                    value: value_difference,
                }),
            }
        }
    }

    fn serial_date(&mut self, serial: &str, warehouse: &str, date: NaiveDate) -> NaiveDate {
        *self
            .serial_dates
            .entry((serial.to_string(), warehouse.to_string()))
            .or_insert(date)
    }

    /// Menutup slot batch negatif sebelum menambah slot baru.
    fn neutralize(&mut self, slots: &mut Vec<Slot>, entry: &AgeingEntry, part: &BatchPart) -> (f64, f64) {
        let (mut qty, mut value) = (part.qty, part.value);
        let key = (part.batch.clone(), entry.warehouse.clone());
        if qty == 0.0 || !self.negative_batches.contains(&key) {
            return (qty, value);
        }
        let mut remain = false;
        let mut at = 0;
        while at < slots.len() {
            let Slot::Batch {
                batch,
                batchwise,
                qty: slot_qty,
                date,
                value: slot_value,
            } = &mut slots[at]
            else {
                at += 1;
                continue;
            };
            if *batch != part.batch || *batchwise != part.batchwise || *slot_qty >= 0.0 {
                at += 1;
                continue;
            }
            let adjust = qty.min(slot_qty.abs());
            let adjust_value = if adjust == qty {
                value
            } else {
                value * (adjust / qty)
            };
            *slot_qty += adjust;
            *date = Some(entry.posting_date);
            *slot_value += adjust_value;
            qty -= adjust;
            value -= adjust_value;
            if *slot_qty == 0.0 && *slot_value == 0.0 {
                slots.remove(at);
            } else {
                remain |= *slot_qty < 0.0;
                at += 1;
            }
            if qty == 0.0 {
                remain = true;
                break;
            }
        }
        if !remain {
            self.negative_batches.remove(&key);
        }
        (qty, value)
    }

    fn consume_batches(
        &mut self,
        entry: &AgeingEntry,
        slots: &mut Vec<Slot>,
        transferred: &mut Vec<Slot>,
        batches: &[BatchPart],
        from_end: bool,
    ) {
        for part in batches {
            let (mut wanted, mut wanted_value) = (part.qty, part.value);
            let mut emptied = Vec::new();
            let mut order: Vec<usize> = (0..slots.len()).collect();
            if from_end {
                order.reverse();
            }
            for at in order {
                let Slot::Batch {
                    batch,
                    batchwise,
                    qty,
                    date,
                    value,
                } = &mut slots[at]
                else {
                    continue;
                };
                let usable = *qty > 0.0
                    && if part.batchwise {
                        *batch == part.batch
                    } else {
                        !*batchwise
                    };
                if !usable {
                    continue;
                }
                if *qty <= wanted {
                    wanted -= *qty;
                    wanted_value -= *value;
                    transferred.push(Slot::Qty {
                        qty: *qty,
                        date: *date,
                        value: *value,
                    });
                    emptied.push(at);
                } else {
                    *qty -= wanted;
                    *value -= wanted_value;
                    transferred.push(Slot::Qty {
                        qty: wanted,
                        date: *date,
                        value: wanted_value,
                    });
                    wanted = 0.0;
                    wanted_value = 0.0;
                    break;
                }
            }
            emptied.sort_unstable();
            for at in emptied.into_iter().rev() {
                slots.remove(at);
            }
            if wanted != 0.0 {
                slots.push(Slot::Batch {
                    batch: part.batch.clone(),
                    batchwise: part.batchwise,
                    qty: -wanted,
                    date: Some(entry.posting_date),
                    value: -wanted_value,
                });
                self.negative_batches
                    .insert((part.batch.clone(), entry.warehouse.clone()));
                transferred.push(Slot::Qty {
                    qty: wanted,
                    date: Some(entry.posting_date),
                    value: wanted_value,
                });
            }
        }
    }

    fn consume(
        &mut self,
        entry: &AgeingEntry,
        slots: &mut Vec<Slot>,
        transferred: &mut Vec<Slot>,
        (mut wanted, mut wanted_value): (f64, f64),
        from_end: bool,
    ) {
        if wanted != 0.0
            && matches!(
                entry.voucher_type.as_str(),
                "Purchase Receipt" | "Purchase Invoice"
            )
        {
            (wanted, wanted_value) =
                consume_at_return_rate(slots, transferred, (wanted, wanted_value), from_end);
        }
        while wanted != 0.0 {
            if slots.is_empty() {
                slots.push(Slot::Qty {
                    qty: -wanted,
                    date: Some(entry.posting_date),
                    value: -wanted_value,
                });
                transferred.push(Slot::Qty {
                    qty: wanted,
                    date: Some(entry.posting_date),
                    value: wanted_value,
                });
                return;
            }
            let at = if from_end { slots.len() - 1 } else { 0 };
            let qty = slots[at].head_qty();
            if 0.0 < qty && qty <= wanted {
                wanted -= qty;
                wanted_value -= slots[at].value();
                transferred.push(slots.remove(at));
            } else {
                let date = slots[at].date();
                if let Slot::Qty {
                    qty: slot_qty,
                    value: slot_value,
                    ..
                } = &mut slots[at]
                {
                    *slot_qty -= wanted;
                    *slot_value -= wanted_value;
                }
                transferred.push(Slot::Qty {
                    qty: wanted,
                    date,
                    value: wanted_value,
                });
                return;
            }
        }
    }

    /// Slot yang keluar pada voucher yang sama masuk kembali dengan tanggal aslinya.
    fn transfer_in(
        &mut self,
        entry: &AgeingEntry,
        slots: &mut Vec<Slot>,
        transferred: &mut Vec<Slot>,
        (mut wanted, mut wanted_value): (f64, f64),
        mut batches: Vec<BatchPart>,
        mut serials: Vec<String>,
    ) {
        while wanted != 0.0 {
            let head = transferred.first().map(|s| (s.head_qty(), s.date(), s.value()));
            let (qty, date, value) = match head {
                Some((qty, date, value)) if 0.0 < qty && qty <= wanted => {
                    transferred.remove(0);
                    wanted -= qty;
                    wanted_value -= value;
                    (qty, date, value)
                }
                None => {
                    let taken = (wanted, Some(entry.posting_date), wanted_value);
                    wanted = 0.0;
                    taken
                }
                Some((_, date, _)) => {
                    if let Some(Slot::Qty { qty, value, .. }) = transferred.first_mut() {
                        *qty -= wanted;
                        *value -= wanted_value;
                    }
                    let taken = (wanted, date, wanted_value);
                    wanted = 0.0;
                    taken
                }
            };
            for slot in self.incoming_slots(&entry.warehouse, &mut batches, &mut serials, qty, date, value) {
                add_transfer_slot(slots, slot);
            }
        }
    }

    fn incoming_slots(
        &mut self,
        warehouse: &str,
        batches: &mut Vec<BatchPart>,
        serials: &mut Vec<String>,
        qty: f64,
        date: Option<NaiveDate>,
        value: f64,
    ) -> Vec<Slot> {
        let mut out = Vec::new();
        if !serials.is_empty() {
            let count = usize::try_from(cint(&json!(qty), 0))
                .unwrap_or(0)
                .min(serials.len());
            let mut remaining = value;
            for index in 0..count {
                let serial = serials.remove(0);
                let serial_value = if index + 1 == count {
                    remaining
                } else {
                    value / count.to_f64().unwrap_or(1.0)
                };
                let date = date.map(|d| self.serial_date(&serial, warehouse, d));
                out.push(Slot::Serial {
                    serial,
                    date,
                    value: serial_value,
                });
                remaining -= serial_value;
            }
            return out;
        }
        if batches.is_empty() {
            return vec![Slot::Qty { qty, date, value }];
        }
        let (mut remaining, mut remaining_value) = (qty, value);
        while remaining != 0.0 && !batches.is_empty() {
            let part = batches[0].clone();
            let slot_qty = part.qty.min(remaining);
            let slot_value = if slot_qty == remaining {
                remaining_value
            } else {
                remaining_value * (slot_qty / remaining)
            };
            out.push(Slot::Batch {
                batch: part.batch,
                batchwise: part.batchwise,
                qty: slot_qty,
                date,
                value: slot_value,
            });
            batches[0].qty = part.qty - slot_qty;
            if batches[0].qty == 0.0 {
                batches.remove(0);
            }
            remaining -= slot_qty;
            remaining_value -= slot_value;
        }
        if remaining != 0.0 {
            out.push(Slot::Qty {
                qty: remaining,
                date,
                value: remaining_value,
            });
        }
        out
    }

    /// Batch yang direkonsiliasi penuh bernilai menurut entri rekonsiliasinya.
    fn revalue_batches(&self, slots: &mut [Slot], batches: &[BatchPart]) {
        for part in batches {
            if part.qty == 0.0 {
                continue;
            }
            let held: f64 = slots
                .iter()
                .filter_map(|s| match s {
                    Slot::Batch { batch, qty, .. } if *batch == part.batch => Some(*qty),
                    _ => None,
                })
                .sum();
            if self.round(held - part.qty) != 0.0 {
                continue;
            }
            let rate = part.value / part.qty;
            for slot in slots.iter_mut() {
                match slot {
                    Slot::Batch {
                        batch, qty, value, ..
                    } if *batch == part.batch => *value = *qty * rate,
                    _ => {}
                }
            }
        }
    }
}

fn consume_at_return_rate(
    slots: &mut Vec<Slot>,
    transferred: &mut Vec<Slot>,
    (mut wanted, mut wanted_value): (f64, f64),
    from_end: bool,
) -> (f64, f64) {
    let rate = wanted_value / wanted;
    let mut at = if from_end { slots.len() } else { 0 };
    loop {
        if from_end {
            if at == 0 {
                break;
            }
            at -= 1;
        } else if at >= slots.len() {
            break;
        }
        let held = slots[at].head_qty();
        if held <= 0.0 || (slots[at].value() / held - rate).abs() > 0.01 {
            if !from_end {
                at += 1;
            }
            continue;
        }
        let qty = held.min(wanted);
        let date = slots[at].date();
        let value = slots[at].value() * qty / held;
        let mut emptied = false;
        if let Slot::Qty {
            qty: slot_qty,
            value: slot_value,
            ..
        } = &mut slots[at]
        {
            *slot_qty = held - qty;
            *slot_value -= value;
            emptied = *slot_qty == 0.0;
        }
        if emptied {
            slots.remove(at);
        } else if !from_end {
            at += 1;
        }
        transferred.push(Slot::Qty { qty, date, value });
        wanted -= qty;
        wanted_value -= value;
        if wanted == 0.0 {
            break;
        }
    }
    (wanted, wanted_value)
}

fn add_transfer_slot(slots: &mut Vec<Slot>, incoming: Slot) {
    match incoming {
        Slot::Qty { qty, date, value } => match slots.first_mut() {
            Some(Slot::Qty {
                qty: head,
                date: head_date,
                value: head_value,
            }) if *head <= 0.0 => {
                *head += qty;
                *head_date = date;
                *head_value += value;
            }
            _ => slots.push(Slot::Qty { qty, date, value }),
        },
        Slot::Batch {
            batch,
            batchwise,
            qty,
            date,
            value,
        } => {
            let matching = slots.iter().position(|s| {
                matches!(s, Slot::Batch { batch: b, batchwise: w, qty: q, .. }
                    if *b == batch && *w == batchwise && *q <= 0.0)
            });
            let Some(at) = matching else {
                slots.push(Slot::Batch {
                    batch,
                    batchwise,
                    qty,
                    date,
                    value,
                });
                return;
            };
            let mut emptied = false;
            if let Slot::Batch {
                qty: held,
                date: held_date,
                value: held_value,
                ..
            } = &mut slots[at]
            {
                *held += qty;
                *held_date = date;
                *held_value += value;
                emptied = *held == 0.0 && round_near_zero(*held_value) == 0.0;
            }
            if emptied {
                slots.remove(at);
            }
        }
        serial @ Slot::Serial { .. } => slots.push(serial),
    }
}

/// Nilai slot batch disebar rata menurut qty, per batch batchwise atau seluruh pool.
fn rebalance(slots: &mut [Slot]) {
    let mut groups: HashMap<Option<String>, (f64, f64)> = HashMap::new();
    let group = |slot: &Slot| match slot {
        Slot::Batch { batch, batchwise, .. } => Some(batchwise.then(|| batch.clone())),
        _ => None,
    };
    for slot in slots.iter() {
        if let Some(key) = group(slot) {
            let entry = groups.entry(key).or_default();
            entry.0 += slot.qty();
            entry.1 += slot.value();
        }
    }
    for slot in slots.iter_mut() {
        let Some(key) = group(slot) else {
            continue;
        };
        let Some((qty, total)) = groups.get(&key).copied() else {
            continue;
        };
        match slot {
            Slot::Batch { qty: held, value, .. } if qty > 0.0 => *value = *held * (total / qty),
            _ => {}
        }
    }
}

/// Angka satu baris laporan.
#[derive(Debug, Clone, PartialEq)]
pub struct Aged {
    /// Total qty (dibulatkan).
    pub qty: f64,
    /// Umur rata-rata tertimbang (hari).
    pub average_age: f64,
    /// Berselang-seling qty dan nilai per rentang umur.
    pub ranges: Vec<f64>,
    /// Umur slot tertua.
    pub earliest: i64,
    /// Umur slot terbaru.
    pub latest: i64,
}

/// `format_report_data` untuk satu antrean; `None` bila qty nol atau antrean kosong.
pub fn age(
    queue: &Queue,
    ranges: &[i64],
    to_date: NaiveDate,
    precision: u32,
    rounding: Rounding,
) -> Option<Aged> {
    let round = |v: f64| rounded(v, precision, rounding);
    if round(queue.total_qty) == 0.0 {
        return None;
    }
    let mut slots: Vec<&Slot> = queue.slots.iter().filter(|s| s.date().is_some()).collect();
    slots.sort_by_key(|s| s.date());
    let days = |slot: &Slot| slot.date().map_or(0, |d| (to_date - d).num_days());
    let (earliest, latest) = (days(slots.first()?), days(slots.last()?));

    // slot batch dilaporkan sebagai slot qty; nomor seri dihitung satu
    let counted = |slot: &Slot| match slot {
        Slot::Batch { qty, .. } | Slot::Qty { qty, .. } => *qty,
        Slot::Serial { .. } => 1.0,
    };
    let (mut aged, mut total) = (0.0, 0.0);
    for slot in &slots {
        let qty = counted(slot);
        aged += days(slot).to_f64().unwrap_or(0.0) * qty;
        total += qty;
    }
    let average_age = if total == 0.0 {
        0.0
    } else {
        rounded(aged / total, 2, rounding)
    };

    let mut buckets = vec![0.0; ranges.len() * 2 + 2];
    for slot in &slots {
        let age = days(slot);
        let at = ranges
            .iter()
            .position(|limit| age <= *limit)
            .unwrap_or(ranges.len())
            * 2;
        let qty = if queue.has_serial_no { 1.0 } else { slot.qty() };
        buckets[at] = round(buckets[at] + qty);
        buckets[at + 1] = round(buckets[at + 1] + slot.value());
        if buckets[at] == 0.0 && round_near_zero(buckets[at + 1]) == 0.0 {
            buckets[at + 1] = 0.0;
        }
    }
    Some(Aged {
        qty: round(queue.total_qty),
        average_age,
        ranges: buckets,
        earliest,
        latest,
    })
}

/// Batas rentang umur dari filter `range` ("30, 60, 90").
fn age_ranges(text: Option<&str>) -> Vec<i64> {
    let mut ranges: Vec<i64> = text
        .unwrap_or("30, 60, 90")
        .split(',')
        .filter_map(|v| v.trim().parse().ok())
        .collect();
    ranges.sort_unstable();
    ranges
}

fn decimal(row: &Row, key: &str) -> f64 {
    number(row, key).to_f64().unwrap_or(0.0)
}

fn day(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.get(..10)?, "%Y-%m-%d").ok()
}

/// Entri ledger yang masuk filter, beserta data item yang dipakai.
struct Source {
    entries: Vec<AgeingEntry>,
    items: HashMap<String, Row>,
    lifo: HashSet<String>,
    moving_average: HashSet<String>,
    reco_resets: HashSet<String>,
}

fn upper(values: Vec<String>) -> Vec<String> {
    values.into_iter().map(|v| v.to_uppercase()).collect()
}

pub(super) fn warehouse_scope(ctx: &mut Ctx<'_>, filters: &Row) -> Result<Option<Vec<String>>> {
    let names = list(filters, "warehouse");
    let mut scope = if !names.is_empty() {
        let all = ctx.store.find("Warehouse", &[])?;
        Some(in_subtrees(&all, &names)?)
    } else if let Some(kind) = filter(filters, "warehouse_type") {
        let found: Vec<String> = ctx
            .store
            .find("Warehouse", &[("warehouse_type", Value::from(kind))])?
            .iter()
            .filter(|w| !flag(w, "is_group"))
            .map(|w| text(w, "name").to_string())
            .collect();
        (!found.is_empty()).then_some(found)
    } else {
        None
    };
    for allowed in [
        super::inventory::permitted(ctx, "Warehouse")?,
        allowed_warehouses(ctx)?,
    ]
    .into_iter()
    .flatten()
    {
        scope = Some(match scope {
            Some(current) => current.into_iter().filter(|w| allowed.contains(w)).collect(),
            None => allowed,
        });
    }
    Ok(scope)
}

fn source(ctx: &mut Ctx<'_>, filters: &Row, to_date: NaiveDate) -> Result<Source> {
    let company = filter(filters, "company").unwrap_or("");
    let wanted = list(filters, "item_code");
    let brand = filter(filters, "brand");
    let mut items: HashMap<String, Row> = HashMap::new();
    for item in ctx.store.find("Item", &[])? {
        let name = text(&item, "name").to_string();
        if (wanted.is_empty() || wanted.contains(&name)) && brand.is_none_or(|b| b == text(&item, "brand")) {
            items.insert(name, item);
        }
    }
    let scope = warehouse_scope(ctx, filters)?;
    let companies = allowed_companies(ctx, "Stock Ledger Entry")?;
    let until = format!("{} 23:59:59.999999", to_date.format("%Y-%m-%d"));
    let mut rows = ctx
        .store
        .find("Stock Ledger Entry", &[("company", Value::from(company))])?;
    rows.retain(|r| {
        !flag(r, "is_cancelled")
            && items.contains_key(text(r, "item_code"))
            && text(r, "posting_datetime") <= until.as_str()
            && inside(scope.as_deref(), text(r, "warehouse"))
            && companies.as_ref().is_none_or(|c| c.iter().any(|n| n == company))
    });
    rows.sort_by(|a, b| {
        ["posting_datetime", "creation", "name"]
            .map(|k| text(a, k))
            .cmp(&["posting_datetime", "creation", "name"].map(|k| text(b, k)))
    });

    let mut batchwise: HashMap<String, bool> = HashMap::new();
    for batch in ctx.store.find("Batch", &[])? {
        batchwise.insert(
            text(&batch, "name").to_string(),
            flag(&batch, "use_batchwise_valuation"),
        );
    }
    let mut lifo = HashSet::new();
    let mut moving_average = HashSet::new();
    for name in items.keys() {
        match valuation_method(ctx, name, company)? {
            ValuationMethod::Lifo => {
                lifo.insert(name.clone());
            }
            ValuationMethod::MovingAverage | ValuationMethod::StandardCost => {
                moving_average.insert(name.clone());
            }
            ValuationMethod::Fifo => {}
        }
    }

    let mut entries = Vec::with_capacity(rows.len());
    let mut reco_lines: HashMap<String, usize> = HashMap::new();
    for r in &rows {
        let code = text(r, "item_code");
        let Some(item) = items.get(code) else {
            continue;
        };
        let valued = |batch: &str| batchwise.get(batch).copied().unwrap_or(false);
        let bundle_name = text(r, "serial_and_batch_bundle");
        let bundle = if bundle_name.is_empty() {
            None
        } else {
            let mut lines = ctx
                .store
                .find("Serial and Batch Entry", &[("parent", Value::from(bundle_name))])?;
            lines.sort_by_key(|l| l.get("idx").map_or(0, |v| cint(v, 0)));
            let mut serials = Vec::new();
            let mut batches = Vec::new();
            for line in &lines {
                let serial = text(line, "serial_no");
                if !serial.is_empty() {
                    serials.push(serial.to_uppercase());
                }
                let batch = text(line, "batch_no");
                if !batch.is_empty() {
                    batches.push(BatchPart {
                        batch: batch.to_uppercase(),
                        batchwise: valued(batch),
                        qty: decimal(line, "qty").abs(),
                        value: decimal(line, "stock_value_difference").abs(),
                    });
                }
            }
            Some((serials, batches))
        };
        let batch = text(r, "batch_no");
        let voucher_type = text(r, "voucher_type");
        if voucher_type == "Stock Reconciliation" && flag(item, "has_serial_no") {
            *reco_lines
                .entry(text(r, "voucher_detail_no").to_string())
                .or_default() += 1;
        }
        entries.push(AgeingEntry {
            item: code.to_string(),
            warehouse: text(r, "warehouse").to_string(),
            posting_date: day(text(r, "posting_date")).unwrap_or(to_date),
            actual_qty: decimal(r, "actual_qty"),
            qty_after: decimal(r, "qty_after_transaction"),
            value_difference: decimal(r, "stock_value_difference"),
            valuation_rate: decimal(r, "valuation_rate"),
            voucher_type: voucher_type.to_string(),
            voucher_no: text(r, "voucher_no").to_string(),
            voucher_detail_no: text(r, "voucher_detail_no").to_string(),
            has_serial_no: flag(item, "has_serial_no"),
            has_batch_no: flag(item, "has_batch_no"),
            serial_nos: upper(serial_nos(text(r, "serial_no"))),
            batch_no: (!batch.is_empty()).then(|| (batch.to_uppercase(), valued(batch))),
            bundle,
        });
    }

    let mut reco_resets = HashSet::new();
    for (line, count) in reco_lines {
        if count != 1 {
            continue;
        }
        let found = store::get(ctx.store, "Stock Reconciliation Item", &line)?;
        let counted = |key: &str| found.as_ref().is_some_and(|r| !number(r, key).is_zero());
        if counted("qty") && counted("current_qty") {
            reco_resets.insert(line);
        }
    }
    Ok(Source {
        entries,
        items,
        lifo,
        moving_average,
        reco_resets,
    })
}

/// Antrean per item (gudang digabung) sampai `to_date`, untuk laporan umur dan nilai.
pub(super) fn item_queues(ctx: &mut Ctx<'_>, filters: &Row, to_date: NaiveDate) -> Result<Vec<Queue>> {
    let precision = ctx.numbers.float_precision.filter(|p| *p > 0).unwrap_or(3);
    let rounding = ctx.numbers.rounding;
    let data = source(ctx, filters, to_date)?;
    Ok(FifoSlots::new(
        precision,
        rounding,
        data.lifo,
        data.moving_average,
        data.reco_resets,
    )
    .generate(&data.entries, false))
}

/// Antrean FIFO/LIFO per (item, gudang) sampai `to_date` untuk Stock Closing Balance
/// (`get_closing_balance_queues`), sebagai JSON. Item bernomor seri tidak disertakan.
pub(crate) fn closing_queues(
    ctx: &mut Ctx<'_>,
    company: &str,
    to_date: NaiveDate,
) -> Result<HashMap<(String, String), String>> {
    let mut filters = Row::new();
    filters.insert("company".into(), Value::from(company));
    let precision = ctx.numbers.float_precision.filter(|p| *p > 0).unwrap_or(3);
    let rounding = ctx.numbers.rounding;
    let data = source(ctx, &filters, to_date)?;
    let queues = FifoSlots::new(
        precision,
        rounding,
        data.lifo,
        data.moving_average,
        data.reco_resets,
    )
    .generate(&data.entries, true);
    let text = |date: Option<NaiveDate>| date.map(|d| d.format("%Y-%m-%d").to_string());
    Ok(queues
        .into_iter()
        .filter(|q| !q.has_serial_no)
        .map(|q| {
            let slots: Vec<Value> = q
                .slots
                .iter()
                .map(|slot| match slot {
                    Slot::Qty { qty, date, value } => json!([qty, text(*date), value]),
                    Slot::Serial { serial, date, value } => json!([serial, text(*date), value]),
                    Slot::Batch {
                        batch,
                        batchwise,
                        qty,
                        date,
                        value,
                    } => json!([batch, u8::from(*batchwise), qty, text(*date), value]),
                })
                .collect();
            let state = json!({"fifo_queue": slots, "total_qty": q.total_qty,
                "qty_after_transaction": q.qty_after, "valuation_rate": q.valuation_rate});
            ((q.item, q.warehouse), state.to_string())
        })
        .collect())
}

fn execute(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let to_date = filter(filters, "to_date")
        .and_then(day)
        .ok_or_else(|| Error::validation("To Date is required"))?;
    let ranges = age_ranges(filter(filters, "range"));
    let by_warehouse = flag(filters, "show_warehouse_wise_stock");
    let precision = ctx.numbers.float_precision.filter(|p| *p > 0).unwrap_or(3);
    let rounding = ctx.numbers.rounding;
    let data = source(ctx, filters, to_date)?;
    let queues = FifoSlots::new(
        precision,
        rounding,
        data.lifo,
        data.moving_average,
        data.reco_resets,
    )
    .generate(&data.entries, by_warehouse);

    let mut aged: Vec<(Queue, Aged)> = queues
        .into_iter()
        .filter_map(|q| age(&q, &ranges, to_date, precision, rounding).map(|a| (q, a)))
        .collect();
    let mut chart = json!([]);
    if !aged.is_empty() {
        chart = json!({});
        if !by_warehouse {
            aged.sort_by(|a, b| b.1.average_age.total_cmp(&a.1.average_age));
            let top = aged.iter().take(10);
            let labels: Vec<&str> = top.clone().map(|(q, _)| q.item.as_str()).collect();
            let values: Vec<f64> = top.map(|(_, a)| a.average_age).collect();
            chart = json!({
                "data": {"labels": labels, "datasets": [{"name": "Average Age", "values": values}]},
                "type": "bar",
            });
        }
    }

    let mut columns = vec![
        column("item_code", "Item Code", "Link", Some("Item"), 100),
        column("item_name", "Item Name", "Data", None, 100),
        column("description", "Description", "Data", None, 200),
        column("item_group", "Item Group", "Link", Some("Item Group"), 100),
        column("brand", "Brand", "Link", Some("Brand"), 100),
    ];
    if by_warehouse {
        columns.push(column("warehouse", "Warehouse", "Link", Some("Warehouse"), 100));
    }
    columns.push(column("qty", "Available Qty", "Float", None, 100));
    columns.push(column("average_age", "Average Age", "Float", None, 100));
    let mut previous = 0;
    let mut labels: Vec<String> = Vec::new();
    for limit in &ranges {
        labels.push(format!("{previous} - {limit}"));
        previous = limit + 1;
    }
    labels.push(format!("{previous} - Above"));
    for (at, label) in labels.iter().enumerate() {
        let field = format!("range{}", at + 1);
        columns.push(column(&field, &format!("Age ({label})"), "Float", None, 140));
        columns.push(column(
            &format!("{field}value"),
            &format!("Value ({label})"),
            "Float",
            None,
            140,
        ));
    }
    columns.push(column("earliest", "Earliest", "Int", None, 80));
    columns.push(column("latest", "Latest", "Int", None, 80));
    columns.push(column("uom", "UOM", "Link", Some("UOM"), 100));

    let mut rows = Vec::with_capacity(aged.len());
    for (queue, values) in aged {
        let empty = Row::new();
        let item = data.items.get(&queue.item).unwrap_or(&empty);
        let field = |key: &str| item.get(key).cloned().unwrap_or(Value::Null);
        let mut out = row(vec![
            ("item_code", Value::from(queue.item.as_str())),
            ("item_name", field("item_name")),
            ("description", field("description")),
            ("item_group", field("item_group")),
            ("brand", field("brand")),
            ("qty", json!(values.qty)),
            ("average_age", json!(values.average_age)),
            ("earliest", json!(values.earliest)),
            ("latest", json!(values.latest)),
            ("uom", field("stock_uom")),
        ]);
        if by_warehouse {
            out.insert("warehouse".to_string(), queue.warehouse.into());
        }
        for (at, pair) in values.ranges.chunks(2).enumerate() {
            out.insert(format!("range{}", at + 1), json!(pair[0]));
            out.insert(format!("range{}value", at + 1), json!(pair[1]));
        }
        rows.push(out);
    }
    let mut result = ReportResult {
        columns,
        result: rows,
        ..ReportResult::default()
    };
    result.chart = Some(chart);
    Ok(result)
}

/// Laporan Stock Ageing.
pub const REPORT: Report = Report {
    name: "Stock Ageing",
    ref_doctype: "Item",
    roles: &[
        "Item Manager",
        "Stock Manager",
        "Stock User",
        "Sales User",
        "Purchase User",
        "Maintenance User",
        "Accounts User",
        "Manufacturing User",
    ],
    add_total_row: false,
    execute,
};
