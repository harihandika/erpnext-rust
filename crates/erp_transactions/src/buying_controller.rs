//! Bagian dasar `BuyingController` (`erpnext/controllers/buying_controller.py`): valuasi item penerimaan
//! (`update_valuation_rate`), yaitu pajak/biaya berkategori Valuation dibagikan ke baris item stok dan aset, lalu
//! `valuation_rate` per satuan stok. Juga aturan nilai barang ditolak dari Buying Settings.
//!
//! Dokumen dalam bentuk JSON ([`crate::value`]); baris item diberi `item_tax_amount` dan `valuation_rate`, dan field
//! angka baris dibulatkan seperti `round_floats_in` (metadata `<doctype> Item`).
//!
//! Belum: transfer internal (`sales_incoming_rate`, `get_transit_amount`), retur barang ditolak
//! (`get_uncharged_receipt_rows`), rincian pajak per item hasil hitung yang belum disimpan (`_item_wise_tax_details`),
//! dan bagian `BuyingController` lain (serial/batch, aset, alamat, stok ledger, subkontrak).

use std::collections::BTreeMap;

use frappe_core::float::py_sum;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::{Ctx, Result};

use crate::get_item_details::{NOT_APPLICABLE_TAX, get_conversion_factor};
use crate::value::{
    flag, float, record, round, round_floats_in, rows, rows_mut, set, setting_flag, text, throw, to_float,
    truthy,
};

/// `PREVIOUS_ROW_CHARGE_TYPES`.
pub const PREVIOUS_ROW_CHARGE_TYPES: [&str; 2] = ["On Previous Row Amount", "On Previous Row Total"];

const SETTINGS: &str = "Buying Settings";

fn is_valuation(tax: &Value) -> bool {
    matches!(text(tax, "category"), "Valuation" | "Valuation and Total")
}

fn multiplier(tax: &Value) -> f64 {
    if text(tax, "add_deduct_tax") == "Deduct" {
        -1.0
    } else {
        1.0
    }
}

fn idx(row: &Value) -> i64 {
    crate::value::int(row, "idx")
}

/// Presisi field baris `<doctype> Item` (presisi float sistem bila tidak dikenal).
fn row_precision(ctx: &Ctx<'_>, child: &str, field: &str) -> u32 {
    if ctx.registry.has(child) {
        if let Some(df) = ctx.doctype(child).ok().and_then(|m| m.field(field)) {
            return ctx.numbers.precision(df);
        }
    }
    ctx.numbers.float_precision.filter(|p| *p > 0).unwrap_or(3)
}

/// `is_valued_by_item_wise_tax`: biaya valuasi yang bagian per itemnya berasal dari perhitungan pajak.
pub fn is_valued_by_item_wise_tax(tax: &Value) -> bool {
    let charge_type = text(tax, "charge_type");
    charge_type == "On Item Quantity"
        || (PREVIOUS_ROW_CHARGE_TYPES.contains(&charge_type)
            && flag(tax, "allocate_by_item_wise_tax")
            && float(tax, "base_tax_amount_after_discount_amount") != 0.0)
}

/// `get_stock_qty(row, qty)`: qty dalam satuan stok, dibulatkan seperti posting stock ledger.
pub fn get_stock_qty(ctx: &Ctx<'_>, child: &str, row: &Value, qty: f64) -> f64 {
    round(
        ctx,
        qty * float(row, "conversion_factor"),
        row_precision(ctx, child, "stock_qty"),
    )
}

/// `is_rejected_material_valued(voucher_type, voucher_detail_no)`: barang ditolak bernilai stok.
pub fn is_rejected_material_valued(ctx: &mut Ctx<'_>, doctype: &str, detail: Option<&str>) -> Result<bool> {
    if doctype == "Subcontracting Receipt" {
        return Ok(false);
    }
    if let Some(detail) = detail.filter(|d| !d.is_empty()) {
        if matches!(doctype, "Purchase Receipt" | "Purchase Invoice") {
            let from = record(ctx, &format!("{doctype} Item"), detail)?
                .and_then(|r| set(&r, "from_warehouse").map(str::to_string));
            if from.is_some() {
                return Ok(true);
            }
        }
    }
    if !setting_flag(ctx, SETTINGS, "set_valuation_rate_for_rejected_materials")? {
        return Ok(false);
    }
    Ok(doctype != "Purchase Invoice"
        || setting_flag(ctx, SETTINGS, "bill_for_rejected_quantity_in_purchase_invoice")?)
}

/// `bills_rejected_quantity(doc)`: faktur pembelian yang memindahkan stok menagih qty diterima.
pub fn bills_rejected_quantity(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<bool> {
    if doctype != "Purchase Invoice" || !flag(doc, "update_stock") {
        return Ok(false);
    }
    if flag(doc, "is_internal_supplier") && text(doc, "represents_company") == text(doc, "company") {
        return Ok(false);
    }
    is_rejected_material_valued(ctx, doctype, None)
}

/// `is_internal_transfer` sisi pembelian: supplier internal yang mewakili company dokumen.
fn is_internal_transfer(doc: &Value) -> bool {
    flag(doc, "is_internal_supplier") && set(doc, "represents_company") == set(doc, "company")
}

/// Kode item stok (`get_stock_items`) dan aset (`get_asset_items` pembelian).
fn stock_and_asset_items(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<Vec<String>> {
    let mut codes: Vec<String> = Vec::new();
    for row in rows(doc, "items") {
        let code = text(row, "item_code");
        if !code.is_empty()
            && !codes.iter().any(|c| c == code)
            && record(ctx, "Item", code)?.is_some_and(|i| flag(&i, "is_stock_item"))
        {
            codes.push(code.to_string());
        }
    }
    if matches!(
        doctype,
        "Purchase Order" | "Purchase Invoice" | "Purchase Receipt"
    ) {
        codes.extend(
            rows(doc, "items")
                .iter()
                .filter(|r| flag(r, "is_fixed_asset"))
                .map(|r| text(r, "item_code").to_string()),
        );
    }
    Ok(codes)
}

/// `get_tax_details`: akun pajak On Net Total (dengan tandanya), total valuasi On Net Total, total biaya lain, dan
/// total biaya yang seluruhnya dibebankan ke item stok.
fn tax_details(doc: &Value) -> (Vec<(String, f64)>, f64, f64, f64) {
    let mut accounts = Vec::new();
    let (mut valuation, mut actual, mut actual_on_stock) = (0.0, 0.0, 0.0);
    for tax in rows(doc, "taxes").iter().filter(|t| is_valuation(t)) {
        let sign = multiplier(tax);
        let amount = float(tax, "base_tax_amount_after_discount_amount") * sign;
        match text(tax, "charge_type") {
            "On Net Total" => {
                valuation += amount;
                accounts.push((text(tax, "account_head").to_string(), sign));
            }
            "Actual" if flag(tax, "allocate_full_amount_to_stock_items") => actual_on_stock += amount,
            _ if !is_valued_by_item_wise_tax(tax) => actual += amount,
            _ => {}
        }
    }
    (accounts, valuation, actual, actual_on_stock)
}

/// `get_item_tax_amount`: pajak On Net Total baris dari `item_tax_rate`.
fn item_tax_amount(item: &Value, accounts: &[(String, f64)]) -> f64 {
    let rates = text(item, "item_tax_rate");
    if rates.is_empty() {
        return 0.0;
    }
    let Ok(Value::Object(rates)) = serde_json::from_str::<Value>(rates) else {
        return 0.0;
    };
    let mut total = 0.0;
    for (account, sign) in accounts {
        let rate = rates.get(account).cloned().unwrap_or(Value::from(0));
        if rate.as_str() == Some(NOT_APPLICABLE_TAX) {
            continue;
        }
        total += float(item, "base_net_amount") * to_float(&rate) / 100.0 * sign;
    }
    total
}

/// `get_item_wise_tax_amounts(tax)` dari tabel `item_wise_tax_details` tersimpan: bagian biaya per `idx` baris.
fn item_wise_tax_amounts(doc: &Value, tax: &Value) -> Vec<(i64, f64)> {
    let tax_name = text(tax, "name");
    let mut out: Vec<(i64, f64)> = Vec::new();
    for row in rows(doc, "item_wise_tax_details")
        .iter()
        .filter(|r| text(r, "tax_row") == tax_name)
    {
        let item = text(row, "item_row");
        let Some(item_idx) = rows(doc, "items")
            .iter()
            .rev()
            .find(|i| text(i, "name") == item)
            .map(idx)
        else {
            continue;
        };
        let amount = float(row, "amount");
        match out.iter_mut().find(|(i, _)| *i == item_idx) {
            Some(entry) => entry.1 = amount,
            None => out.push((item_idx, amount)),
        }
    }
    out
}

/// `get_chargeable_qty`: qty dasar pembagian bila tidak ada baris bernilai bersih.
fn chargeable_qty(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    items: &[&Value],
) -> Result<BTreeMap<i64, f64>> {
    let mut qty: BTreeMap<i64, f64> = items.iter().map(|d| (idx(d), float(d, "qty"))).collect();
    if doctype != "Purchase Receipt" || is_internal_transfer(doc) {
        return Ok(qty);
    }
    if !setting_flag(ctx, SETTINGS, "set_valuation_rate_for_rejected_materials")? {
        return Ok(qty);
    }
    for d in items.iter().filter(|d| float(d, "qty") == 0.0) {
        qty.insert(idx(d), float(d, "rejected_qty"));
    }
    Ok(qty)
}

/// `_spread_charge_over_items`: bagian proporsional `total` per baris menurut nilai bersih (atau qty); sisa
/// pembulatan ke baris terakhir yang mendapat bagian.
fn spread_charge(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    charges: &mut BTreeMap<i64, f64>,
    total: f64,
    items: &[&Value],
) -> Result<()> {
    if total == 0.0 || items.is_empty() {
        return Ok(());
    }
    // urutan nilai dict Python = urutan pertama kali kunci muncul
    let mut order: Vec<i64> = Vec::new();
    for d in items {
        if !order.contains(&idx(d)) {
            order.push(idx(d));
        }
    }
    let mut basis: BTreeMap<i64, f64> = items
        .iter()
        .map(|d| (idx(d), float(d, "base_net_amount")))
        .collect();
    if py_sum(order.iter().map(|i| basis[i])) == 0.0 {
        basis = chargeable_qty(ctx, doctype, doc, items)?;
    }
    let total_basis = py_sum(order.iter().map(|i| basis[i]));
    if total_basis == 0.0 {
        return Ok(());
    }
    let precision = row_precision(ctx, &format!("{doctype} Item"), "item_tax_amount");
    let with_share: Vec<i64> = items.iter().map(|d| idx(d)).filter(|i| basis[i] != 0.0).collect();
    let Some((last, rest)) = with_share.split_last() else {
        return Ok(());
    };
    let mut remaining = total;
    for i in rest {
        let charge = round(ctx, basis[i] / total_basis * total, precision);
        *charges.entry(*i).or_insert(0.0) += charge;
        remaining -= charge;
    }
    *charges.entry(*last).or_insert(0.0) += round(ctx, remaining, precision);
    Ok(())
}

/// `distribute_actual_tax_amount`: biaya valuasi selain On Net Total per `idx` baris.
fn distribute_actual_tax_amount(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    stock_items: &[String],
    on_all: f64,
    on_stock: f64,
) -> Result<BTreeMap<i64, f64>> {
    let all: Vec<&Value> = rows(doc, "items")
        .iter()
        .filter(|d| set(d, "item_code").is_some())
        .collect();
    let stock: Vec<&Value> = all
        .iter()
        .copied()
        .filter(|d| stock_items.iter().any(|c| c == text(d, "item_code")))
        .collect();
    let mut charges = BTreeMap::new();
    spread_charge(ctx, doctype, doc, &mut charges, on_all, &all)?;
    spread_charge(ctx, doctype, doc, &mut charges, on_stock, &stock)?;
    for tax in rows(doc, "taxes") {
        if is_valuation(tax) && is_valued_by_item_wise_tax(tax) {
            for (i, amount) in item_wise_tax_amounts(doc, tax) {
                *charges.entry(i).or_insert(0.0) += amount;
            }
        }
    }
    Ok(charges)
}

/// `update_valuation_rate`: `item_tax_amount` dan `valuation_rate` baris item stok/aset.
pub fn update_valuation_rate(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value) -> Result<()> {
    let child = format!("{doctype} Item");
    let stock_items = stock_and_asset_items(ctx, doctype, doc)?;
    let (accounts, mut total_valuation, on_all, on_stock) = tax_details(doc);
    let actual_charges = distribute_actual_tax_amount(ctx, doctype, doc, &stock_items, on_all, on_stock)?;
    let last_idx = rows(doc, "items").iter().map(idx).max().unwrap_or(1);
    let rejected_valued = setting_flag(ctx, SETTINGS, "set_valuation_rate_for_rejected_materials")?;
    let bills_rejected = bills_rejected_quantity(ctx, doctype, doc)?;
    let tax_precision = row_precision(ctx, &child, "item_tax_amount");

    let count = rows(doc, "items").len();
    for i in 0..count {
        let Some(mut item) = rows(doc, "items").get(i).cloned() else {
            continue;
        };
        let code = text(&item, "item_code").to_string();
        if code.is_empty() || !(truthy(item.get("qty")) || truthy(item.get("rejected_qty"))) {
            set_field(&mut item, "valuation_rate", 0.0);
            store_row(doc, i, item);
            continue;
        }
        let tax_amount = if i64::try_from(i).ok() == Some(last_idx - 1) {
            total_valuation
        } else {
            let amount = item_tax_amount(&item, &accounts);
            total_valuation -= amount;
            amount
        };
        if !stock_items.contains(&code) {
            set_field(&mut item, "valuation_rate", 0.0);
            store_row(doc, i, item);
            continue;
        }
        let charge = actual_charges.get(&idx(&item)).copied().unwrap_or(0.0);
        set_field(
            &mut item,
            "item_tax_amount",
            round(ctx, tax_amount + charge, tax_precision),
        );
        round_floats_in(ctx, &child, &mut item, &["conversion_factor"]);
        if float(&item, "conversion_factor") == 0.0 {
            let factor = get_conversion_factor(ctx, &code, text(&item, "uom"), false)?;
            set_field(&mut item, "conversion_factor", factor);
        }
        let mut net_rate = float(&item, "base_net_amount");
        let rejected = float(&item, "rejected_qty");
        if net_rate == 0.0 && rejected != 0.0 && rejected_valued {
            net_rate = rejected * float(&item, "base_net_rate");
        }
        let valued_qty = if rejected == 0.0 || !bills_rejected {
            get_stock_qty(ctx, &child, &item, float(&item, "qty"))
        } else {
            get_stock_qty(ctx, &child, &item, float(&item, "qty"))
                + get_stock_qty(ctx, &child, &item, rejected)
        };
        let stock_qty = [
            valued_qty,
            get_stock_qty(ctx, &child, &item, rejected),
            float(&item, "qty") * float(&item, "conversion_factor"),
        ]
        .into_iter()
        .find(|q| *q != 0.0);
        let Some(stock_qty) = stock_qty else {
            return throw("float division by zero");
        };
        let value = net_rate
            + float(&item, "item_tax_amount")
            + float(&item, "landed_cost_voucher_amount")
            + float(&item, "amount_difference_with_purchase_invoice");
        set_field(&mut item, "valuation_rate", value / stock_qty);
        store_row(doc, i, item);
    }
    Ok(())
}

fn set_field(row: &mut Value, field: &str, value: f64) {
    if let Some(map) = row.as_object_mut() {
        map.insert(field.to_string(), Value::from(value));
    }
}

fn store_row(doc: &mut Value, i: usize, row: Value) {
    if let Some(slot) = rows_mut(doc, "items").and_then(|r| r.get_mut(i)) {
        *slot = row;
    }
}
