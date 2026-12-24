//! Laporan pemeriksaan serial/batch: Incorrect Serial No Valuation (STK-07-013) dan Incorrect Serial and Batch
//! Bundle (STK-07-014) beserta perbaikannya (`fix_sabb_entries`, STK-09-048).

use std::collections::{HashMap, HashSet};

use erp_stock_core::batch::serial_nos;
use erp_stock_core::bundle;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::method::Method;
use frappe_core::permissions::{self, Perm};
use frappe_core::report::{Report, ReportResult};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Registry, Result};

use super::inventory::{result, row};
use super::serial_batch::add_number_labels;
use super::{column, date_range, filter, flag, json_number, list, number, text};

/// Laporan di berkas ini.
pub const REPORTS: [Report; 2] = [
    Report {
        name: "Incorrect Serial No Valuation",
        ref_doctype: "Stock Ledger Entry",
        roles: &["Stock User", "Accounts Manager", "Accounts User", "Stock Manager"],
        add_total_row: false,
        execute: incorrect_valuation,
    },
    Report {
        name: "Incorrect Serial and Batch Bundle",
        ref_doctype: "Serial and Batch Bundle",
        roles: &[
            "Stock User",
            "Purchase Manager",
            "Delivery Manager",
            "System Manager",
            "Delivery User",
            "Manufacturing User",
            "Purchase User",
            "Stock Manager",
            "Manufacturing Manager",
            "Maintenance User",
        ],
        add_total_row: false,
        execute: incorrect_bundles,
    },
];

/// Pergerakan satu nomor seri pada satu entri ledger.
#[derive(Debug, Clone)]
struct Movement {
    entry: Row,
    qty: Decimal,
    rate: Decimal,
}

/// Nomor seri sebuah entri beserta qty dan rate-nya (positif masuk, negatif keluar).
fn movements(ctx: &mut Ctx<'_>, entry: &Row) -> Result<Vec<(String, Decimal, Decimal)>> {
    let package = text(entry, "serial_and_batch_bundle");
    if !package.is_empty() {
        return Ok(bundle::entries_of(ctx, package)?
            .iter()
            .filter(|l| !text(l, "serial_no").is_empty())
            .map(|l| {
                let qty = number(l, "qty");
                let rate = number(l, "incoming_rate");
                let rate = if qty > Decimal::ZERO { rate } else { -rate };
                (text(l, "serial_no").to_string(), qty, rate)
            })
            .collect());
    }
    let actual = number(entry, "actual_qty");
    let sign = if actual > Decimal::ZERO {
        Decimal::ONE
    } else {
        -Decimal::ONE
    };
    let rate = if actual.is_zero() {
        Decimal::ZERO
    } else {
        number(entry, "stock_value_difference") / actual
    };
    Ok(serial_nos(text(entry, "serial_no"))
        .into_iter()
        .map(|serial| (serial, sign, rate * sign))
        .collect())
}

fn incorrect_valuation(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    let period = match (filter(filters, "from_date"), filter(filters, "to_date")) {
        (Some(_), Some(_)) => Some(date_range(filters)?),
        _ => None,
    };
    let from = filter(filters, "from_date");
    let to = filter(filters, "to_date");
    let mut entries = ctx
        .store
        .find("Stock Ledger Entry", &[("is_cancelled", Value::from(0))])?;
    entries.retain(|e| !(text(e, "serial_no").is_empty() && text(e, "serial_and_batch_bundle").is_empty()));
    // tanpa filter item: hanya item yang bergerak dalam periode
    let items: Option<HashSet<String>> = match (filter(filters, "item_code"), period) {
        (Some(code), _) => Some(HashSet::from([code.to_string()])),
        (None, Some((from, to))) => Some(
            entries
                .iter()
                .filter(|e| text(e, "posting_date") >= from && text(e, "posting_date") <= to)
                .map(|e| text(e, "item_code").to_string())
                .collect(),
        ),
        (None, None) => None,
    };
    entries.retain(|e| {
        items.as_ref().is_none_or(|i| i.contains(text(e, "item_code")))
            && to.is_none_or(|t| text(e, "posting_date") <= t)
    });
    entries.sort_by(|a, b| {
        ["posting_datetime", "creation", "name"]
            .map(|k| text(a, k))
            .cmp(&["posting_datetime", "creation", "name"].map(|k| text(b, k)))
    });

    let mut order: Vec<String> = Vec::new();
    let mut serials: HashMap<String, Vec<Movement>> = HashMap::new();
    for entry in entries {
        for (serial, qty, rate) in movements(ctx, &entry)? {
            if !serials.contains_key(&serial) {
                order.push(serial.clone());
            }
            serials.entry(serial).or_default().push(Movement {
                entry: entry.clone(),
                qty,
                rate,
            });
        }
    }

    let total_row = |label: &str, qty: Decimal, rate: Decimal| {
        row(vec![
            ("qty", json_number(qty)),
            ("valuation_rate", json_number(rate)),
            ("total_label", Value::from(label)),
        ])
    };
    let mut data = Vec::new();
    let (mut balance_qty, mut balance_rate) = (Decimal::ZERO, Decimal::ZERO);
    for serial in &order {
        let Some(found) = serials.get(serial) else {
            continue;
        };
        let (mut qty, mut rate) = (Decimal::ZERO, Decimal::ZERO);
        let mut incorrect = false;
        for movement in found {
            qty += movement.qty;
            rate += movement.rate;
            if from.is_some_and(|f| text(&movement.entry, "posting_date") < f) {
                continue;
            }
            // stok habis tapi masih bernilai, atau stok negatif
            if (qty.is_zero() && !rate.round_dp(9).is_zero()) || qty < Decimal::ZERO {
                incorrect = true;
            }
        }
        if !incorrect {
            continue;
        }
        for movement in found {
            if from.is_some_and(|f| text(&movement.entry, "posting_date") < f) {
                continue;
            }
            let get = |key: &str| movement.entry.get(key).cloned().unwrap_or(Value::Null);
            let mut line = Row::new();
            for key in [
                "company",
                "name",
                "posting_date",
                "posting_time",
                "voucher_type",
                "voucher_no",
                "item_code",
                "warehouse",
            ] {
                line.insert(key.into(), get(key));
            }
            line.insert("serial_no".into(), Value::from(serial.as_str()));
            line.insert("qty".into(), json_number(movement.qty));
            line.insert("valuation_rate".into(), json_number(movement.rate.round_dp(9)));
            data.push(line);
        }
        balance_qty += qty;
        balance_rate += rate;
        if qty.is_zero() && rate.round_dp(9).is_zero() {
            continue;
        }
        data.push(total_row("Total", qty, rate.round_dp(9)));
        data.push(Row::new());
    }
    data.push(total_row("Balance", balance_qty, balance_rate.round_dp(9)));

    let mut columns = vec![
        column("company", "Company", "Link", Some("Company"), 120),
        column("name", "Id", "Link", Some("Stock Ledger Entry"), 120),
        column("posting_date", "Posting Date", "Date", None, 90),
        column("posting_time", "Posting Time", "Time", None, 90),
        column("voucher_type", "Voucher Type", "Link", Some("DocType"), 100),
        column(
            "voucher_no",
            "Voucher No",
            "Dynamic Link",
            Some("voucher_type"),
            110,
        ),
        column("item_code", "Item Code", "Link", Some("Item"), 120),
        column("warehouse", "Warehouse", "Link", Some("Warehouse"), 120),
        column("serial_no", "Serial No", "Link", Some("Serial No"), 100),
        column("qty", "Qty", "Float", None, 80),
        column(
            "valuation_rate",
            "Valuation Rate (In / Out)",
            "Currency",
            None,
            110,
        ),
    ];
    add_number_labels(
        ctx,
        &mut columns,
        &mut data,
        &[("serial_no", "Serial No", "serial_no", false)],
    )?;
    for line in &mut data {
        if let Some(label) = line.get("total_label").cloned() {
            line.insert("serial_no_number".into(), label);
        }
    }
    Ok(result(columns, data))
}

/// Filter laporan: setiap filter adalah field bundle (nilai tunggal atau daftar).
fn matches(filters: &Row, bundle: &Row) -> bool {
    [
        "company",
        "voucher_type",
        "voucher_no",
        "item_code",
        "warehouse",
        "name",
    ]
    .iter()
    .all(|key| {
        let wanted = list(filters, key);
        wanted.is_empty() || wanted.iter().any(|w| w == text(bundle, key))
    })
}

/// Bundle yang punya Stock Ledger Entry, dan yang punya entri aktif.
fn linked(ctx: &mut Ctx<'_>) -> Result<(HashSet<String>, HashSet<String>)> {
    let mut any = HashSet::new();
    let mut active = HashSet::new();
    for entry in ctx.store.find("Stock Ledger Entry", &[])? {
        let package = text(&entry, "serial_and_batch_bundle");
        if package.is_empty() {
            continue;
        }
        any.insert(package.to_string());
        if !flag(&entry, "is_cancelled") {
            active.insert(package.to_string());
        }
    }
    Ok((any, active))
}

fn pending_pos_invoice(ctx: &mut Ctx<'_>, bundle: &Row) -> Result<bool> {
    if text(bundle, "voucher_type") != "POS Invoice" || !ctx.registry.has("POS Invoice") {
        return Ok(false);
    }
    Ok(store::get(ctx.store, "POS Invoice", text(bundle, "voucher_no"))?
        .is_some_and(|i| number(&i, "docstatus") == Decimal::ONE))
}

fn incorrect_bundles(ctx: &mut Ctx<'_>, filters: &Row) -> Result<ReportResult> {
    const IGNORED: [&str; 4] = [
        "Installation Note",
        "Job Card",
        "Maintenance Schedule",
        "Pick List",
    ];
    let (any, active) = linked(ctx)?;
    let mut unlinked = Vec::new();
    let mut cancelled = Vec::new();
    for package in ctx.store.find("Serial and Batch Bundle", &[])? {
        if !matches(filters, &package) {
            continue;
        }
        let name = text(&package, "name");
        let docstatus = number(&package, "docstatus");
        if docstatus == Decimal::ONE
            && !flag(&package, "is_cancelled")
            && !any.contains(name)
            && !IGNORED.contains(&text(&package, "voucher_type"))
            && !pending_pos_invoice(ctx, &package)?
        {
            unlinked.push(package);
        } else if docstatus == Decimal::TWO && flag(&package, "is_cancelled") && active.contains(name) {
            cancelled.push(package);
        }
    }
    let data = unlinked
        .into_iter()
        .chain(cancelled)
        .map(|package| {
            [
                "name",
                "voucher_type",
                "voucher_no",
                "voucher_detail_no",
                "is_cancelled",
            ]
            .into_iter()
            .map(|key| (key.to_string(), package.get(key).cloned().unwrap_or(Value::Null)))
            .collect()
        })
        .collect();
    let columns = vec![
        column(
            "name",
            "Serial and Batch Bundle",
            "Link",
            Some("Serial and Batch Bundle"),
            200,
        ),
        column("voucher_type", "Voucher Type", "Link", Some("DocType"), 200),
        column(
            "voucher_no",
            "Voucher No",
            "Dynamic Link",
            Some("voucher_type"),
            200,
        ),
        column("voucher_detail_no", "Voucher Detail No", "Data", None, 200),
        column("is_cancelled", "Is Cancelled", "Check", None, 200),
    ];
    Ok(result(columns, data))
}

/// Argumen `fix_sabb_entries`: baris laporan yang dipilih (array atau teks JSON-nya).
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct FixArgs {
    selected_rows: Value,
}

fn set_bundle_docstatus(ctx: &mut Ctx<'_>, name: &str, docstatus: i64) -> Result<()> {
    store::set_value(
        ctx.store,
        "Serial and Batch Bundle",
        name,
        &[
            ("is_cancelled", Value::from(i64::from(docstatus == 2))),
            ("docstatus", Value::from(docstatus)),
        ],
    )?;
    for entry in bundle::entries_of(ctx, name)? {
        store::set_value(
            ctx.store,
            "Serial and Batch Entry",
            text(&entry, "name"),
            &[("docstatus", Value::from(docstatus))],
        )?;
    }
    Ok(())
}

/// `fix_sabb_entries`: batalkan bundle tanpa ledger, atau pulihkan bundle yang ledgernya masih aktif.
pub fn fix_sabb_entries(ctx: &mut Ctx<'_>, args: FixArgs) -> Result<Value> {
    if !permissions::has_permission(ctx, "Serial and Batch Bundle", Perm::Write, None)? {
        return Err(Error::PermissionDenied(
            "No permission for Serial and Batch Bundle".into(),
        ));
    }
    let rows = match args.selected_rows {
        Value::String(text) => serde_json::from_str(&text)?,
        other => other,
    };
    let (_, active) = linked(ctx)?;
    for selected in rows.as_array().into_iter().flatten() {
        let name = selected.get("name").and_then(Value::as_str).unwrap_or("");
        let Some(package) = store::get(ctx.store, "Serial and Batch Bundle", name)? else {
            return Err(Error::not_found("Serial and Batch Bundle", name));
        };
        if !permissions::has_permission(ctx, "Serial and Batch Bundle", Perm::Write, Some(&package))? {
            return Err(Error::PermissionDenied(format!(
                "No permission for Serial and Batch Bundle {name}"
            )));
        }
        let docstatus = number(&package, "docstatus");
        let cancelled = flag(&package, "is_cancelled");
        if docstatus == Decimal::ONE && !cancelled && !active.contains(name) {
            if !pending_pos_invoice(ctx, &package)? {
                set_bundle_docstatus(ctx, name, 2)?;
            }
        } else if docstatus == Decimal::TWO && cancelled && active.contains(name) {
            set_bundle_docstatus(ctx, name, 1)?;
        }
    }
    Ok(Value::Null)
}

/// Mendaftarkan endpoint laporan pemeriksaan.
pub fn register(reg: &mut Registry) -> &mut Registry {
    reg.whitelist(
        "erpnext.stock.report.incorrect_serial_and_batch_bundle.incorrect_serial_and_batch_bundle.fix_sabb_entries",
        Method::new(fix_sabb_entries),
    )
}
