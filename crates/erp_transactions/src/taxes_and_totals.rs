//! Hitung baris, diskon, pajak berantai, pembulatan, grand total, outstanding (TRX-04-007). Port
//! `erpnext/controllers/taxes_and_totals.py` (`calculate_taxes_and_totals`).
//!
//! Perhitungan memakai `f64` dan pembulatan [`frappe_core::float`] agar hasilnya identik dengan Python
//! (ADR-004). Diuji dengan golden test acak yang dihasilkan dari kode Python asli
//! (`tools/golden/taxes_and_totals.py`).
//!
//! Mesin ini murni: data yang di Python dibaca dari database (template pajak per item, pecahan mata uang, akun
//! yang dibulatkan, diskon retur sebelumnya, Pricing Rule, setting) diberikan lewat [`Settings`] dan field
//! masukan. Di luar mesin: Shipping Rule, Pricing Rule, validasi Item Tax Template, loyalty, mode pembayaran
//! default POS, HTML `other_charges_calculation`, dan diskon hasil mapping dokumen.

// Indeks baris dipakai bersamaan untuk beberapa daftar paralel (pajak, keadaan sementara, peta tarif).
#![allow(clippy::needless_range_loop)]

use std::collections::{BTreeMap, HashMap};

use frappe_core::float::{py_sum, remainder, rounded};
use frappe_core::meta::serde::{Deserialize, Serialize};
use frappe_core::num::Rounding;
use frappe_core::{Error, Result};

/// Penanda pajak yang tidak berlaku untuk item (`N/A`): tarif `None` di [`Item::item_tax_rate`].
pub const NOT_APPLICABLE: Option<f64> = None;

/// DocType yang `base_grand_total`-nya dihitung cara penjualan.
const SELLING: &[&str] = &[
    "Quotation",
    "Sales Order",
    "Delivery Note",
    "Sales Invoice",
    "POS Invoice",
];
/// DocType pembelian: pajak `Deduct` mengurangi total.
const BUYING: &[&str] = &[
    "Purchase Order",
    "Purchase Invoice",
    "Purchase Receipt",
    "Supplier Quotation",
];

/// Jenis biaya pajak (`charge_type`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub enum ChargeType {
    /// Jumlah tetap.
    #[default]
    Actual,
    /// Persen dari total bersih.
    #[serde(rename = "On Net Total")]
    OnNetTotal,
    /// Persen dari jumlah pajak baris sebelumnya.
    #[serde(rename = "On Previous Row Amount")]
    OnPreviousRowAmount,
    /// Persen dari total kumulatif baris sebelumnya.
    #[serde(rename = "On Previous Row Total")]
    OnPreviousRowTotal,
    /// Tarif per satuan qty.
    #[serde(rename = "On Item Quantity")]
    OnItemQuantity,
}

/// Baris item. Nilai uang dalam mata uang transaksi; `base_*` dalam mata uang perusahaan.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
#[allow(missing_docs)]
pub struct Item {
    pub qty: f64,
    pub rejected_qty: f64,
    pub conversion_factor: f64,
    pub price_list_rate: f64,
    pub discount_percentage: f64,
    pub discount_amount: f64,
    /// `Percentage`, `Amount`, atau kosong.
    pub margin_type: String,
    pub margin_rate_or_amount: f64,
    pub rate_with_margin: f64,
    pub rate: f64,
    pub amount: f64,
    pub net_rate: f64,
    pub net_amount: f64,
    pub base_price_list_rate: f64,
    pub base_rate_with_margin: f64,
    pub base_rate: f64,
    pub base_net_rate: f64,
    pub base_amount: f64,
    pub base_net_amount: f64,
    pub item_tax_amount: f64,
    pub distributed_discount_amount: f64,
    pub total_weight: f64,
    /// Baris alternatif Quotation tidak ikut dijumlah.
    pub is_alternative: bool,
    /// Pricing Rule diterapkan pada baris ini (margin dari rule sudah diisi pemanggil).
    pub has_pricing_rules: bool,
    /// `item.flags.keep_zero_rate`.
    pub keep_zero_rate: bool,
    /// Tarif dari Item Tax Template: akun -> tarif, `None` = tidak berlaku.
    pub item_tax_rate: BTreeMap<String, Option<f64>>,
}

/// Baris pajak/biaya.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
#[allow(missing_docs)]
pub struct Tax {
    pub charge_type: ChargeType,
    /// Nomor baris acuan (1-based) untuk tipe `On Previous Row ...`.
    pub row_id: Option<usize>,
    pub account_head: String,
    pub rate: f64,
    pub tax_amount: f64,
    pub tax_amount_after_discount_amount: f64,
    pub net_amount: f64,
    pub total: f64,
    pub base_tax_amount: f64,
    pub base_tax_amount_after_discount_amount: f64,
    pub base_net_amount: f64,
    pub base_total: f64,
    pub included_in_print_rate: bool,
    /// `Total`, `Valuation`, atau `Valuation and Total` (pembelian).
    pub category: String,
    /// `Add` atau `Deduct` (pembelian).
    pub add_deduct_tax: String,
    pub dont_recompute_tax: bool,
}

/// Baris pembayaran (POS).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
#[allow(missing_docs)]
pub struct Payment {
    pub amount: f64,
    pub base_amount: f64,
    /// Tipe Mode of Payment, mis. `Cash`.
    #[serde(rename = "type")]
    pub kind: String,
}

/// Rincian pajak per item (`item_wise_tax_details`), dalam mata uang perusahaan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct ItemWiseTax {
    /// Indeks item (0-based).
    pub item: usize,
    /// Indeks pajak (0-based).
    pub tax: usize,
    /// Tarif yang dipakai.
    pub rate: f64,
    /// Jumlah pajak.
    pub amount: f64,
    /// Dasar pengenaan.
    pub taxable_amount: f64,
}

/// Dokumen transaksi sebatas yang dipakai perhitungan.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(crate = "frappe_core::meta::serde", default)]
#[allow(missing_docs)]
pub struct Document {
    pub doctype: String,
    pub currency: String,
    pub party_account_currency: String,
    pub conversion_rate: f64,
    pub items: Vec<Item>,
    pub taxes: Vec<Tax>,
    pub payments: Vec<Payment>,
    /// `allocated_amount` setiap uang muka.
    pub advances: Vec<f64>,
    /// `Grand Total`, `Net Total`, atau kosong.
    pub apply_discount_on: String,
    pub additional_discount_percentage: f64,
    pub discount_amount: f64,
    pub base_discount_amount: f64,
    pub is_cash_or_non_trade_discount: bool,
    pub total_qty: f64,
    pub total: f64,
    pub base_total: f64,
    pub net_total: f64,
    pub base_net_total: f64,
    pub total_taxes_and_charges: f64,
    pub base_total_taxes_and_charges: f64,
    pub taxes_and_charges_added: f64,
    pub taxes_and_charges_deducted: f64,
    pub base_taxes_and_charges_added: f64,
    pub base_taxes_and_charges_deducted: f64,
    pub grand_total: f64,
    pub base_grand_total: f64,
    pub rounded_total: f64,
    pub base_rounded_total: f64,
    pub rounding_adjustment: f64,
    pub base_rounding_adjustment: f64,
    pub disable_rounded_total: bool,
    pub total_net_weight: f64,
    pub is_return: bool,
    pub return_against: String,
    pub is_debit_note: bool,
    pub is_pos: bool,
    pub is_consolidated: bool,
    pub update_outstanding_for_self: bool,
    pub is_internal_transfer: bool,
    pub total_advance: f64,
    pub paid_amount: f64,
    pub base_paid_amount: f64,
    pub write_off_amount: f64,
    pub base_write_off_amount: f64,
    pub write_off_outstanding_amount_automatically: bool,
    pub outstanding_amount: f64,
    pub change_amount: f64,
    pub base_change_amount: f64,
    pub change_adjustment: f64,
    pub base_change_adjustment: f64,
    pub redeem_loyalty_points: bool,
    pub loyalty_amount: f64,
    pub item_wise_tax_details: Vec<ItemWiseTax>,
}

/// Presisi field menurut tabel. Nama tabel: `""` (dokumen), `items`, `taxes`.
pub type Precisions = HashMap<(&'static str, &'static str), u32>;

/// Konteks perhitungan yang di Python dibaca dari database dan setting.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// Mata uang perusahaan.
    pub company_currency: String,
    /// `rounding_method`.
    pub rounding: Rounding,
    /// Presisi field Currency bila tidak ada di `precisions` (bawaan 2).
    pub currency_precision: u32,
    /// Presisi field Float/Percent bila tidak ada di `precisions` (bawaan 3).
    pub float_precision: u32,
    /// Presisi khusus per field.
    pub precisions: Precisions,
    /// `Accounts Settings.round_row_wise_tax`.
    pub round_row_wise_tax: bool,
    /// Akun yang pajaknya dibulatkan ke bilangan bulat (regional).
    pub round_off_accounts: Vec<String>,
    /// `Currency.smallest_currency_fraction_value` mata uang dokumen.
    pub smallest_currency_fraction_value: f64,
    /// Total `discount_amount` retur lain yang sudah submit atas dokumen yang sama.
    pub previous_return_discount: f64,
    /// Dokumen sedang disimpan/disubmit (`_action`): diskon tidak boleh melebihi total.
    pub saving: bool,
    /// `flags.ignore_validate`.
    pub ignore_validate: bool,
}

/// Field Float/Percent (selain itu Currency), untuk presisi bawaan.
const FLOAT_FIELDS: &[&str] = &[
    "qty",
    "rejected_qty",
    "conversion_factor",
    "discount_percentage",
    "margin_rate_or_amount",
    "total_weight",
    "conversion_rate",
    "additional_discount_percentage",
    "total_qty",
    "total_net_weight",
    "rate@taxes",
];

impl Settings {
    fn precision(&self, table: &'static str, field: &'static str) -> u32 {
        if let Some(p) = self.precisions.get(&(table, field)) {
            return *p;
        }
        let float = if field == "rate" {
            table == "taxes"
        } else {
            FLOAT_FIELDS.contains(&field)
        };
        if float {
            self.float_precision
        } else {
            self.currency_precision
        }
    }

    fn flt(&self, value: f64, table: &'static str, field: &'static str) -> f64 {
        rounded(value, self.precision(table, field), self.rounding)
    }
}

/// Nilai sementara per baris pajak (atribut `_...` dan `..._for_current_item` di Python).
#[derive(Debug, Clone, Copy, Default)]
struct TaxState {
    amount_for_item: f64,
    total_for_item: f64,
    fraction_for_item: f64,
    total_fraction_for_item: f64,
    per_qty: f64,
    total_per_qty: f64,
    running_tax: f64,
    running_base_tax: f64,
    running_taxable: f64,
    running_base_taxable: f64,
    actual_net_total: f64,
    actual_last_idx: usize,
}

#[derive(Debug, Clone, Copy, Default)]
struct ItemState {
    unrounded_net_amount: Option<f64>,
}

struct Calculator<'a> {
    s: &'a Settings,
    discount_applied: bool,
    grand_total_diff: f64,
    /// `grand_total_for_distributing_discount`.
    distribute_total: Option<f64>,
    taxes: Vec<TaxState>,
    items: Vec<ItemState>,
    /// `item.item_tax_rate` per item (`update_item_tax_map`): semua akun di tabel pajak, ditimpa template item.
    maps: Vec<BTreeMap<String, Option<f64>>>,
}

/// Menyalin nilai ke field `base_` dengan kurs (`_set_in_company_currency`).
macro_rules! base {
    ($self:ident, $row:expr, $table:literal, $rate:expr, $($field:ident => $base:ident),+) => {
        $(
            let value = $self.s.flt($row.$field, $table, stringify!($field));
            $row.$base = $self.s.flt(value * $rate, $table, stringify!($base));
        )+
    };
}

fn validation(message: impl Into<String>) -> Error {
    Error::validation(message)
}

/// Item yang ikut dijumlah (Quotation: tanpa baris alternatif).
fn included(doc: &Document, i: usize) -> bool {
    doc.doctype != "Quotation" || !doc.items[i].is_alternative
}

fn counted(doc: &Document) -> Vec<usize> {
    (0..doc.items.len()).filter(|i| included(doc, *i)).collect()
}

fn deduct(tax: &Tax) -> bool {
    tax.add_deduct_tax == "Deduct"
}

/// `validate_taxes_and_charges` dan `validate_inclusive_tax`.
fn validate_tax(doc: &mut Document, i: usize) -> Result<()> {
    let idx = i + 1;
    let tax = &doc.taxes[i];
    let previous = matches!(
        tax.charge_type,
        ChargeType::OnPreviousRowAmount | ChargeType::OnPreviousRowTotal
    );
    if matches!(tax.charge_type, ChargeType::Actual | ChargeType::OnNetTotal) && tax.row_id.is_some() {
        return Err(validation(
            "Can refer row only if the charge type is 'On Previous Row Amount' or 'Previous Row Total'",
        ));
    }
    if previous {
        if idx == 1 {
            return Err(validation(
                "Cannot select charge type as 'On Previous Row Amount' or 'On Previous Row Total' for first row",
            ));
        }
        match tax.row_id {
            None | Some(0) => {
                return Err(validation(format!("Please specify a valid Row ID for row {idx}")));
            }
            Some(row) if row >= idx => {
                return Err(validation(
                    "Cannot refer row number greater than or equal to current row number for this Charge type",
                ));
            }
            _ => {}
        }
    }
    if tax.included_in_print_rate {
        let row = tax.row_id.unwrap_or(0);
        if tax.charge_type == ChargeType::Actual {
            return Err(validation(format!(
                "Charge of type 'Actual' in row {idx} cannot be included in Item Rate or Paid Amount"
            )));
        }
        let missing = match tax.charge_type {
            ChargeType::OnPreviousRowAmount if !doc.taxes[row - 1].included_in_print_rate => {
                Some(row.to_string())
            }
            ChargeType::OnPreviousRowTotal if !doc.taxes[..row].iter().all(|t| t.included_in_print_rate) => {
                Some(format!("1 - {row}"))
            }
            _ => None,
        };
        if let Some(rows) = missing {
            return Err(validation(format!(
                "To include tax in row {idx} in Item rate, taxes in rows {rows} must also be included"
            )));
        }
        if tax.category == "Valuation" {
            return Err(validation(
                "Valuation type charges can not be marked as Inclusive",
            ));
        }
    }
    if tax.charge_type == ChargeType::Actual {
        doc.taxes[i].rate = 0.0;
    }
    Ok(())
}

impl Calculator<'_> {
    fn update_tax_maps(&mut self, doc: &Document) {
        self.maps = doc
            .items
            .iter()
            .map(|item| {
                let mut map: BTreeMap<String, Option<f64>> = doc
                    .taxes
                    .iter()
                    .map(|t| (t.account_head.clone(), Some(t.rate)))
                    .collect();
                map.extend(item.item_tax_rate.clone());
                map
            })
            .collect();
    }

    /// `_get_tax_rate`: `None` = tidak berlaku.
    fn tax_rate(&self, tax: &Tax, map: &BTreeMap<String, Option<f64>>) -> Option<f64> {
        match map.get(&tax.account_head) {
            Some(rate) => rate.map(|r| self.s.flt(r, "taxes", "rate")),
            None => Some(tax.rate),
        }
    }

    fn billed_qty(&self, doc: &Document, item: &Item) -> f64 {
        let _ = doc;
        item.qty
    }

    fn calculate_item_rate(&self, item: &mut Item) {
        let base_rate = item.price_list_rate;
        if base_rate == 0.0 {
            item.margin_type.clear();
            item.margin_rate_or_amount = 0.0;
            item.discount_percentage = 0.0;
            item.discount_amount = 0.0;
            item.rate_with_margin = 0.0;
            return;
        }
        let s = self.s;
        item.rate_with_margin = match item.margin_type.as_str() {
            "" => base_rate,
            "Percentage" => s.flt(
                base_rate * (1.0 + (item.margin_rate_or_amount / 100.0)),
                "items",
                "rate_with_margin",
            ),
            _ => s.flt(
                base_rate + item.margin_rate_or_amount,
                "items",
                "rate_with_margin",
            ),
        };
        if item.discount_percentage > 0.0 {
            item.discount_amount = s.flt(
                item.rate_with_margin * item.discount_percentage / 100.0,
                "items",
                "discount_amount",
            );
        }
        let calculated = s.flt(item.rate_with_margin - item.discount_amount, "items", "rate");
        if item.has_pricing_rules || (item.rate == 0.0 && !item.keep_zero_rate) {
            item.rate = calculated;
            return;
        }
        if item.rate == calculated {
            return;
        }
        // Tarif yang diketik menang; margin/diskon disesuaikan.
        if item.rate > base_rate {
            item.margin_type = "Amount".into();
            item.margin_rate_or_amount = s.flt(item.rate - base_rate, "items", "margin_rate_or_amount");
            item.rate_with_margin = item.rate;
            item.discount_percentage = 0.0;
            item.discount_amount = 0.0;
            return;
        }
        item.rate_with_margin = base_rate;
        item.discount_amount = s.flt(item.rate_with_margin - item.rate, "items", "discount_amount");
        item.discount_percentage = 0.0;
        item.margin_type.clear();
        item.margin_rate_or_amount = 0.0;
    }

    fn calculate_item_values(&mut self, doc: &mut Document) {
        if doc.is_consolidated || self.discount_applied {
            return;
        }
        let s = self.s;
        let conversion = doc.conversion_rate;
        for i in 0..doc.items.len() {
            let mut item = std::mem::take(&mut doc.items[i]);
            macro_rules! round {
                ($($f:ident),+) => {
                    $(item.$f = s.flt(item.$f, "items", stringify!($f));)+
                };
            }
            round!(
                qty,
                rejected_qty,
                price_list_rate,
                discount_percentage,
                discount_amount,
                margin_rate_or_amount,
                rate_with_margin,
                rate,
                amount,
                net_rate,
                net_amount,
                base_price_list_rate,
                base_rate_with_margin,
                base_rate,
                base_net_rate,
                base_amount,
                base_net_amount,
                item_tax_amount,
                distributed_discount_amount,
                total_weight
            );
            self.calculate_item_rate(&mut item);
            item.net_rate = item.rate;
            item.amount = if item.qty == 0.0
                && item.rejected_qty == 0.0
                && doc.is_return
                && doc.doctype != "Purchase Receipt"
            {
                s.flt(-item.rate, "items", "amount")
            } else if item.qty == 0.0 && doc.is_debit_note {
                s.flt(item.rate, "items", "amount")
            } else {
                s.flt(item.rate * self.billed_qty(doc, &item), "items", "amount")
            };
            item.net_amount = item.amount;
            base!(self, item, "items", conversion,
                price_list_rate => base_price_list_rate, rate_with_margin => base_rate_with_margin,
                rate => base_rate, net_rate => base_net_rate, amount => base_amount,
                net_amount => base_net_amount);
            item.item_tax_amount = 0.0;
            doc.items[i] = item;
        }
    }

    fn initialize_taxes(&mut self, doc: &mut Document) -> Result<()> {
        doc.item_wise_tax_details
            .retain(|d| doc.taxes.get(d.tax).is_some_and(|t| t.dont_recompute_tax));
        for (tax, state) in doc.taxes.iter().zip(&mut self.taxes) {
            if !tax.dont_recompute_tax {
                state.running_tax = 0.0;
                state.running_base_tax = 0.0;
                state.running_taxable = 0.0;
                state.running_base_taxable = 0.0;
            }
        }
        for i in 0..doc.taxes.len() {
            if !self.discount_applied {
                validate_tax(doc, i)?;
            }
            let keep_amount = doc.taxes[i].charge_type == ChargeType::Actual
                || (self.discount_applied && doc.apply_discount_on == "Grand Total");
            let state = &mut self.taxes[i];
            state.amount_for_item = 0.0;
            state.total_for_item = 0.0;
            state.fraction_for_item = 0.0;
            state.total_fraction_for_item = 0.0;
            let tax = &mut doc.taxes[i];
            tax.net_amount = 0.0;
            tax.total = 0.0;
            tax.tax_amount_after_discount_amount = 0.0;
            if !keep_amount {
                tax.tax_amount = 0.0;
            }
            macro_rules! round {
                ($($f:ident),+) => {
                    $(tax.$f = self.s.flt(tax.$f, "taxes", stringify!($f));)+
                };
            }
            round!(
                rate,
                tax_amount,
                base_tax_amount,
                base_tax_amount_after_discount_amount,
                base_net_amount,
                base_total
            );
        }
        Ok(())
    }

    fn determine_exclusive_rate(&mut self, doc: &mut Document) {
        if !doc.taxes.iter().any(|t| t.included_in_print_rate) {
            return;
        }
        let mut net_totals: BTreeMap<String, (f64, f64)> = BTreeMap::new();
        for n in 0..doc.items.len() {
            if !self.discount_applied {
                self.items[n].unrounded_net_amount = None;
            }
            let map = self.maps[n].clone();
            let (mut slope_total, mut intercept_total) = (0.0, 0.0);
            for i in 0..doc.taxes.len() {
                let (slope, intercept) = self.tax_fraction(doc, i, &map);
                self.taxes[i].fraction_for_item = slope;
                self.taxes[i].per_qty = intercept;
                if i == 0 {
                    self.taxes[i].total_fraction_for_item = 1.0 + slope;
                    self.taxes[i].total_per_qty = intercept;
                } else {
                    let previous = self.taxes[i - 1];
                    self.taxes[i].total_fraction_for_item = previous.total_fraction_for_item + slope;
                    self.taxes[i].total_per_qty = previous.total_per_qty + intercept;
                }
                slope_total += slope;
                intercept_total += intercept * doc.items[n].qty;
            }
            let item = &doc.items[n];
            if !self.discount_applied && item.qty != 0.0 && (slope_total != 0.0 || intercept_total != 0.0) {
                let amount = item.amount - intercept_total;
                let unrounded = amount / (1.0 + slope_total);
                self.items[n].unrounded_net_amount = Some(unrounded);
                let mut net_amount = self.s.flt(unrounded, "items", "net_amount");
                if !self.s.round_row_wise_tax && !(doc.doctype == "Quotation" && item.is_alternative) {
                    // Selisih pembulatan dibawa antar item dengan pajak yang sama.
                    let entry = net_totals.entry(format!("{map:?}")).or_insert((0.0, 0.0));
                    entry.0 += unrounded;
                    net_amount = self.s.flt(
                        self.s.flt(entry.0, "items", "net_amount") - entry.1,
                        "items",
                        "net_amount",
                    );
                    entry.1 += net_amount;
                }
                let billed = self.billed_qty(doc, item);
                let conversion = doc.conversion_rate;
                let item = &mut doc.items[n];
                item.net_amount = net_amount;
                item.net_rate = self.s.flt(net_amount / billed, "items", "net_rate");
                item.discount_percentage =
                    self.s
                        .flt(item.discount_percentage, "items", "discount_percentage");
                base!(self, item, "items", conversion, net_rate => base_net_rate, net_amount => base_net_amount);
            }
        }
    }

    /// `get_current_tax_fraction`: pajak = kemiringan * bersih + titik potong per qty.
    fn tax_fraction(&self, doc: &Document, i: usize, map: &BTreeMap<String, Option<f64>>) -> (f64, f64) {
        let tax = &doc.taxes[i];
        let (mut slope, mut intercept) = (0.0, 0.0);
        if tax.included_in_print_rate {
            let Some(rate) = self.tax_rate(tax, map) else {
                return (0.0, 0.0);
            };
            let row = tax.row_id.unwrap_or(1).saturating_sub(1);
            match tax.charge_type {
                ChargeType::OnNetTotal => slope = rate / 100.0,
                ChargeType::OnPreviousRowAmount => {
                    slope = (rate / 100.0) * self.taxes[row].fraction_for_item;
                    intercept = (rate / 100.0) * self.taxes[row].per_qty;
                }
                ChargeType::OnPreviousRowTotal => {
                    slope = (rate / 100.0) * self.taxes[row].total_fraction_for_item;
                    intercept = (rate / 100.0) * self.taxes[row].total_per_qty;
                }
                ChargeType::OnItemQuantity => intercept = rate,
                ChargeType::Actual => {}
            }
        }
        if deduct(tax) {
            slope *= -1.0;
            intercept *= -1.0;
        }
        (slope, intercept)
    }

    fn calculate_net_total(&self, doc: &mut Document) {
        let s = self.s;
        let (mut total, mut qty, mut base_total, mut net, mut base_net) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for i in counted(doc) {
            let item = &doc.items[i];
            total += item.amount;
            qty += item.qty;
            base_total += item.base_amount;
            net += item.net_amount;
            base_net += item.base_net_amount;
        }
        doc.total_qty = qty;
        doc.total = s.flt(total, "", "total");
        doc.base_total = s.flt(base_total, "", "base_total");
        doc.net_total = s.flt(net, "", "net_total");
        doc.base_net_total = s.flt(base_net, "", "base_net_total");
    }

    /// Pajak `Actual` dibagi ke item yang dikenai; sisa pembulatan ke item terakhirnya.
    fn actual_tax_distribution(&mut self, doc: &Document) {
        let counted = counted(doc);
        for i in 0..doc.taxes.len() {
            if doc.taxes[i].charge_type != ChargeType::Actual {
                continue;
            }
            let (mut net_total, mut last) = (0.0, None);
            for &n in &counted {
                if self.tax_rate(&doc.taxes[i], &self.maps[n]).is_some() {
                    net_total += doc.items[n].net_amount;
                    last = Some(n);
                }
            }
            self.taxes[i].actual_net_total = net_total;
            self.taxes[i].actual_last_idx = last.or_else(|| counted.last().copied()).unwrap_or(0);
        }
    }

    /// `get_current_tax_and_net_amount` beserta pencatatan rincian per item.
    fn current_tax(
        &mut self,
        doc: &mut Document,
        n: usize,
        i: usize,
        map: &BTreeMap<String, Option<f64>>,
    ) -> (f64, f64) {
        let tax = &doc.taxes[i];
        let item = &doc.items[n];
        let Some(rate) = self.tax_rate(tax, map) else {
            return (0.0, 0.0);
        };
        let row = tax.row_id.unwrap_or(1).saturating_sub(1);
        let (mut net, mut amount) = (0.0, 0.0);
        match tax.charge_type {
            ChargeType::Actual => {
                net = item.net_amount;
                let actual = self.s.flt(tax.tax_amount, "taxes", "tax_amount");
                let state = self.taxes[i];
                if state.actual_net_total != 0.0 {
                    amount = item.net_amount * actual / state.actual_net_total;
                } else if n == state.actual_last_idx {
                    amount = actual;
                }
            }
            ChargeType::OnNetTotal => {
                if map.contains_key(&tax.account_head) {
                    net = item.net_amount;
                }
                amount = match self.items[n].unrounded_net_amount {
                    Some(unrounded) if tax.included_in_print_rate => (rate / 100.0) * unrounded,
                    _ => (rate / 100.0) * item.net_amount,
                };
            }
            ChargeType::OnPreviousRowAmount => {
                net = self.taxes[row].amount_for_item;
                amount = (rate / 100.0) * net;
            }
            ChargeType::OnPreviousRowTotal => {
                net = self.taxes[row].total_for_item;
                amount = (rate / 100.0) * net;
            }
            ChargeType::OnItemQuantity => amount = rate * item.qty,
        }
        if !tax.dont_recompute_tax {
            self.item_wise(doc, n, i, rate, amount, net);
        }
        (net, amount)
    }

    /// Rincian per item dengan difusi galat: jumlahnya selalu sama dengan total pajak.
    fn item_wise(&mut self, doc: &mut Document, n: usize, i: usize, rate: f64, amount: f64, net: f64) {
        let s = self.s;
        let tax = &doc.taxes[i];
        let multiplier = if deduct(tax) { -1.0 } else { 1.0 };
        let conversion = doc.conversion_rate;
        let state = &mut self.taxes[i];
        state.running_tax += amount * multiplier;
        let new_tax = s.flt(
            s.flt(state.running_tax, "taxes", "tax_amount") * conversion,
            "taxes",
            "base_tax_amount",
        );
        let item_amount = s.flt(new_tax - state.running_base_tax, "taxes", "base_tax_amount");
        state.running_base_tax = new_tax;
        let taxable = if tax.charge_type != ChargeType::OnItemQuantity {
            state.running_taxable += net * multiplier;
            let new_taxable = s.flt(
                s.flt(state.running_taxable, "taxes", "net_amount") * conversion,
                "taxes",
                "base_net_amount",
            );
            let value = s.flt(
                new_taxable - state.running_base_taxable,
                "taxes",
                "base_net_amount",
            );
            state.running_base_taxable = new_taxable;
            value
        } else {
            0.0
        };
        doc.item_wise_tax_details.push(ItemWiseTax {
            item: n,
            tax: i,
            rate,
            amount: item_amount,
            taxable_amount: taxable,
        });
    }

    /// Pajak khusus penilaian tidak masuk total; `Deduct` mengurangi (pembelian).
    fn for_total(&self, doc: &Document, amount: f64, tax: &Tax) -> f64 {
        if tax.category.is_empty() {
            return amount;
        }
        let mut amount = if tax.category == "Valuation" { 0.0 } else { amount };
        if BUYING.contains(&doc.doctype.as_str()) {
            amount *= if deduct(tax) { -1.0 } else { 1.0 };
        }
        amount
    }

    fn set_cumulative_total(&self, doc: &mut Document, i: usize) {
        let amount = self.for_total(doc, doc.taxes[i].tax_amount_after_discount_amount, &doc.taxes[i]);
        let previous = if i == 0 {
            doc.net_total
        } else {
            doc.taxes[i - 1].total
        };
        doc.taxes[i].total = self.s.flt(previous + amount, "taxes", "total");
    }

    fn calculate_taxes(&mut self, doc: &mut Document) -> Result<()> {
        self.grand_total_diff = 0.0;
        if doc.taxes.is_empty() {
            return Ok(());
        }
        let mut actual_left: Vec<f64> = doc
            .taxes
            .iter()
            .map(|t| self.s.flt(t.tax_amount, "taxes", "tax_amount"))
            .collect();
        self.actual_tax_distribution(doc);
        let frozen = self.discount_applied && doc.apply_discount_on == "Grand Total";

        for n in counted(doc) {
            let map = self.maps[n].clone();
            for i in 0..doc.taxes.len() {
                let (mut net, mut amount) = self.current_tax(doc, n, i, &map);
                if self.s.round_row_wise_tax {
                    amount = self.s.flt(amount, "taxes", "tax_amount");
                    net = self.s.flt(net, "taxes", "net_amount");
                }
                let actual = doc.taxes[i].charge_type == ChargeType::Actual;
                if actual {
                    actual_left[i] -= amount;
                    if n == self.taxes[i].actual_last_idx {
                        amount += actual_left[i];
                    }
                }
                if !actual && !frozen {
                    doc.taxes[i].tax_amount += amount;
                    doc.taxes[i].net_amount += net;
                }
                self.taxes[i].amount_for_item = amount;
                doc.taxes[i].tax_amount_after_discount_amount += amount;
                let for_total = self.for_total(doc, amount, &doc.taxes[i]);
                self.taxes[i].total_for_item = if i == 0 {
                    doc.items[n].net_amount + for_total
                } else {
                    self.taxes[i - 1].total_for_item + for_total
                };
            }
        }

        if doc.apply_discount_on == "Grand Total"
            && (self.discount_applied
                || doc.discount_amount != 0.0
                || doc.additional_discount_percentage != 0.0)
        {
            for i in 0..doc.taxes.len() {
                if self.discount_applied {
                    doc.taxes[i].tax_amount_after_discount_amount = self.s.flt(
                        doc.taxes[i].tax_amount_after_discount_amount,
                        "taxes",
                        "tax_amount",
                    );
                }
                self.set_cumulative_total(doc, i);
            }
            let last = doc.taxes[doc.taxes.len() - 1].total;
            if self.discount_applied {
                self.grand_total_diff = self.s.flt(
                    self.distribute_total.unwrap_or(0.0) - doc.discount_amount - last,
                    "",
                    "grand_total",
                );
            } else {
                self.distribute_total = Some(last);
            }
        }

        let conversion = doc.conversion_rate;
        for i in 0..doc.taxes.len() {
            let round_off = self.s.round_off_accounts.contains(&doc.taxes[i].account_head);
            let s = self.s;
            let tax = &mut doc.taxes[i];
            if round_off {
                tax.tax_amount = rounded(tax.tax_amount, 0, s.rounding);
                tax.tax_amount_after_discount_amount =
                    rounded(tax.tax_amount_after_discount_amount, 0, s.rounding);
            }
            tax.tax_amount = s.flt(tax.tax_amount, "taxes", "tax_amount");
            tax.net_amount = s.flt(tax.net_amount, "taxes", "net_amount");
            tax.tax_amount_after_discount_amount =
                s.flt(tax.tax_amount_after_discount_amount, "taxes", "tax_amount");
            base!(self, tax, "taxes", conversion,
                tax_amount => base_tax_amount,
                tax_amount_after_discount_amount => base_tax_amount_after_discount_amount,
                net_amount => base_net_amount);
            if round_off {
                tax.base_tax_amount = rounded(tax.base_tax_amount, 0, s.rounding);
                tax.base_tax_amount_after_discount_amount =
                    rounded(tax.base_tax_amount_after_discount_amount, 0, s.rounding);
            }
            self.set_cumulative_total(doc, i);
            let tax = &mut doc.taxes[i];
            base!(self, tax, "taxes", conversion, total => base_total);
        }

        self.adjust_item_wise(doc)
    }

    /// Selisih pembulatan rincian per item dibebankan ke baris terakhir.
    fn adjust_item_wise(&self, doc: &mut Document) -> Result<()> {
        if doc.item_wise_tax_details.is_empty() {
            return Ok(());
        }
        let mut breakup = vec![(0.0, None); doc.taxes.len()];
        for (idx, d) in doc.item_wise_tax_details.iter().enumerate() {
            let Some(tax) = doc.taxes.get(d.tax) else { continue };
            if tax.charge_type == ChargeType::Actual && d.rate == 0.0 {
                continue;
            }
            breakup[d.tax].0 += d.amount;
            breakup[d.tax].1 = Some(idx);
        }
        let mut invalid = Vec::new();
        for (i, (total, last)) in breakup.into_iter().enumerate() {
            let Some(last) = last else { continue };
            let tax = &doc.taxes[i];
            let multiplier = if deduct(tax) { -1.0 } else { 1.0 };
            let diff = rounded(
                tax.base_tax_amount_after_discount_amount * multiplier - total,
                5,
                self.s.rounding,
            );
            let limit = if self.s.precision("taxes", "tax_amount") == 0 {
                1.0
            } else {
                0.5
            };
            if diff.abs() <= limit {
                let row = &mut doc.item_wise_tax_details[last];
                row.amount = rounded(row.amount + diff, 5, self.s.rounding);
            } else {
                invalid.push(format!("Row {} (Difference: {diff})", i + 1));
            }
        }
        if self.s.ignore_validate || invalid.is_empty() {
            return Ok(());
        }
        Err(validation(format!(
            "Item Wise Tax Details do not match with Taxes and Charges at the following rows:<br>{}",
            invalid.join("<br>")
        )))
    }

    fn adjust_grand_total_for_inclusive_tax(&mut self, doc: &Document) {
        if self.discount_applied && doc.apply_discount_on == "Net Total" {
            return;
        }
        if !doc.taxes.iter().any(|t| t.included_in_print_rate) {
            return;
        }
        let Some(last) = doc.taxes.last() else { return };
        let exclusive = py_sum(
            doc.taxes
                .iter()
                .filter(|t| !t.included_in_print_rate)
                .map(|t| self.for_total(doc, t.tax_amount_after_discount_amount, t)),
        );
        let mut diff = doc.total + exclusive - self.s.flt(last.total, "taxes", "total");
        if self.discount_applied && doc.discount_amount != 0.0 {
            diff -= doc.discount_amount;
        }
        let diff = self.s.flt(diff, "", "rounding_adjustment");
        let limit = 5.0 / 10f64.powi(i32::try_from(self.s.precision("taxes", "tax_amount")).unwrap_or(2));
        self.grand_total_diff = if diff != 0.0 && diff.abs() <= limit {
            diff
        } else {
            0.0
        };
        if !self.discount_applied {
            if let Some(total) = self.distribute_total.as_mut() {
                *total += self.grand_total_diff;
            }
        }
    }

    fn calculate_totals(&self, doc: &mut Document) {
        let s = self.s;
        let diff = self.grand_total_diff;
        let conversion = doc.conversion_rate;
        doc.grand_total = match doc.taxes.last() {
            Some(last) => last.total + diff,
            None => doc.net_total,
        };
        doc.total_taxes_and_charges = if doc.taxes.is_empty() {
            0.0
        } else {
            s.flt(
                doc.grand_total - doc.net_total - diff,
                "",
                "total_taxes_and_charges",
            )
        };
        base!(self, doc, "", conversion, total_taxes_and_charges => base_total_taxes_and_charges);

        if SELLING.contains(&doc.doctype.as_str()) {
            doc.base_grand_total = if doc.total_taxes_and_charges != 0.0 {
                s.flt(doc.grand_total * conversion, "", "base_grand_total")
            } else {
                doc.base_net_total
            };
        } else {
            let (mut added, mut deducted) = (0.0, 0.0);
            for tax in &doc.taxes {
                if matches!(tax.category.as_str(), "Valuation and Total" | "Total") {
                    if tax.add_deduct_tax == "Add" {
                        added += tax.tax_amount_after_discount_amount;
                    } else {
                        deducted += tax.tax_amount_after_discount_amount;
                    }
                }
            }
            doc.taxes_and_charges_added = s.flt(added, "", "taxes_and_charges_added");
            doc.taxes_and_charges_deducted = s.flt(deducted, "", "taxes_and_charges_deducted");
            doc.base_grand_total =
                if doc.taxes_and_charges_added != 0.0 || doc.taxes_and_charges_deducted != 0.0 {
                    doc.grand_total * conversion
                } else {
                    doc.base_net_total
                };
            base!(self, doc, "", conversion,
                taxes_and_charges_added => base_taxes_and_charges_added,
                taxes_and_charges_deducted => base_taxes_and_charges_deducted);
        }
        doc.grand_total = s.flt(doc.grand_total, "", "grand_total");
        doc.base_grand_total = s.flt(doc.base_grand_total, "", "base_grand_total");
        self.set_rounded_total(doc);
    }

    /// `round_based_on_smallest_currency_fraction`.
    fn smallest_fraction(&self, value: f64) -> f64 {
        let s = self.s;
        let precision = s.precision("", "rounded_total");
        let smallest = s.smallest_currency_fraction_value;
        let value = if smallest != 0.0 {
            let rest = remainder(value, smallest, precision, s.rounding);
            if rest > smallest / 2.0 {
                value + (smallest - rest)
            } else {
                value - rest
            }
        } else {
            rounded(value, 0, s.rounding)
        };
        rounded(value, precision, s.rounding)
    }

    fn set_rounded_total(&self, doc: &mut Document) {
        if doc.is_consolidated && doc.rounding_adjustment != 0.0 {
            return;
        }
        let s = self.s;
        if doc.disable_rounded_total {
            doc.rounded_total = 0.0;
            doc.rounding_adjustment = 0.0;
        } else {
            doc.rounded_total = self.smallest_fraction(doc.grand_total);
            doc.rounding_adjustment = s.flt(doc.rounded_total - doc.grand_total, "", "rounding_adjustment");
        }
        let conversion = doc.conversion_rate;
        base!(self, doc, "", conversion,
            rounding_adjustment => base_rounding_adjustment, rounded_total => base_rounded_total);
        if doc.rounding_adjustment != 0.0 {
            doc.base_rounding_adjustment = s.flt(
                doc.base_rounded_total - doc.base_grand_total,
                "",
                "base_rounding_adjustment",
            );
        } else if doc.rounded_total != 0.0 {
            doc.base_rounded_total = s.flt(
                doc.base_grand_total + doc.base_rounding_adjustment,
                "",
                "base_rounded_total",
            );
        }
    }

    /// `_calculate`.
    fn run(&mut self, doc: &mut Document) -> Result<()> {
        let s = self.s;
        if doc.currency.is_empty() || doc.currency == s.company_currency {
            doc.currency = s.company_currency.clone();
            doc.conversion_rate = 1.0;
        } else if doc.conversion_rate == 0.0 {
            return Err(validation(format!(
                "Exchange Rate is mandatory. Maybe Currency Exchange record is not created for {} to {}.",
                doc.currency, s.company_currency
            )));
        }
        self.calculate_item_values(doc);
        self.update_tax_maps(doc);
        self.initialize_taxes(doc)?;
        self.determine_exclusive_rate(doc);
        self.calculate_net_total(doc);
        self.calculate_taxes(doc)?;
        self.adjust_grand_total_for_inclusive_tax(doc);
        self.calculate_totals(doc);
        doc.total_net_weight = counted(doc)
            .into_iter()
            .map(|i| doc.items[i].total_weight)
            .fold(0.0, |a, b| a + b);
        Ok(())
    }

    fn set_discount_amount(&self, doc: &mut Document) -> Result<()> {
        if doc.additional_discount_percentage != 0.0 {
            let base = match doc.apply_discount_on.as_str() {
                "Grand Total" => doc.grand_total,
                "Net Total" => doc.net_total,
                _ => 0.0,
            };
            doc.discount_amount = self.s.flt(
                base * doc.additional_discount_percentage / 100.0,
                "",
                "discount_amount",
            );
        }
        let mut discount = doc.discount_amount;
        let total = doc.grand_total;
        if doc.is_return && !doc.return_against.is_empty() {
            discount += self.s.previous_return_discount.abs();
        }
        if self.s.saving && ((total >= 0.0 && discount > total) || (total < 0.0 && discount < total)) {
            return Err(validation(format!(
                "Additional Discount Amount ({}) cannot exceed the total before such discount ({total})",
                doc.discount_amount
            )));
        }
        Ok(())
    }

    fn total_for_discount(&self, doc: &Document) -> f64 {
        if doc.apply_discount_on == "Net Total" || doc.taxes.is_empty() {
            return doc.net_total;
        }
        let mut total_actual = 0.0;
        let mut actual: Vec<(f64, f64)> = Vec::with_capacity(doc.taxes.len());
        for tax in &doc.taxes {
            let mut amount = match tax.charge_type {
                ChargeType::Actual | ChargeType::OnItemQuantity => tax.tax_amount,
                ChargeType::OnPreviousRowAmount | ChargeType::OnPreviousRowTotal => {
                    let row = tax.row_id.and_then(|r| actual.get(r.wrapping_sub(1)));
                    match row {
                        Some(&(amount, cumulative)) => {
                            let base = if tax.charge_type == ChargeType::OnPreviousRowAmount {
                                amount
                            } else {
                                cumulative
                            };
                            base * tax.rate / 100.0
                        }
                        None => 0.0,
                    }
                }
                ChargeType::OnNetTotal => 0.0,
            };
            if deduct(tax) {
                amount *= -1.0;
            }
            if tax.category != "Valuation" {
                total_actual += amount;
            }
            actual.push((amount, total_actual));
        }
        self.distribute_total.unwrap_or(doc.grand_total) - total_actual
    }

    fn apply_discount_amount(&mut self, doc: &mut Document) -> Result<()> {
        for i in counted(doc) {
            doc.items[i].distributed_discount_amount = 0.0;
        }
        if doc.discount_amount == 0.0 {
            doc.base_discount_amount = 0.0;
            return Ok(());
        }
        if doc.apply_discount_on.is_empty() {
            return Err(validation("Please select Apply Discount On"));
        }
        let s = self.s;
        doc.base_discount_amount = s.flt(
            doc.discount_amount * doc.conversion_rate,
            "",
            "base_discount_amount",
        );
        if doc.apply_discount_on == "Grand Total" && doc.is_cash_or_non_trade_discount {
            self.discount_applied = true;
            return Ok(());
        }
        let total = self.total_for_discount(doc);
        let use_unrounded = doc.apply_discount_on == "Grand Total"
            && !s.round_row_wise_tax
            && doc.taxes.iter().any(|t| t.included_in_print_rate);
        if total == 0.0 {
            return Ok(());
        }
        let mut net_totals: BTreeMap<String, (f64, f64)> = BTreeMap::new();
        for n in counted(doc) {
            let key = if use_unrounded {
                format!("{:?}", self.maps[n])
            } else {
                String::new()
            };
            let item = &doc.items[n];
            let net = match self.items[n].unrounded_net_amount {
                Some(unrounded) if use_unrounded => unrounded,
                _ => item.net_amount,
            };
            let adjusted = net - doc.discount_amount * net / total;
            self.items[n].unrounded_net_amount = use_unrounded.then_some(adjusted);
            let entry = net_totals.entry(key).or_insert((0.0, 0.0));
            entry.0 += adjusted;
            let distributed = item.net_amount - s.flt(adjusted, "items", "net_amount");
            let mut net_amount = s.flt(adjusted, "items", "net_amount");
            let mut share = s.flt(distributed, "items", "distributed_discount_amount");
            entry.1 += net_amount;
            let difference = s.flt(entry.0 - entry.1, "", "net_total");
            if difference != 0.0 {
                net_amount = s.flt(net_amount + difference, "items", "net_amount");
                share = s.flt(distributed - difference, "items", "distributed_discount_amount");
                entry.1 += difference;
            }
            let billed = self.billed_qty(doc, &doc.items[n]);
            let conversion = doc.conversion_rate;
            let item = &mut doc.items[n];
            item.net_amount = net_amount;
            item.distributed_discount_amount = share;
            item.net_rate = if billed != 0.0 {
                s.flt(net_amount / billed, "items", "net_rate")
            } else {
                0.0
            };
            base!(self, item, "items", conversion, net_rate => base_net_rate, net_amount => base_net_amount);
        }
        self.discount_applied = true;
        self.run(doc)
    }

    fn calculate_total_advance(&self, doc: &mut Document) -> Result<()> {
        let s = self.s;
        let allocated = py_sum(
            doc.advances
                .iter()
                .map(|a| s.flt(*a, "advances", "allocated_amount")),
        );
        doc.total_advance = s.flt(allocated, "", "total_advance");
        if doc.write_off_outstanding_amount_automatically {
            doc.write_off_amount = 0.0;
        }
        let grand = if doc.rounded_total != 0.0 {
            doc.rounded_total
        } else {
            doc.grand_total
        };
        let invoice_total = if doc.party_account_currency == doc.currency {
            s.flt(grand - doc.write_off_amount, "", "grand_total")
        } else {
            let base_write_off = s.flt(
                doc.write_off_amount * doc.conversion_rate,
                "",
                "base_write_off_amount",
            );
            s.flt(grand * doc.conversion_rate, "", "base_grand_total") - base_write_off
        };
        if invoice_total >= 0.0 && doc.total_advance > invoice_total {
            return Err(validation(format!(
                "Advance amount cannot be greater than {} {invoice_total}",
                doc.party_account_currency
            )));
        }
        self.calculate_outstanding(doc);
        if doc.write_off_outstanding_amount_automatically {
            doc.write_off_amount = s.flt(doc.outstanding_amount, "", "write_off_amount");
            doc.base_write_off_amount = s.flt(
                doc.write_off_amount * doc.conversion_rate,
                "",
                "base_write_off_amount",
            );
            self.calculate_outstanding(doc);
        }
        Ok(())
    }

    fn calculate_paid_amount(&self, doc: &mut Document) {
        let s = self.s;
        let (mut paid, mut base_paid) = (0.0, 0.0);
        if doc.is_pos {
            for payment in &mut doc.payments {
                payment.base_amount = payment.amount * doc.conversion_rate;
                paid += payment.amount;
                base_paid += payment.base_amount;
            }
        } else if !doc.is_return {
            doc.payments.clear();
        }
        if doc.redeem_loyalty_points && doc.loyalty_amount != 0.0 {
            base_paid += doc.loyalty_amount;
            paid += doc.loyalty_amount / doc.conversion_rate;
        }
        doc.paid_amount = s.flt(paid, "", "paid_amount");
        doc.base_paid_amount = s.flt(base_paid, "", "base_paid_amount");
    }

    fn calculate_change_amount(&self, doc: &mut Document) {
        let s = self.s;
        doc.change_amount = 0.0;
        doc.base_change_amount = 0.0;
        let pick = |a: f64, b: f64| if a != 0.0 { a } else { b };
        let grand = pick(doc.rounded_total, doc.grand_total);
        let base_grand = pick(doc.base_rounded_total, doc.base_grand_total);
        doc.change_adjustment = s.flt(doc.change_adjustment, "", "change_adjustment");
        doc.base_change_adjustment = s.flt(
            doc.change_adjustment * doc.conversion_rate,
            "",
            "base_change_adjustment",
        );
        if doc.paid_amount > grand && !doc.is_return && doc.payments.iter().any(|p| p.kind == "Cash") {
            doc.change_amount = s.flt(
                doc.paid_amount - grand - doc.change_adjustment,
                "",
                "change_amount",
            );
            doc.base_change_amount = s.flt(
                doc.base_paid_amount - base_grand - doc.base_change_adjustment,
                "",
                "base_change_amount",
            );
        }
    }

    fn calculate_outstanding(&self, doc: &mut Document) {
        let s = self.s;
        let sales = doc.doctype == "Sales Invoice";
        if sales {
            self.calculate_paid_amount(doc);
        }
        if (doc.is_return
            && !doc.return_against.is_empty()
            && !doc.update_outstanding_for_self
            && !doc.is_pos)
            || doc.is_internal_transfer
        {
            doc.outstanding_amount = 0.0;
            return;
        }
        doc.grand_total = s.flt(doc.grand_total, "", "grand_total");
        doc.total_advance = s.flt(doc.total_advance, "", "total_advance");
        doc.write_off_amount = s.flt(doc.write_off_amount, "", "write_off_amount");
        let conversion = doc.conversion_rate;
        base!(self, doc, "", conversion, write_off_amount => base_write_off_amount);

        let pick = |a: f64, b: f64| if a != 0.0 { a } else { b };
        let grand = pick(doc.rounded_total, doc.grand_total);
        let base_grand = pick(doc.base_rounded_total, doc.base_grand_total);
        let party = doc.party_account_currency == doc.currency;
        let to_pay = if party {
            s.flt(
                grand - doc.total_advance - doc.write_off_amount,
                "",
                "grand_total",
            )
        } else {
            s.flt(
                s.flt(base_grand, "", "base_grand_total") - doc.total_advance - doc.base_write_off_amount,
                "",
                "base_grand_total",
            )
        };
        doc.paid_amount = s.flt(doc.paid_amount, "", "paid_amount");
        let (mut change, mut adjustment) = (0.0, 0.0);
        if sales && !doc.is_return {
            self.calculate_change_amount(doc);
            change = if party {
                doc.change_amount
            } else {
                doc.base_change_amount
            };
            adjustment = if party {
                doc.change_adjustment
            } else {
                doc.base_change_adjustment
            };
        }
        let paid = if party {
            doc.paid_amount
        } else {
            doc.base_paid_amount
        };
        doc.outstanding_amount = s.flt(to_pay - paid + change + adjustment, "", "outstanding_amount");
    }
}

/// `calculate_taxes_and_totals(doc)`: mengisi semua nilai turunan `doc`.
pub fn calculate(doc: &mut Document, settings: &Settings) -> Result<()> {
    if doc.items.is_empty() {
        return Ok(());
    }
    let mut calc = Calculator {
        s: settings,
        discount_applied: false,
        grand_total_diff: 0.0,
        distribute_total: None,
        taxes: vec![TaxState::default(); doc.taxes.len()],
        items: vec![ItemState::default(); doc.items.len()],
        maps: Vec::new(),
    };
    calc.run(doc)?;
    calc.set_discount_amount(doc)?;
    calc.apply_discount_amount(doc)?;
    if doc.apply_discount_on == "Grand Total" && doc.is_cash_or_non_trade_discount {
        doc.grand_total -= doc.discount_amount;
        doc.base_grand_total -= doc.base_discount_amount;
        doc.rounding_adjustment = 0.0;
        doc.base_rounding_adjustment = 0.0;
        calc.set_rounded_total(doc);
    }
    if matches!(doc.doctype.as_str(), "Sales Invoice" | "Purchase Invoice") {
        calc.calculate_total_advance(doc)?;
    }
    Ok(())
}
