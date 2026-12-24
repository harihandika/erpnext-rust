//! Laporan integritas ledger: Stock Ledger Invariant Check (STK-07-045), Stock Ledger Variance (046),
//! Incorrect Balance Qty After Transaction (012), Incorrect Stock Value Report (015), Stock Ledger Entries of
//! Cancelled Vouchers (044), dan Stock and Account Value Comparison (051).
//!
//! Belum: aksi perbaikan dari laporan (`create_reposting_entries`, `fix_uncancelled_entries`).

use std::collections::{BTreeMap, HashMap, HashSet};

use frappe_core::float::rounded;
use frappe_core::meta::serde_json::{Number, Value};
use frappe_core::num::{Rounding, cint};
use frappe_core::report::{Column, Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, permissions};

use erp_stock_core::balance::ValuationMethod;
use erp_stock_core::ledger::valuation_method;

use super::{column, filter, flag, list, text};
use crate::common::Precision;

/// Angka kolom sebagai `f64` persis seperti `float` Python (kosong = 0).
fn num(row: &Row, key: &str) -> f64 {
    match row.get(key) {
        Some(Value::String(s)) => s.parse().unwrap_or(0.0),
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(v) => v.as_f64().unwrap_or(0.0),
        None => 0.0,
    }
}

fn value(number: f64) -> Value {
    Number::from_f64(number).map_or(Value::Null, Value::Number)
}

fn put(row: &mut Row, key: &str, number: Option<f64>) {
    row.insert(key.to_string(), number.map_or(Value::Null, value));
}

/// Masukan [`add_invariant_fields`] selain baris ledger.
#[derive(Debug, Clone, Default)]
pub struct Check {
    /// Metode valuasi item adalah Moving Average (tanpa antrean FIFO).
    pub moving_average: bool,
    /// `qty` Stock Reconciliation Item per `voucher_detail_no`.
    pub reco_qty: HashMap<String, f64>,
    /// `use_batchwise_valuation` per batch.
    pub batchwise: HashMap<String, bool>,
    /// Presisi qty.
    pub float_precision: u32,
    /// Presisi nilai stok.
    pub currency_precision: u32,
    /// Metode pembulatan.
    pub rounding: Rounding,
}

/// Entri Stock Reconciliation yang menetapkan saldo (bukan memindahkan stok).
fn sets_balance(row: &Row) -> bool {
    text(row, "voucher_type") == "Stock Reconciliation"
        && text(row, "batch_no").is_empty()
        && text(row, "serial_and_batch_bundle").is_empty()
        && !flag(row, "is_adjustment_entry")
}

/// Antrean `[[qty, rate], ...]` pada `stock_queue`: total qty dan nilai.
fn queue_totals(row: &Row) -> (f64, f64) {
    let queue: Vec<Vec<f64>> =
        frappe_core::meta::serde_json::from_str(text(row, "stock_queue")).unwrap_or_default();
    queue.iter().fold((0.0, 0.0), |(qty, total), layer| {
        let (q, r) = (
            layer.first().copied().unwrap_or(0.0),
            layer.get(1).copied().unwrap_or(0.0),
        );
        (qty + q, total + q * r)
    })
}

/// `add_invariant_check_fields`: kolom turunan tiap baris ledger (urut waktu) satu item-gudang.
pub fn add_invariant_fields(rows: &mut [Row], opening: (f64, f64), check: &Check) {
    let (mut balance_qty, mut balance_value) = opening;
    let mut previous_queue_value: Option<f64> = None;
    for row in rows.iter_mut() {
        let batch = text(row, "batch_no").to_string();
        let batchwise = !batch.is_empty() && check.batchwise.get(&batch).copied().unwrap_or(false);
        if !batch.is_empty() {
            row.insert("use_batchwise_valuation".to_string(), i32::from(batchwise).into());
        }
        let actual = num(row, "actual_qty");
        let difference = num(row, "stock_value_difference");
        if actual < 0.0 {
            put(row, "consumption_rate", Some(difference / actual));
        }
        balance_qty += actual;
        balance_value += difference;
        let after = num(row, "qty_after_transaction");
        if sets_balance(row) {
            balance_qty = check
                .reco_qty
                .get(text(row, "voucher_detail_no"))
                .copied()
                .unwrap_or(after);
        }
        let stock_value = num(row, "stock_value");
        let by_qty = (after != 0.0).then_some(stock_value / after);
        put(row, "balance_value_by_qty", by_qty);
        put(row, "expected_qty_after_transaction", Some(balance_qty));
        put(row, "stock_value_from_diff", Some(balance_value));
        put(row, "difference_in_qty", Some(after - balance_qty));
        let rate = num(row, "valuation_rate");
        put(
            row,
            "valuation_diff",
            by_qty.filter(|v| *v != 0.0).map(|v| rate - v),
        );
        put(row, "diff_value_diff", Some(balance_value - stock_value));

        let maintains_queue = !check.moving_average
            && text(row, "serial_and_batch_bundle").is_empty()
            && text(row, "serial_no").is_empty()
            && !batchwise;
        if !maintains_queue {
            previous_queue_value = None;
            continue;
        }
        let (queue_qty, queue_value) = queue_totals(row);
        let queue_rate = (queue_qty != 0.0).then_some(queue_value / queue_qty);
        put(row, "fifo_queue_qty", Some(queue_qty));
        put(row, "fifo_stock_value", Some(queue_value));
        put(row, "fifo_valuation_rate", queue_rate);
        put(row, "fifo_qty_diff", Some(after - queue_qty));
        put(row, "fifo_value_diff", Some(stock_value - queue_value));
        put(
            row,
            "fifo_valuation_diff",
            queue_rate.filter(|v| *v != 0.0).map(|v| rate - v),
        );
        if let Some(previous) = previous_queue_value {
            let change = rounded(queue_value, check.currency_precision, check.rounding)
                - rounded(previous, check.currency_precision, check.rounding);
            put(row, "fifo_stock_diff", Some(change));
            put(row, "fifo_difference_diff", Some(change - difference));
        }
        previous_queue_value = Some(queue_value);
    }
}

/// `is_sle_has_correct_data`.
pub fn is_correct(row: &Row, check: &Check) -> bool {
    let qty = |key| rounded(num(row, key), check.float_precision, check.rounding) == 0.0;
    let money = |key| rounded(num(row, key), check.currency_precision, check.rounding) == 0.0;
    let limit = 1.0 / 10f64.powi(i32::try_from(check.currency_precision).unwrap_or(2));
    qty("difference_in_qty")
        && money("diff_value_diff")
        && qty("fifo_qty_diff")
        && money("fifo_value_diff")
        && money("fifo_difference_diff")
        && (num(row, "valuation_diff") * num(row, "qty_after_transaction")).abs() < limit
}

fn sort_ledger(rows: &mut [Row]) {
    rows.sort_by(|a, b| {
        (text(a, "posting_datetime"), text(a, "creation"))
            .cmp(&(text(b, "posting_datetime"), text(b, "creation")))
    });
}

fn result(columns: &[(&str, &str, &str, Option<&str>)], rows: Vec<Row>) -> ReportResult {
    let columns: Vec<Column> = columns
        .iter()
        .map(|(name, label, kind, options)| column(name, label, kind, *options, 130))
        .collect();
    ReportResult {
        columns,
        result: rows,
        ..ReportResult::default()
    }
}

/// Baris ledger satu item-gudang dengan kolom invariant, beserta aturan ceknya.
pub(crate) fn checked_ledger(
    ctx: &mut Ctx<'_>,
    item: &str,
    warehouse: &str,
    from: Option<&str>,
) -> Result<(Vec<Row>, Check)> {
    let filters = [
        ("item_code", Value::from(item)),
        ("warehouse", Value::from(warehouse)),
        ("is_cancelled", Value::from(0)),
    ];
    let mut rows = ctx.store.find("Stock Ledger Entry", &filters)?;
    sort_ledger(&mut rows);
    // saldo sebelum `from` menjadi saldo awal pemeriksaan
    let mut opening = (0.0, 0.0);
    if let Some(from) = from {
        let split = rows.partition_point(|r| text(r, "posting_datetime") < from);
        if let Some(last) = rows.drain(..split).next_back() {
            opening = (num(&last, "qty_after_transaction"), num(&last, "stock_value"));
        }
    }
    let company = store::get(ctx.store, "Warehouse", warehouse)?
        .map(|w| text(&w, "company").to_string())
        .unwrap_or_default();
    let precision = Precision::of(ctx);
    let mut check = Check {
        moving_average: valuation_method(ctx, item, &company)? == ValuationMethod::MovingAverage,
        float_precision: precision.float_precision(),
        currency_precision: precision.currency_precision(),
        rounding: ctx.numbers.rounding,
        ..Check::default()
    };
    for row in &rows {
        let batch = text(row, "batch_no");
        if !batch.is_empty() {
            let found = store::get(ctx.store, "Batch", batch)?;
            check.batchwise.insert(
                batch.to_string(),
                found.is_some_and(|b| flag(&b, "use_batchwise_valuation")),
            );
        }
        let detail = text(row, "voucher_detail_no");
        if sets_balance(row) && ctx.registry.has("Stock Reconciliation Item") {
            if let Some(found) = store::get(ctx.store, "Stock Reconciliation Item", detail)? {
                check.reco_qty.insert(detail.to_string(), num(&found, "qty"));
            }
        }
    }
    add_invariant_fields(&mut rows, opening, &check);
    Ok((rows, check))
}

const INVARIANT_COLUMNS: &[(&str, &str, &str, Option<&str>)] = &[
    ("name", "Stock Ledger Entry", "Link", Some("Stock Ledger Entry")),
    ("posting_date", "Posting Date", "Data", None),
    ("posting_time", "Posting Time", "Data", None),
    ("creation", "Creation", "Data", None),
    ("voucher_type", "Voucher Type", "Link", Some("DocType")),
    ("voucher_no", "Voucher No", "Dynamic Link", Some("voucher_type")),
    ("batch_no", "Batch", "Link", Some("Batch")),
    (
        "serial_and_batch_bundle",
        "Serial and Batch Bundle",
        "Link",
        Some("Serial and Batch Bundle"),
    ),
    ("use_batchwise_valuation", "Batchwise Valuation", "Check", None),
    ("actual_qty", "Qty Change", "Float", None),
    ("incoming_rate", "Incoming Rate", "Float", None),
    ("consumption_rate", "Consumption Rate", "Float", None),
    (
        "qty_after_transaction",
        "(A) Qty After Transaction",
        "Float",
        None,
    ),
    (
        "expected_qty_after_transaction",
        "(B) Expected Qty After Transaction",
        "Float",
        None,
    ),
    ("difference_in_qty", "A - B", "Float", None),
    ("stock_queue", "FIFO/LIFO Queue", "Data", None),
    ("fifo_queue_qty", "(C) Total Qty in Queue", "Float", None),
    ("fifo_qty_diff", "A - C", "Float", None),
    ("stock_value", "(D) Balance Stock Value", "Float", None),
    (
        "fifo_stock_value",
        "(E) Balance Stock Value in Queue",
        "Float",
        None,
    ),
    ("fifo_value_diff", "D - E", "Float", None),
    (
        "stock_value_difference",
        "(F) Change in Stock Value",
        "Float",
        None,
    ),
    (
        "stock_value_from_diff",
        "(G) Sum of Change in Stock Value",
        "Float",
        None,
    ),
    ("diff_value_diff", "G - D", "Float", None),
    (
        "fifo_stock_diff",
        "(H) Change in Stock Value (FIFO Queue)",
        "Float",
        None,
    ),
    ("fifo_difference_diff", "H - F", "Float", None),
    ("valuation_rate", "(I) Valuation Rate", "Float", None),
    (
        "fifo_valuation_rate",
        "(J) Valuation Rate as per FIFO",
        "Float",
        None,
    ),
    ("fifo_valuation_diff", "I - J", "Float", None),
    (
        "balance_value_by_qty",
        "(K) Valuation = Value (D) / Qty (A)",
        "Float",
        None,
    ),
    ("valuation_diff", "I - K", "Float", None),
];

fn invariant_check(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let (Some(item), Some(warehouse)) = (filter(filters, "item_code"), filter(filters, "warehouse")) else {
        return Err(Error::validation("Item and Warehouse are required"));
    };
    let (mut rows, check) = checked_ledger(ctx, item, warehouse, None)?;
    if filters
        .get("show_incorrect_entries")
        .is_some_and(|v| cint(v, 0) != 0)
    {
        match rows.iter().position(|r| !is_correct(r, &check)) {
            Some(first) => drop(rows.drain(..first.saturating_sub(1))),
            None => rows.clear(),
        }
    }
    Ok(result(INVARIANT_COLUMNS, rows))
}

/// `has_difference`.
fn differs(row: &Row, check: &Check, kind: &str) -> bool {
    let qty = |key| rounded(num(row, key), check.float_precision, check.rounding);
    let money = |key| rounded(num(row, key), check.currency_precision, check.rounding);
    let pick = |a: f64, b: f64| if a == 0.0 { b } else { a };
    let mut qty_diff = qty("difference_in_qty");
    let mut value_diff = money("diff_value_diff");
    let mut rate_diff = money("valuation_diff");
    if !check.moving_average {
        value_diff = pick(
            value_diff,
            pick(money("fifo_value_diff"), money("fifo_difference_diff")),
        );
        qty_diff = pick(qty_diff, qty("fifo_qty_diff"));
        rate_diff = pick(rate_diff, money("fifo_valuation_diff"));
    }
    match kind {
        "Qty" => qty_diff != 0.0,
        "Value" => value_diff != 0.0,
        "Valuation" => rate_diff != 0.0,
        _ => qty_diff != 0.0 || value_diff != 0.0 || rate_diff != 0.0,
    }
}

fn variance(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let company = filter(filters, "company").unwrap_or("");
    let item_filter = filter(filters, "item_code");
    let wanted = list(filters, "warehouse");
    let disabled = filters.get("include_disabled").is_some_and(|v| cint(v, 0) != 0);
    let kind = filter(filters, "difference_in").unwrap_or("");
    let warehouses = ctx.store.find("Warehouse", &[])?;
    let items = ctx.store.find("Item", &[])?;
    let mut rows = Vec::new();
    for bin in ctx.store.find("Bin", &[])? {
        let (code, warehouse) = (text(&bin, "item_code"), text(&bin, "warehouse"));
        let (Some(item), Some(found)) = (
            items.iter().find(|i| text(i, "name") == code),
            warehouses.iter().find(|w| text(w, "name") == warehouse),
        ) else {
            continue;
        };
        let skipped = !flag(item, "is_stock_item")
            || flag(found, "is_group")
            || text(found, "company") != company
            || item_filter.is_some_and(|i| i != code)
            || !(wanted.is_empty() || wanted.iter().any(|w| w == warehouse))
            || (!disabled && (flag(item, "disabled") || flag(found, "disabled")));
        if skipped {
            continue;
        }
        let (ledger, check) = checked_ledger(ctx, code, warehouse, None)?;
        if let Some(mut row) = ledger.into_iter().find(|r| differs(r, &check, kind)) {
            let mut method = text(item, "valuation_method").to_string();
            if method.is_empty() {
                method = store::get(ctx.store, "Company", company)?
                    .map(|c| text(&c, "valuation_method").to_string())
                    .unwrap_or_default();
            }
            row.insert("item_code".to_string(), code.into());
            row.insert("warehouse".to_string(), warehouse.into());
            row.insert("valuation_method".to_string(), method.into());
            rows.push(row);
        }
    }
    let mut columns: Vec<(&str, &str, &str, Option<&str>)> = INVARIANT_COLUMNS.to_vec();
    columns.splice(
        4..4,
        [
            ("item_code", "Item", "Link", Some("Item")),
            ("warehouse", "Warehouse", "Link", Some("Warehouse")),
            ("valuation_method", "Valuation Method", "Data", None),
        ],
    );
    Ok(result(&columns, rows))
}

fn incorrect_balance(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let mut ledger = ctx
        .store
        .find("Stock Ledger Entry", &[("is_cancelled", Value::from(0))])?;
    for field in ["warehouse", "item_code", "company"] {
        let values = list(filters, field);
        if !values.is_empty() {
            ledger.retain(|r| values.iter().any(|v| v == text(r, field)));
        }
    }
    ledger.sort_by(|a, b| {
        (
            text(a, "posting_date"),
            text(a, "posting_time"),
            text(a, "creation"),
        )
            .cmp(&(
                text(b, "posting_date"),
                text(b, "posting_time"),
                text(b, "creation"),
            ))
    });
    let precision = Precision::of(ctx);
    let mut groups: Vec<((String, String), Vec<Row>)> = Vec::new();
    for row in ledger {
        let key = (
            text(&row, "item_code").to_string(),
            text(&row, "warehouse").to_string(),
        );
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, rows)) => rows.push(row),
            None => groups.push((key, vec![row])),
        }
    }
    let mut out = Vec::new();
    for (_, rows) in groups {
        let mut balance = 0.0;
        for mut row in rows {
            let actual = num(&row, "actual_qty");
            let after = num(&row, "qty_after_transaction");
            balance += actual;
            if text(&row, "voucher_type") == "Stock Reconciliation"
                && text(&row, "batch_no").is_empty()
                && !flag(&row, "is_adjustment_entry")
            {
                balance = after;
                let detail = text(&row, "voucher_detail_no").to_string();
                if actual == 0.0 && ctx.registry.has("Stock Reconciliation Item") {
                    if let Some(found) = store::get(ctx.store, "Stock Reconciliation Item", &detail)? {
                        balance = num(&found, "qty");
                    }
                }
            }
            let difference = precision.qty(balance - after).abs();
            if difference != 0.0 {
                put(&mut row, "expected_balance_qty", Some(balance));
                put(&mut row, "differnce", Some(difference));
                out.push(row);
                out.push(Row::new());
                break;
            }
        }
    }
    Ok(result(
        &[
            ("name", "Id", "Link", Some("Stock Ledger Entry")),
            ("posting_date", "Posting Date", "Date", None),
            ("voucher_type", "Voucher Type", "Link", Some("DocType")),
            ("voucher_no", "Voucher No", "Dynamic Link", Some("voucher_type")),
            ("item_code", "Item Code", "Link", Some("Item")),
            ("warehouse", "Warehouse", "Link", Some("Warehouse")),
            ("expected_balance_qty", "Expected Balance Qty", "Float", None),
            ("qty_after_transaction", "Actual Balance Qty", "Float", None),
            ("differnce", "Difference", "Float", None),
        ],
        out,
    ))
}

fn require_perpetual<'f>(ctx: &mut Ctx<'_>, filters: &'f Row) -> Result<&'f str> {
    let company = filter(filters, "company").unwrap_or("");
    let enabled =
        store::get(ctx.store, "Company", company)?.is_some_and(|c| flag(&c, "enable_perpetual_inventory"));
    if !enabled {
        return Err(Error::validation(format!(
            "Perpetual inventory required for the company {company} to view this report."
        )));
    }
    Ok(company)
}

/// Akun persediaan company (bertipe Stock, bukan grup).
fn stock_accounts(ctx: &mut Ctx<'_>, company: &str) -> Result<Vec<String>> {
    let filters = [
        ("account_type", Value::from("Stock")),
        ("is_group", Value::from(0)),
        ("company", Value::from(company)),
    ];
    Ok(ctx
        .store
        .find("Account", &filters)?
        .iter()
        .map(|a| text(a, "name").to_string())
        .collect())
}

/// Gudang yang memakai `account`; `None` bila company hanya punya satu akun persediaan.
fn account_warehouses(ctx: &mut Ctx<'_>, company: &str, account: &str) -> Result<Option<HashSet<String>>> {
    if stock_accounts(ctx, company)?.len() <= 1 {
        return Ok(None);
    }
    let filters = [("company", Value::from(company)), ("is_group", Value::from(0))];
    let mut found = HashSet::new();
    for warehouse in ctx.store.find("Warehouse", &filters)? {
        let name = text(&warehouse, "name").to_string();
        let row = Value::Object(warehouse);
        let owner = erp_transactions::stock_gl::get_warehouse_account(ctx, &row, None, false)?;
        if owner.as_deref() == Some(account) {
            found.insert(name);
        }
    }
    Ok(Some(found))
}

fn incorrect_stock_value(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let company = require_perpetual(ctx, filters)?;
    let Some(account) = filter(filters, "account") else {
        return Err(Error::validation(
            "Select the stock Account to compare with the stock value",
        ));
    };
    let warehouses = account_warehouses(ctx, company, account)?;
    let query = [
        ("company", Value::from(company)),
        ("is_cancelled", Value::from(0)),
    ];
    let mut ledger = ctx.store.find("Stock Ledger Entry", &query)?;
    sort_ledger(&mut ledger);
    // tanpa From Date, mulai dari entri pertama: selisih sebelum tanggal tidak sinkron selalu nol
    let from = filter(filters, "from_date").unwrap_or("");
    let mut running: HashMap<(String, String), f64> = HashMap::new();
    let mut out = Vec::new();
    for mut row in ledger {
        let key = (
            text(&row, "item_code").to_string(),
            text(&row, "warehouse").to_string(),
        );
        let change = num(&row, "stock_value_difference");
        if text(&row, "posting_date") < from {
            *running.entry(key).or_default() += change;
            continue;
        }
        if warehouses.as_ref().is_some_and(|w| !w.contains(&key.1)) {
            continue;
        }
        let balance = running.entry(key).or_default();
        let expected = *balance + change;
        *balance = expected;
        let difference = (num(&row, "stock_value") - expected).abs();
        if difference > 0.1 {
            put(&mut row, "difference_value", Some(difference));
            put(&mut row, "expected_stock_value", Some(expected));
            out.push(row);
        }
    }
    Ok(result(
        &[
            ("name", "Stock Ledger ID", "Link", Some("Stock Ledger Entry")),
            ("posting_date", "Posting Date", "Date", None),
            ("posting_time", "Posting Time", "Time", None),
            ("voucher_type", "Voucher Type", "Link", Some("DocType")),
            ("voucher_no", "Voucher No", "Dynamic Link", Some("voucher_type")),
            ("item_code", "Item Code", "Link", Some("Item")),
            ("warehouse", "Warehouse", "Link", Some("Warehouse")),
            ("expected_stock_value", "Expected Stock Value", "Currency", None),
            ("stock_value", "Stock Value", "Currency", None),
            ("difference_value", "Difference Value", "Currency", None),
        ],
        out,
    ))
}

/// Total per voucher: `(tanggal, jam, nama terakhir, jumlah)`.
type Vouchers = Vec<((String, String), (String, String, String, f64))>;

fn add_voucher(totals: &mut Vouchers, row: &Row, amount: f64) {
    let key = (
        text(row, "voucher_type").to_string(),
        text(row, "voucher_no").to_string(),
    );
    match totals.iter_mut().find(|(k, _)| *k == key) {
        Some((_, total)) => total.3 += amount,
        None => totals.push((
            key,
            (
                text(row, "posting_date").to_string(),
                text(row, "posting_time").to_string(),
                text(row, "name").to_string(),
                amount,
            ),
        )),
    }
}

fn value_comparison(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let company = require_perpetual(ctx, filters)?;
    let as_on = filter(filters, "as_on_date")
        .map_or_else(|| ctx.now().date().format("%Y-%m-%d").to_string(), str::to_string);
    let from = filter(filters, "from_date").unwrap_or("");
    if from > as_on.as_str() {
        return Err(Error::validation("From Date cannot be after As On Date"));
    }
    let account = filter(filters, "account");
    let warehouses = match account {
        Some(account) => account_warehouses(ctx, company, account)?,
        None => None,
    };
    let accounts = match account {
        Some(account) => vec![account.to_string()],
        None => stock_accounts(ctx, company)?,
    };
    let query = [
        ("company", Value::from(company)),
        ("is_cancelled", Value::from(0)),
    ];
    let in_range = |row: &Row| {
        let date = text(row, "posting_date");
        date >= from && date <= as_on.as_str()
    };
    let mut stock = Vouchers::new();
    let mut ledger = ctx.store.find("Stock Ledger Entry", &query)?;
    sort_ledger(&mut ledger);
    for row in ledger.iter().filter(|r| in_range(r)) {
        if warehouses
            .as_ref()
            .is_none_or(|w| w.contains(text(row, "warehouse")))
        {
            add_voucher(&mut stock, row, num(row, "stock_value_difference"));
        }
    }
    let mut books = Vouchers::new();
    let mut entries = ctx.store.find("GL Entry", &query)?;
    entries.sort_by(|a, b| text(a, "posting_date").cmp(text(b, "posting_date")));
    for row in entries.iter().filter(|r| in_range(r)) {
        if accounts.iter().any(|a| a == text(row, "account")) {
            let amount = num(row, "debit_in_account_currency") - num(row, "credit_in_account_currency");
            add_voucher(&mut books, row, amount);
        }
    }
    let mut book: BTreeMap<(String, String), f64> = books.iter().map(|(k, v)| (k.clone(), v.3)).collect();
    let row = |key: &(String, String), total: &(String, String, String, f64), kind: &str| {
        Row::from_iter([
            ("name".to_string(), total.2.clone().into()),
            ("ledger_type".to_string(), kind.into()),
            ("voucher_type".to_string(), key.0.clone().into()),
            ("voucher_no".to_string(), key.1.clone().into()),
            ("posting_date".to_string(), total.0.clone().into()),
            ("posting_time".to_string(), total.1.clone().into()),
        ])
    };
    let mut out = Vec::new();
    for (key, total) in &stock {
        let accounted = book.remove(key).unwrap_or(0.0);
        let difference = total.3 - accounted;
        if difference.abs() > 0.1 {
            let mut found = row(key, total, "Stock Ledger Entry");
            put(&mut found, "stock_value", Some(total.3));
            put(&mut found, "account_value", Some(accounted));
            put(&mut found, "difference_value", Some(difference));
            out.push(found);
        }
    }
    for (key, total) in &books {
        if book.contains_key(key) {
            let mut found = row(key, total, "GL Entry");
            put(&mut found, "stock_value", Some(0.0));
            put(&mut found, "account_value", Some(total.3));
            put(&mut found, "difference_value", Some(-total.3));
            out.push(found);
        }
    }
    let mut report = result(
        &[
            ("name", "Stock Ledger ID", "Dynamic Link", Some("ledger_type")),
            ("ledger_type", "Ledger Type", "Link", Some("DocType")),
            ("posting_date", "Posting Date", "Date", None),
            ("posting_time", "Posting Time", "Time", None),
            ("voucher_type", "Voucher Type", "Link", Some("DocType")),
            ("voucher_no", "Voucher No", "Dynamic Link", Some("voucher_type")),
            ("stock_value", "Stock Value", "Currency", None),
            ("account_value", "Account Value", "Currency", None),
            ("difference_value", "Difference Value", "Currency", None),
        ],
        out,
    );
    report.add_total_row = true;
    Ok(report)
}

/// Nilai yang diizinkan User Permission untuk field Link Stock Ledger Entry.
fn permitted_values(ctx: &mut Ctx<'_>) -> Result<Vec<(&'static str, Vec<String>)>> {
    let rules = permissions::user_permissions(ctx)?;
    Ok([
        ("company", "Company"),
        ("item_code", "Item"),
        ("warehouse", "Warehouse"),
    ]
    .into_iter()
    .filter_map(|(field, doctype)| {
        let values: Vec<String> = rules
            .get(doctype)?
            .iter()
            .filter(|r| r.applicable_for.is_empty() || r.applicable_for == "Stock Ledger Entry")
            .map(|r| r.doc.clone())
            .collect();
        (!values.is_empty()).then_some((field, values))
    })
    .collect())
}

fn cancelled_vouchers(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let Some(company) = filter(filters, "company") else {
        return Err(Error::validation("Please select a Company"));
    };
    let allowed = permitted_values(ctx)?;
    if allowed
        .iter()
        .any(|(field, values)| *field == "company" && !values.iter().any(|v| v == company))
    {
        return Err(Error::PermissionDenied(format!(
            "You are not permitted to access Company {company}"
        )));
    }
    let query = [("is_cancelled", Value::from(0))];
    let mut ledger = ctx.store.find("Stock Ledger Entry", &query)?;
    ledger.retain(|r| {
        let date = text(r, "posting_date");
        ["company", "item_code", "warehouse", "voucher_type"]
            .iter()
            .all(|f| filter(filters, f).is_none_or(|v| v == text(r, f)))
            && filter(filters, "from_date").is_none_or(|d| date >= d)
            && filter(filters, "to_date").is_none_or(|d| date <= d)
            && allowed.iter().all(|(field, values)| {
                text(r, field).is_empty() || values.iter().any(|v| v == text(r, field))
            })
    });
    ledger.sort_by(|a, b| {
        (text(a, "posting_date"), text(a, "voucher_no"))
            .cmp(&(text(b, "posting_date"), text(b, "voucher_no")))
    });
    let mut cancelled: HashMap<(String, String), bool> = HashMap::new();
    let mut out = Vec::new();
    for mut row in ledger {
        let key = (
            text(&row, "voucher_type").to_string(),
            text(&row, "voucher_no").to_string(),
        );
        let is_cancelled = match cancelled.get(&key) {
            Some(found) => *found,
            None => {
                let found = ctx.registry.has(&key.0)
                    && store::get(ctx.store, &key.0, &key.1)?
                        .is_some_and(|v| v.get("docstatus").map_or(0, |d| cint(d, 0)) == 2);
                cancelled.insert(key.clone(), found);
                found
            }
        };
        if !is_cancelled {
            continue;
        }
        let bundles = [
            ("voucher_type", Value::from(key.0.as_str())),
            ("voucher_no", Value::from(key.1.as_str())),
            ("voucher_detail_no", Value::from(text(&row, "voucher_detail_no"))),
            ("item_code", Value::from(text(&row, "item_code"))),
            ("warehouse", Value::from(text(&row, "warehouse"))),
            ("docstatus", Value::from(1)),
        ];
        let bundle = if ctx.registry.has("Serial and Batch Bundle") {
            ctx.store
                .find("Serial and Batch Bundle", &bundles)?
                .first()
                .map(|b| text(b, "name").to_string())
        } else {
            None
        };
        row.insert(
            "serial_and_batch_bundle".to_string(),
            bundle.map_or(Value::Null, Value::from),
        );
        out.push(row);
    }
    Ok(result(
        &[
            ("name", "Stock Ledger Entry", "Link", Some("Stock Ledger Entry")),
            ("voucher_type", "Voucher Type", "Link", Some("DocType")),
            ("voucher_no", "Voucher No", "Dynamic Link", Some("voucher_type")),
            ("posting_date", "Posting Date", "Date", None),
            ("item_code", "Item Code", "Link", Some("Item")),
            ("warehouse", "Warehouse", "Link", Some("Warehouse")),
            ("actual_qty", "Qty", "Float", None),
            (
                "stock_value_difference",
                "Stock Value Difference",
                "Currency",
                None,
            ),
            (
                "serial_and_batch_bundle",
                "Uncancelled Serial and Batch Bundle",
                "Link",
                Some("Serial and Batch Bundle"),
            ),
        ],
        out,
    ))
}

const fn report(
    name: &'static str,
    roles: &'static [&'static str],
    add_total_row: bool,
    execute: fn(&mut Ctx<'_>, &Row) -> Result<ReportResult>,
) -> Report {
    Report {
        name,
        ref_doctype: "Stock Ledger Entry",
        roles,
        add_total_row,
        execute,
    }
}

/// Semua laporan di berkas ini.
pub const REPORTS: [Report; 6] = [
    report(
        "Stock Ledger Invariant Check",
        &["System Manager"],
        false,
        invariant_check,
    ),
    report("Stock Ledger Variance", &[], false, variance),
    report(
        "Incorrect Balance Qty After Transaction",
        &["Stock User", "Stock Manager", "Purchase User"],
        false,
        incorrect_balance,
    ),
    report(
        "Incorrect Stock Value Report",
        &["Stock User", "Accounts Manager"],
        false,
        incorrect_stock_value,
    ),
    report(
        "Stock and Account Value Comparison",
        &["Stock User", "Accounts Manager"],
        true,
        value_comparison,
    ),
    report(
        "Stock Ledger Entries of Cancelled Vouchers",
        &["Stock Manager", "System Manager"],
        false,
        cancelled_vouchers,
    ),
];
