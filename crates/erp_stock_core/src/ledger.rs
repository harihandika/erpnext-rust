//! Posting Stock Ledger (STK-04-001, sebagian). Port `erpnext/stock/stock_ledger.py`.
//!
//! [`make_sl_entries`] menulis `Stock Ledger Entry` satu voucher lalu menghitung ulang saldo setiap (item, gudang)
//! yang terkena, mulai dari waktu posting paling awal, sampai entri terakhir. Hasil akhirnya sama dengan Python
//! (posting sekarang lalu repost entri sesudahnya), tetapi dikerjakan langsung dalam satu transaksi.
//!
//! Transfer antar gudang (baris voucher yang punya entri keluar dan masuk): bila nilai keluar berubah, rate entri
//! masuk mengikuti dan gudang tujuan dihitung ulang, berantai.
//!
//! Item serial/batch memakai Serial and Batch Bundle di `serial_and_batch_bundle` entri ([`crate::bundle`]).
//!
//! Belum: ledger lama `batch_no`/`serial_no` tanpa bundle, Stock Reconciliation serial/batch, Standard Cost, inventory dimension, stok cadangan, rate barang jadi yang bergantung pada
//! bahan baku (Manufacture/Repack), Repost Item Valuation, GL perpetual inventory, dan entri penyesuaian.

use std::collections::HashMap;

use frappe_core::document;
use frappe_core::meta::chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::ToPrimitive;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::num::{cint, flt};
use frappe_core::query::{Condition, Kind, Op, Order, RowLock, StoreQuery};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, single};

use crate::balance::{Balance, Movement, Rules, ValuationMethod, apply, apply_amount};
use crate::bundle::{self, Running};
use crate::closing;
use crate::valuation::{Method, Valuation};
use crate::{Bin, StockLedgerEntry, StockSettings, Warehouse};

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn flag(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(|v| cint(v, 0) != 0)
}

fn number(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(Decimal::ZERO, flt).to_f64().unwrap_or(0.0)
}

fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

fn json(value: f64) -> Value {
    serde_json::Number::from_f64(value).map_or(Value::from(0), Value::Number)
}

fn item_row(ctx: &mut Ctx<'_>, item_code: &str) -> Result<Row> {
    store::get(ctx.store, "Item", item_code)?.ok_or_else(|| Error::not_found("Item", item_code))
}

fn stock_setting(ctx: &mut Ctx<'_>, field: &str) -> Result<Value> {
    single::get_value(ctx, StockSettings::DOCTYPE, field)
}

/// `get_valuation_method`.
pub fn valuation_method(ctx: &mut Ctx<'_>, item_code: &str, company: &str) -> Result<ValuationMethod> {
    let mut method = text(&item_row(ctx, item_code)?, "valuation_method").to_string();
    if method.is_empty() {
        method = if company.is_empty() {
            stock_setting(ctx, "valuation_method")?
                .as_str()
                .unwrap_or("")
                .to_string()
        } else {
            store::get(ctx.store, "Company", company)?
                .map_or_else(String::new, |c| text(&c, "valuation_method").to_string())
        };
    }
    match method.as_str() {
        "" | "FIFO" => Ok(ValuationMethod::Fifo),
        "LIFO" => Ok(ValuationMethod::Lifo),
        "Moving Average" => Ok(ValuationMethod::MovingAverage),
        "Standard Cost" => Ok(ValuationMethod::StandardCost),
        other => Err(Error::validation(format!(
            "Valuation method {other} is not supported yet"
        ))),
    }
}

fn rules(ctx: &mut Ctx<'_>, item_code: &str, company: &str, allow_negative_stock: bool) -> Result<Rules> {
    let item = item_row(ctx, item_code)?;
    let allow = allow_negative_stock
        || flag(&item, "allow_negative_stock")
        || cint(&stock_setting(ctx, "allow_negative_stock")?, 0) != 0;
    let float_precision = ctx.numbers.float_precision.unwrap_or(0);
    Ok(Rules {
        method: valuation_method(ctx, item_code, company)?,
        float_precision: if float_precision == 0 { 2 } else { float_precision },
        currency_precision: ctx
            .numbers
            .currency_precision
            .unwrap_or(ctx.numbers.number_format_precision),
        rounding: ctx.numbers.rounding,
        allow_negative_stock: allow,
    })
}

/// Kondisi query ledger. Dibuat langsung, bukan lewat `query::condition`: di sana `<=` dan `<` pada Datetime memakai
/// `coalesce`, sehingga batas waktu tidak bisa memakai index (item, gudang, waktu posting, waktu dibuat).
fn condition(column: &str, kind: Kind, op: Op, value: impl Into<Value>) -> Condition {
    Condition {
        column: column.into(),
        kind,
        op,
        values: vec![value.into()],
        fallback: None,
    }
}

/// Batas `posting_datetime`.
fn posted(op: Op, at: &str) -> Condition {
    condition("posting_datetime", Kind::Datetime, op, at)
}

/// Entri aktif satu (item, gudang) yang juga memenuhi `extra`, urut waktu posting lalu waktu dibuat (`name`
/// penentu bila keduanya sama). Hanya baris hasil yang dibaca dan dikunci, bukan seluruh riwayat.
fn ledger_query(item_code: &str, warehouse: &str, extra: Vec<Condition>, desc: bool) -> StoreQuery {
    let mut conditions = vec![
        condition("item_code", Kind::Text, Op::Eq, item_code),
        condition("warehouse", Kind::Text, Op::Eq, warehouse),
        condition("is_cancelled", Kind::Number, Op::Eq, 0),
    ];
    conditions.extend(extra);
    let order = [
        ("posting_datetime", Kind::Datetime),
        ("creation", Kind::Datetime),
        ("name", Kind::Text),
    ]
    .map(|(column, kind)| Order {
        column: column.into(),
        desc,
        kind,
    });
    StoreQuery {
        conditions,
        order: order.into(),
        ..StoreQuery::default()
    }
}

/// Entri terakhir yang memenuhi `bound`, dikunci.
fn last_entry(ctx: &mut Ctx<'_>, item_code: &str, warehouse: &str, bound: Condition) -> Result<Option<Row>> {
    let mut query = ledger_query(item_code, warehouse, vec![bound], true);
    query.limit = Some(1);
    query.lock = Some(RowLock::Wait);
    Ok(ctx.store.query(StockLedgerEntry::DOCTYPE, &query)?.pop())
}

fn timestamp(at: NaiveDateTime) -> String {
    at.format("%Y-%m-%d %H:%M:%S%.6f").to_string()
}

fn balance_of(row: &Row) -> Result<Balance> {
    let queue = match text(row, "stock_queue") {
        "" => Vec::new(),
        json => serde_json::from_str(json)?,
    };
    Ok(Balance {
        qty: number(row, "qty_after_transaction"),
        rate: number(row, "valuation_rate"),
        value: number(row, "stock_value"),
        queue,
    })
}

/// Saldo terakhir pada atau sebelum `at` (`get_previous_sle`).
pub fn balance_at(ctx: &mut Ctx<'_>, item_code: &str, warehouse: &str, at: NaiveDateTime) -> Result<Balance> {
    match last_entry(ctx, item_code, warehouse, posted(Op::Le, &timestamp(at)))? {
        Some(row) => balance_of(&row),
        None => Ok(Balance::default()),
    }
}

/// `get_item_standard_rate`: rate Item Standard Cost submitted terakhir yang berlaku pada `date`.
pub fn standard_rate(ctx: &mut Ctx<'_>, item_code: &str, company: &str, date: &str) -> Result<Option<f64>> {
    Ok(standard_costs(ctx, item_code, company)?
        .iter()
        .rfind(|r| text(r, "effective_date") <= date)
        .map(|r| number(r, "standard_rate")))
}

/// Item Standard Cost submitted, urut tanggal berlaku lalu waktu dibuat.
fn standard_costs(ctx: &mut Ctx<'_>, item_code: &str, company: &str) -> Result<Vec<Row>> {
    if !ctx.registry.has("Item Standard Cost") {
        return Ok(Vec::new());
    }
    let filters = [
        ("item_code", Value::from(item_code)),
        ("company", Value::from(company)),
        ("docstatus", Value::from(1)),
    ];
    let mut rows = ctx.store.find("Item Standard Cost", &filters)?;
    rows.sort_by_key(|r| {
        (
            text(r, "effective_date").to_string(),
            text(r, "creation").to_string(),
        )
    });
    Ok(rows)
}

/// `validate_standard_cost_posting_date`: entri item Standard Cost tidak boleh sebelum revaluasi rate terakhir.
/// `original` adalah waktu dibuat entri asli bila entri ini membatalkannya.
fn check_standard_cost_date(ctx: &mut Ctx<'_>, sle: &StockLedgerEntry, original: Option<&str>) -> Result<()> {
    let (item_code, company) = (s(&sle.item_code), s(&sle.company));
    let Some(date) = sle.posting_date else {
        return Ok(());
    };
    let Some(latest) = standard_costs(ctx, item_code, company)?.pop() else {
        return Ok(());
    };
    let revaluation = text(&latest, "revaluation_entry").to_string();
    if !revaluation.is_empty() && s(&sle.voucher_no) == revaluation {
        return Ok(());
    }
    let effective = text(&latest, "effective_date").to_string();
    let mut boundary = format!("{effective} 00:00:00.000000");
    let mut revalued_at = String::new();
    if !revaluation.is_empty() {
        let filters = [
            ("voucher_type", Value::from("Stock Reconciliation")),
            ("voucher_no", Value::from(revaluation.as_str())),
            ("item_code", Value::from(item_code)),
        ];
        if let Some(row) = ctx.store.find(StockLedgerEntry::DOCTYPE, &filters)?.first() {
            boundary = text(row, "posting_datetime").to_string();
            revalued_at = text(row, "creation").to_string();
        }
    }
    let at = posting_datetime(date, sle.posting_time)
        .format("%Y-%m-%d %H:%M:%S%.6f")
        .to_string();
    let before = at < boundary || (at == boundary && original.is_some_and(|c| c < revalued_at.as_str()));
    if before {
        return Err(Error::validation(format!(
            "Cannot post Standard Cost item {item_code} on {date}: it is before {effective}, the effective date of \
             its latest Standard Valuation Rate {}.<br><br>Post this entry after the revaluation on {effective}.",
            text(&latest, "name")
        )));
    }
    Ok(())
}

/// `get_incoming_rate` untuk barang keluar tanpa serial/batch: rata-rata rate bin yang akan dikonsumsi (FIFO/LIFO)
/// atau rate saldo (Moving Average) pada waktu `at`.
pub fn outgoing_rate(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    warehouse: &str,
    company: &str,
    at: NaiveDateTime,
    quantity: f64,
) -> Result<f64> {
    let method = valuation_method(ctx, item_code, company)?;
    if method == ValuationMethod::StandardCost {
        if let Some(rate) = standard_rate(ctx, item_code, company, &at.date().to_string())? {
            return Ok(rate);
        }
    }
    let balance = balance_at(ctx, item_code, warehouse, at)?;
    if method == ValuationMethod::MovingAverage || balance.queue.is_empty() || quantity == 0.0 {
        return Ok(balance.rate);
    }
    let method = if method == ValuationMethod::Lifo {
        Method::Lifo
    } else {
        Method::Fifo
    };
    let mut queue = Valuation::new(method, balance.queue);
    let rate = balance.rate;
    let consumed = queue.remove_stock(quantity.abs(), 0.0, &mut || rate, false);
    let (qty, value) = consumed
        .iter()
        .fold((0.0, 0.0), |(q, v), bin| (q + bin[0], v + bin[0] * bin[1]));
    Ok(if qty == 0.0 { rate } else { value / qty })
}

/// Posisi voucher di urutan ledger (`posting_datetime` dan `creation` pada `get_valuation_rate`).
#[derive(Debug, Clone)]
pub struct Before {
    posting_datetime: String,
    creation: Option<String>,
}

impl Before {
    /// Voucher yang diposting pada `at`; `creation` adalah waktu dibuat entri pertamanya bila sudah ada.
    pub fn new(at: NaiveDateTime, creation: Option<&str>) -> Before {
        Before {
            posting_datetime: timestamp(at),
            creation: creation.filter(|c| !c.is_empty()).map(str::to_string),
        }
    }
}

/// `valuation_rate` entri terakhir di luar `voucher` yang mendahului `before` (`get_prior_ledger_condition`).
fn last_rate(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    warehouse: &str,
    voucher: (&str, &str),
    before: Option<&Before>,
) -> Result<Option<f64>> {
    // Syarat "lebih dulu" Python berisi OR; dipecah menjadi dua query berurutan.
    let bounds = match before {
        None => vec![Vec::new()],
        Some(Before {
            posting_datetime: at,
            creation: None,
        }) => vec![vec![posted(Op::Le, at)]],
        Some(Before {
            posting_datetime: at,
            creation: Some(creation),
        }) => vec![
            vec![
                posted(Op::Eq, at),
                condition("creation", Kind::Datetime, Op::Lt, creation.as_str()),
            ],
            vec![posted(Op::Lt, at)],
        ],
    };
    for mut bound in bounds {
        bound.push(condition("valuation_rate", Kind::Number, Op::Ge, 0));
        let mut query = ledger_query(item_code, warehouse, bound, true);
        query.limit = Some(1);
        if !voucher.1.is_empty() {
            query.or_conditions = vec![
                condition("voucher_type", Kind::Text, Op::Ne, voucher.0),
                condition("voucher_no", Kind::Text, Op::Ne, voucher.1),
            ];
        }
        if let Some(row) = ctx.store.query(StockLedgerEntry::DOCTYPE, &query)?.first() {
            return Ok(Some(number(row, "valuation_rate")));
        }
    }
    Ok(None)
}

/// `get_valuation_rate`: rate terakhir item di gudang sebelum voucher ini, lalu rate di master Item.
pub fn fallback_rate(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    warehouse: &str,
    voucher: (&str, &str),
    company: &str,
    allow_zero_rate: bool,
    before: Option<&Before>,
) -> Result<f64> {
    if valuation_method(ctx, item_code, company)? == ValuationMethod::StandardCost {
        let today = ctx.now().date().to_string();
        if let Some(rate) = standard_rate(ctx, item_code, company, &today)? {
            return Ok(rate);
        }
    }
    if let Some(rate) = last_rate(ctx, item_code, warehouse, voucher, before)? {
        return Ok(rate);
    }
    let item = item_row(ctx, item_code)?;
    for field in ["valuation_rate", "standard_rate"] {
        let rate = number(&item, field);
        if rate != 0.0 {
            return Ok(rate);
        }
    }
    let perpetual =
        store::get(ctx.store, "Company", company)?.is_some_and(|c| flag(&c, "enable_perpetual_inventory"));
    if !allow_zero_rate && perpetual {
        return Err(Error::validation(format!(
            "Valuation Rate for the Item {item_code}, is required to do accounting entries for {} {}.",
            voucher.0, voucher.1
        )));
    }
    Ok(0.0)
}

fn allow_zero_valuation_rate(ctx: &mut Ctx<'_>, voucher_type: &str, detail: &str) -> Result<bool> {
    let child = match voucher_type {
        "Stock Entry" => "Stock Entry Detail".to_string(),
        "Purchase Invoice" | "Sales Invoice" | "Delivery Note" | "Purchase Receipt" => {
            format!("{voucher_type} Item")
        }
        _ => return Ok(false),
    };
    if !ctx.registry.has(&child) {
        return Ok(false);
    }
    Ok(store::get(ctx.store, &child, detail)?.is_some_and(|r| flag(&r, "allow_zero_valuation_rate")))
}

struct Shortage {
    voucher: (String, String),
    quantity: f64,
}

/// (item, gudang, company) yang perlu dihitung ulang, dengan waktu posting paling awal yang terkena.
type Pending = Vec<((String, String, String), String)>;

fn touch(pending: &mut Pending, key: (String, String, String), at: String) {
    match pending.iter_mut().find(|(k, _)| *k == key) {
        Some((_, from)) => {
            if at < *from {
                *from = at;
            }
        }
        None => pending.push((key, at)),
    }
}

/// Entri keluar yang nilainya berubah; entri masuk pasangannya (bila ada) perlu mengikuti.
struct Outward {
    voucher_type: String,
    voucher_no: String,
    detail: String,
    rate: f64,
}

/// `get_transfer_added_cost_per_unit`: biaya tambahan per unit sebuah baris transfer (Stock Entry, atau
/// landed cost Purchase Receipt transfer internal).
fn added_cost(ctx: &mut Ctx<'_>, voucher_type: &str, detail: &str) -> Result<f64> {
    let (table, field) = match voucher_type {
        "Stock Entry" => ("Stock Entry Detail", "transfer_qty"),
        "Purchase Receipt" => ("Purchase Receipt Item", "stock_qty"),
        _ => return Ok(0.0),
    };
    if !ctx.registry.has(table) {
        return Ok(0.0);
    }
    let Some(row) = store::get(ctx.store, table, detail)? else {
        return Ok(0.0);
    };
    let quantity = number(&row, field);
    if quantity == 0.0 {
        return Ok(0.0);
    }
    Ok((number(&row, "additional_cost") + number(&row, "landed_cost_voucher_amount")) / quantity)
}

/// `update_rate_on_dependant_entry`: rate entri masuk di gudang tujuan mengikuti rate keluar baris yang sama.
/// Gudang yang rate masuknya berubah ditambahkan ke `pending`.
fn update_dependants(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    warehouse: &str,
    outwards: &[Outward],
    pending: &mut Pending,
) -> Result<()> {
    for out in outwards {
        // biaya tambahan dan landed cost baris transfer tetap menempel pada rate masuk
        let rate = out.rate + added_cost(ctx, &out.voucher_type, &out.detail)?;
        let filters = [
            ("voucher_type", Value::from(out.voucher_type.as_str())),
            ("voucher_no", Value::from(out.voucher_no.as_str())),
            ("voucher_detail_no", Value::from(out.detail.as_str())),
            ("is_cancelled", Value::from(0)),
        ];
        for row in ctx.store.find(StockLedgerEntry::DOCTYPE, &filters)? {
            let inward = number(&row, "actual_qty") > 0.0
                && text(&row, "item_code") == item_code
                && text(&row, "warehouse") != warehouse;
            if !inward || (number(&row, "incoming_rate") - rate).abs() < 1e-9 {
                continue;
            }
            store::set_value(
                ctx.store,
                StockLedgerEntry::DOCTYPE,
                text(&row, "name"),
                &[("incoming_rate", json(rate))],
            )?;
            touch(
                pending,
                (
                    item_code.into(),
                    text(&row, "warehouse").into(),
                    text(&row, "company").into(),
                ),
                text(&row, "posting_datetime").into(),
            );
        }
    }
    Ok(())
}

/// Hitung ulang semua entri (item, gudang) sejak `from`, lalu perbarui Bin.
#[allow(clippy::too_many_arguments)] // satu pemanggil; kunci saldo, aturan, dan keluaran
fn recompute(
    ctx: &mut Ctx<'_>,
    item_code: &str,
    warehouse: &str,
    company: &str,
    from: &str,
    allow_negative_stock: bool,
    current: (&str, &str),
    revalued: &mut Vec<(String, String)>,
) -> Result<Vec<Outward>> {
    let mut outwards = Vec::new();
    let rules = rules(ctx, item_code, company, allow_negative_stock)?;
    // kunci diambil menurut urutan ledger (entri sebelum `from` dulu) supaya transaksi lain tidak saling menunggu
    let mut balance = match last_entry(ctx, item_code, warehouse, posted(Op::Lt, from))? {
        Some(row) => balance_of(&row)?,
        None => Balance::default(),
    };
    let mut query = ledger_query(item_code, warehouse, vec![posted(Op::Ge, from)], false);
    query.lock = Some(RowLock::Wait);
    let rows = ctx.store.query(StockLedgerEntry::DOCTYPE, &query)?;
    let mut shortage: Option<Shortage> = None;
    let mut running = Running::default();
    // saldo per batch dan nomor seri masih dibaca dari seluruh riwayat; hanya untuk item serial/batch
    if bundle::is_tracked(&item_row(ctx, item_code)?) {
        let bundled = condition("serial_and_batch_bundle", Kind::Text, Op::Ne, "");
        let query = ledger_query(item_code, warehouse, vec![posted(Op::Lt, from), bundled], false);
        for row in ctx.store.query(StockLedgerEntry::DOCTYPE, &query)? {
            running.prime(&bundle::entries_of(ctx, text(&row, "serial_and_batch_bundle"))?);
        }
    }
    for row in &rows {
        let voucher_type = text(row, "voucher_type").to_string();
        let voucher_no = text(row, "voucher_no").to_string();
        let detail = text(row, "voucher_detail_no").to_string();
        let mut reconcile = (voucher_type == "Stock Reconciliation").then(|| {
            (
                number(row, "qty_after_transaction"),
                number(row, "valuation_rate"),
            )
        });
        let mut incoming_rate = number(row, "incoming_rate");
        let mut package = text(row, "serial_and_batch_bundle");
        // `process_standard_cost`: saldo selalu senilai rate standar, tanpa FIFO/serial/batch
        if rules.method == ValuationMethod::StandardCost {
            let date = text(row, "posting_date");
            let Some(rate) = standard_rate(ctx, item_code, company, date)? else {
                return Err(Error::validation(format!(
                    "No Standard Valuation Rate found for Item {item_code} in Company {company} as on {date}. \
                     Please create an Item Standard Cost record."
                )));
            };
            let quantity = reconcile
                .filter(|_| package.is_empty())
                .map_or_else(|| balance.qty + number(row, "actual_qty"), |r| r.0);
            reconcile = Some((quantity, rate));
            incoming_rate = if number(row, "actual_qty") > 0.0 {
                rate
            } else {
                0.0
            };
            package = "";
        }
        let is_return = matches!(
            voucher_type.as_str(),
            "Purchase Invoice" | "Purchase Receipt" | "Subcontracting Receipt"
        ) && ctx.registry.has(&voucher_type)
            && store::get(ctx.store, &voucher_type, &voucher_no)?.is_some_and(|d| flag(&d, "is_return"));
        let movement = Movement {
            actual_qty: number(row, "actual_qty"),
            incoming_rate,
            outgoing_rate: number(row, "outgoing_rate"),
            reconcile,
            is_return_purchase_entry: is_return,
            has_voucher_detail: !detail.is_empty(),
        };
        let mut failed = None;
        let outcome = if package.is_empty() {
            apply(&rules, &mut balance, &movement, &mut || {
                let rate = allow_zero_valuation_rate(ctx, &voucher_type, &detail).and_then(|zero| {
                    if zero {
                        Ok(0.0)
                    } else {
                        let before = Before {
                            posting_datetime: text(row, "posting_datetime").into(),
                            creation: Some(text(row, "creation").into()),
                        };
                        fallback_rate(
                            ctx,
                            item_code,
                            warehouse,
                            (&voucher_type, &voucher_no),
                            company,
                            false,
                            Some(&before),
                        )
                    }
                });
                rate.unwrap_or_else(|e| {
                    failed = Some(e);
                    0.0
                })
            })
        } else {
            let posting = bundle::Posting {
                bundle: package,
                item_code,
                warehouse,
                actual_qty: movement.actual_qty,
                incoming_rate: movement.incoming_rate,
                current_rate: balance.rate,
                voucher_type: &voucher_type,
                voucher_no: &voucher_no,
                voucher_detail_no: &detail,
            };
            let amount = running.value(ctx, &posting)?;
            apply_amount(
                &rules,
                &mut balance,
                movement.actual_qty,
                movement.incoming_rate,
                amount,
            )
        };
        if let Some(e) = failed {
            return Err(e);
        }
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(quantity) => {
                let worse = shortage.as_ref().is_none_or(|s| quantity < s.quantity);
                if worse {
                    let voucher =
                        shortage.map_or_else(|| (voucher_type.clone(), voucher_no.clone()), |s| s.voucher);
                    shortage = Some(Shortage { voucher, quantity });
                }
                continue;
            }
        };
        // `repost_affected_transaction`: voucher lain yang nilai stoknya berubah (GL-nya perlu di-repost)
        let changed = (number(row, "stock_value_difference") - outcome.stock_value_difference).abs()
            >= 0.5 / 10f64.powi(i32::try_from(rules.currency_precision).unwrap_or(2));
        let other = (voucher_type.as_str(), voucher_no.as_str()) != current;
        if changed && movement.actual_qty < 0.0 && !detail.is_empty() {
            outwards.push(Outward {
                voucher_type: voucher_type.clone(),
                voucher_no: voucher_no.clone(),
                detail: detail.clone(),
                rate: (outcome.stock_value_difference / movement.actual_qty).abs(),
            });
        }
        if changed
            && other
            && !revalued
                .iter()
                .any(|(t, n)| *t == voucher_type && *n == voucher_no)
        {
            revalued.push((voucher_type.clone(), voucher_no.clone()));
        }
        let queue = serde_json::to_string(&balance.queue)?;
        store::set_value(
            ctx.store,
            StockLedgerEntry::DOCTYPE,
            text(row, "name"),
            &[
                ("incoming_rate", json(outcome.incoming_rate)),
                ("valuation_rate", json(balance.rate)),
                ("qty_after_transaction", json(balance.qty)),
                ("stock_value", json(balance.value)),
                ("stock_value_difference", json(outcome.stock_value_difference)),
                ("stock_queue", Value::from(queue)),
            ],
        )?;
    }
    if let Some(shortage) = shortage {
        return Err(Error::validation_kind(
            "NegativeStockError",
            format!(
                "{} units of Item {item_code} needed in Warehouse {warehouse} for {} {} to complete this transaction.",
                shortage.quantity.abs(),
                shortage.voucher.0,
                shortage.voucher.1
            ),
        ));
    }
    update_bin(ctx, item_code, warehouse, &balance)?;
    Ok(outwards)
}

/// `get_or_make_bin`.
pub fn get_or_make_bin(ctx: &mut Ctx<'_>, item_code: &str, warehouse: &str) -> Result<String> {
    let filters = [
        ("item_code", Value::from(item_code)),
        ("warehouse", Value::from(warehouse)),
    ];
    if let Some(row) = ctx.store.find(Bin::DOCTYPE, &filters)?.first() {
        return Ok(text(row, "name").to_string());
    }
    let mut bin = Bin {
        item_code: Some(item_code.into()),
        warehouse: Some(warehouse.into()),
        ..Bin::default()
    };
    ctx.with_flags(
        |f| f.ignore_permissions = true,
        |ctx| document::insert(ctx, &mut bin),
    )?;
    Ok(bin.base.name)
}

fn update_bin(ctx: &mut Ctx<'_>, item_code: &str, warehouse: &str, balance: &Balance) -> Result<()> {
    let name = get_or_make_bin(ctx, item_code, warehouse)?;
    let row = store::get(ctx.store, Bin::DOCTYPE, &name)?.unwrap_or_default();
    // `set_projected_qty`
    let projected = balance.qty
        + number(&row, "ordered_qty")
        + number(&row, "indented_qty")
        + number(&row, "planned_qty")
        - number(&row, "reserved_qty")
        - number(&row, "reserved_qty_for_production")
        - number(&row, "reserved_qty_for_sub_contract")
        - number(&row, "reserved_qty_for_production_plan");
    store::set_value(
        ctx.store,
        Bin::DOCTYPE,
        &name,
        &[
            ("actual_qty", json(balance.qty)),
            ("stock_value", json(balance.value)),
            ("valuation_rate", json(balance.rate)),
            ("projected_qty", json(projected)),
        ],
    )
}

/// `posting_date` + `posting_time` (`get_combine_datetime`).
pub fn posting_datetime(date: NaiveDate, time: Option<NaiveTime>) -> NaiveDateTime {
    date.and_time(time.unwrap_or_default())
}

/// `make_sl_entries` untuk satu voucher. Entri dengan `is_cancelled` membatalkan entri voucher itu: entri asli
/// ditandai batal dan entri pembalik ditulis.
///
/// Mengembalikan voucher **lain** yang `stock_value_difference`-nya berubah (entri mundur atau pembatalan). Bila
/// company memakai perpetual inventory, General Ledger voucher itu harus di-repost oleh pemanggil.
pub fn make_sl_entries(
    ctx: &mut Ctx<'_>,
    sl_entries: Vec<StockLedgerEntry>,
    allow_negative_stock: bool,
) -> Result<Vec<(String, String)>> {
    let Some(first) = sl_entries.first() else {
        return Ok(Vec::new());
    };
    let cancelled = first.is_cancelled;
    let (voucher_type, voucher_no) = (
        s(&first.voucher_type).to_string(),
        s(&first.voucher_no).to_string(),
    );
    let company = s(&first.company).to_string();
    let earliest = sl_entries.iter().filter_map(|e| e.posting_date).min();
    ctx.transaction(|ctx| {
        if let Some(date) = earliest {
            closing::validate_not_frozen(ctx, &company, date)?;
            closing::mark_outdated(ctx, &company, date)?;
        }
        let mut pending: Pending = Vec::new();
        // entri serial/batch: (baris SLE) untuk memperbarui nomor seri dan qty batch setelah posting
        let mut tracked: Vec<Row> = Vec::new();
        // (item, gudang) yang dikurangi voucher ini, untuk dicek terhadap stok tercadang
        let mut drawn: Vec<(String, String)> = Vec::new();
        // waktu dibuat entri yang dibatalkan (batas Standard Cost)
        let mut original: Option<String> = None;
        if cancelled {
            let filters = [
                ("voucher_type", Value::from(voucher_type.as_str())),
                ("voucher_no", Value::from(voucher_no.as_str())),
                ("is_cancelled", Value::from(0)),
            ];
            for row in ctx.store.find_for_update(StockLedgerEntry::DOCTYPE, &filters)? {
                original.get_or_insert_with(|| text(&row, "creation").to_string());
                touch(
                    &mut pending,
                    (
                        text(&row, "item_code").into(),
                        text(&row, "warehouse").into(),
                        text(&row, "company").into(),
                    ),
                    text(&row, "posting_datetime").into(),
                );
                store::set_value(
                    ctx.store,
                    StockLedgerEntry::DOCTYPE,
                    text(&row, "name"),
                    &[("is_cancelled", Value::from(1))],
                )?;
                let package = text(&row, "serial_and_batch_bundle");
                if !package.is_empty() {
                    bundle::cancel(ctx, package)?;
                    tracked.push(row);
                }
            }
        }
        for mut sle in sl_entries {
            if cancelled {
                sle.actual_qty = -sle.actual_qty;
                std::mem::swap(&mut sle.incoming_rate, &mut sle.outgoing_rate);
            }
            if sle.actual_qty.is_zero() && voucher_type != "Stock Reconciliation" {
                continue;
            }
            let item = item_row(ctx, s(&sle.item_code))?;
            if !flag(&item, "is_stock_item") {
                continue;
            }
            if valuation_method(ctx, s(&sle.item_code), &company)? == ValuationMethod::StandardCost {
                check_standard_cost_date(ctx, &sle, original.as_deref())?;
            }
            let serial_or_batch = bundle::is_tracked(&item);
            if serial_or_batch && !cancelled {
                if voucher_type == "Stock Reconciliation" {
                    return Err(Error::validation(format!(
                        "Item {}: Stock Reconciliation of serial/batch Items is not supported yet",
                        s(&sle.item_code)
                    )));
                }
                if s(&sle.serial_and_batch_bundle).is_empty() {
                    return Err(Error::validation(format!(
                        "Serial and Batch Bundle not set for item {} in warehouse {}",
                        s(&sle.item_code),
                        s(&sle.warehouse)
                    )));
                }
                sle.has_batch_no = flag(&item, "has_batch_no");
                sle.has_serial_no = flag(&item, "has_serial_no");
            }
            if s(&sle.stock_uom).is_empty() {
                sle.stock_uom = Some(text(&item, "stock_uom").to_string());
            }
            if !cancelled && sle.actual_qty.is_sign_negative() {
                drawn.push((s(&sle.item_code).into(), s(&sle.warehouse).into()));
            }
            sle.base = Default::default();
            sle.base.docstatus = DocStatus::Submitted;
            ctx.with_flags(
                |f| {
                    f.ignore_permissions = true;
                    f.ignore_links |= cancelled;
                },
                |ctx| document::insert(ctx, &mut sle),
            )?;
            if serial_or_batch && !cancelled {
                tracked.push(match serde_json::to_value(&sle)? {
                    Value::Object(row) => row,
                    _ => Row::new(),
                });
            }
            let at = sle
                .posting_datetime
                .map(|d| d.format("%Y-%m-%d %H:%M:%S%.6f").to_string())
                .unwrap_or_default();
            touch(
                &mut pending,
                (
                    s(&sle.item_code).into(),
                    s(&sle.warehouse).into(),
                    s(&sle.company).into(),
                ),
                at,
            );
        }
        let revalued = settle(ctx, pending, allow_negative_stock, (&voucher_type, &voucher_no))?;
        if !allow_negative_stock {
            for (item_code, warehouse) in &drawn {
                check_reserved_stock(ctx, item_code, warehouse)?;
            }
        }
        // pembatalan dibalik dari entri terakhir: nomor seri yang ditransfer kembali ke gudang asal
        if cancelled {
            tracked.sort_by_key(|r| text(r, "creation").to_string());
            tracked.reverse();
        }
        for row in &tracked {
            let actual = number(row, "actual_qty");
            bundle::update_masters(
                ctx,
                &bundle::Movement {
                    bundle: text(row, "serial_and_batch_bundle"),
                    item_code: text(row, "item_code"),
                    warehouse: text(row, "warehouse"),
                    company: text(row, "company"),
                    actual_qty: if cancelled { -actual } else { actual },
                    voucher_type: &voucher_type,
                    voucher_no: &voucher_no,
                    posting_date: text(row, "posting_date"),
                    cancelled,
                },
            )?;
        }
        Ok(revalued)
    })
}

/// `get_sre_reserved_qty_for_item_and_warehouse`: sisa qty Stock Reservation Entry submitted.
pub fn reserved_stock(ctx: &mut Ctx<'_>, item_code: &str, warehouse: &str) -> Result<f64> {
    if !ctx.registry.has("Stock Reservation Entry") {
        return Ok(0.0);
    }
    let filters = [
        ("item_code", Value::from(item_code)),
        ("warehouse", Value::from(warehouse)),
        ("docstatus", Value::from(1)),
    ];
    Ok(ctx
        .store
        .find("Stock Reservation Entry", &filters)?
        .iter()
        .filter(|r| number(r, "delivered_qty") < number(r, "reserved_qty"))
        .map(|r| {
            number(r, "reserved_qty")
                - number(r, "delivered_qty")
                - number(r, "transferred_qty")
                - number(r, "consumed_qty")
        })
        .sum())
}

/// `validate_reserved_stock`: stok yang tersisa tidak boleh di bawah yang dicadangkan.
fn check_reserved_stock(ctx: &mut Ctx<'_>, item_code: &str, warehouse: &str) -> Result<()> {
    let reserved = reserved_stock(ctx, item_code, warehouse)?;
    if reserved <= 0.0 {
        return Ok(());
    }
    let allowed = ctx.store.singles(StockSettings::DOCTYPE)?;
    if allowed
        .get("allow_negative_stock")
        .is_some_and(|v| cint(v, 0) != 0)
    {
        return Ok(());
    }
    let now = ctx.now();
    let precision = match ctx.numbers.float_precision {
        None | Some(0) => 3,
        Some(p) => p,
    };
    let balance = balance_at(ctx, item_code, warehouse, now)?.qty;
    let short = frappe_core::float::rounded(balance - reserved, precision, ctx.numbers.rounding);
    if short < 0.0 {
        return Err(Error::validation(format!(
            "{} units of Item {item_code} needed in Warehouse {warehouse} on {} {} to complete this transaction.",
            short.abs(),
            now.format("%Y-%m-%d"),
            now.format("%H:%M:%S")
        )));
    }
    Ok(())
}

/// Hitung ulang semua (item, gudang) yang tersentuh sampai stabil. Mengembalikan voucher selain `current`
/// yang nilai stoknya berubah.
fn settle(
    ctx: &mut Ctx<'_>,
    mut pending: Pending,
    allow_negative_stock: bool,
    current: (&str, &str),
) -> Result<Vec<(String, String)>> {
    let mut revalued = Vec::new();
    // transfer bolak-balik pada waktu yang sama bisa berulang sampai rate-nya stabil; dibatasi
    let mut rounds = 0_u32;
    while !pending.is_empty() {
        let ((item_code, warehouse, company), from) = pending.remove(0);
        rounds += 1;
        if rounds > 10_000 {
            return Err(Error::validation(format!(
                "Reposting of Item {item_code} does not converge"
            )));
        }
        let outwards = recompute(
            ctx,
            &item_code,
            &warehouse,
            &company,
            &from,
            allow_negative_stock,
            current,
            &mut revalued,
        )?;
        update_dependants(ctx, &item_code, &warehouse, &outwards, &mut pending)?;
    }
    Ok(revalued)
}

/// Repost Item Valuation: hitung ulang tiap (item, gudang, company) sejak waktu postingnya. Mengembalikan
/// voucher yang nilai stoknya berubah.
pub fn repost_stock(
    ctx: &mut Ctx<'_>,
    items: &[(String, String, String, String)],
    allow_negative_stock: bool,
) -> Result<Vec<(String, String)>> {
    let mut pending: Pending = Vec::new();
    for (item_code, warehouse, company, from) in items {
        let key = (item_code.clone(), warehouse.clone(), company.clone());
        touch(&mut pending, key, from.clone());
    }
    ctx.transaction(|ctx| settle(ctx, pending, allow_negative_stock, ("", "")))
}

/// Landed Cost: ganti rate masuk entri aktif satu voucher (kunci `voucher_detail_no`), lalu nilai ulang stok
/// sejak waktu entri itu. Mengembalikan voucher lain yang nilai stoknya berubah.
pub fn revalue_inwards(
    ctx: &mut Ctx<'_>,
    voucher_type: &str,
    voucher_no: &str,
    rates: &HashMap<String, f64>,
) -> Result<Vec<(String, String)>> {
    let filters = [
        ("voucher_type", Value::from(voucher_type)),
        ("voucher_no", Value::from(voucher_no)),
        ("is_cancelled", Value::from(0)),
    ];
    ctx.transaction(|ctx| {
        let mut pending: Pending = Vec::new();
        for row in ctx.store.find_for_update(StockLedgerEntry::DOCTYPE, &filters)? {
            let Some(rate) = rates.get(text(&row, "voucher_detail_no")) else {
                continue;
            };
            if number(&row, "actual_qty") <= 0.0 {
                continue;
            }
            store::set_value(
                ctx.store,
                StockLedgerEntry::DOCTYPE,
                text(&row, "name"),
                &[("incoming_rate", json(*rate))],
            )?;
            touch(
                &mut pending,
                (
                    text(&row, "item_code").into(),
                    text(&row, "warehouse").into(),
                    text(&row, "company").into(),
                ),
                text(&row, "posting_datetime").into(),
            );
        }
        // penilaian ulang boleh melewati saldo negatif sementara, seperti `allow_negative_stock=True` Python
        settle(ctx, pending, true, (voucher_type, voucher_no))
    })
}

/// Gudang grup tidak boleh dipakai transaksi (`is_group_warehouse`), tidak nonaktif, dan milik company.
pub(crate) fn validate_warehouse(ctx: &mut Ctx<'_>, warehouse: &str, company: &str) -> Result<()> {
    let row = store::get(ctx.store, Warehouse::DOCTYPE, warehouse)?
        .ok_or_else(|| Error::not_found(Warehouse::DOCTYPE, warehouse))?;
    if flag(&row, "disabled") {
        return Err(Error::validation(format!(
            "Disabled Warehouse {warehouse} cannot be used for this transaction."
        )));
    }
    if !text(&row, "company").is_empty() && text(&row, "company") != company {
        return Err(Error::validation_kind(
            "InvalidWarehouseCompany",
            format!("Warehouse {warehouse} does not belong to company {company}"),
        ));
    }
    if flag(&row, "is_group") {
        return Err(Error::validation(
            "Group node warehouse is not allowed to select for transactions",
        ));
    }
    Ok(())
}
