//! Antrean Repost Item Valuation (STK-05-010, STK-08-001, 002) dan audit Stock Ledger mingguan
//! (STK-04-054, STK-08-005).
//!
//! Stock Ledger sudah menghitung ulang entri sesudahnya saat posting, jadi antrean ini dipakai untuk memperbaiki
//! saldo yang salah (dibuat pengguna atau audit). Belum: repost paralel, penggabungan antrean, email galat,
//! `recreate_stock_ledgers`, dan `recalculate_valuation_rate`.

use frappe_core::document;
use frappe_core::meta::chrono::{NaiveDate, NaiveTime};
use frappe_core::meta::serde::Deserialize;
use frappe_core::meta::serde_json::Value;
use frappe_core::method::Method;
use frappe_core::permissions::{self, Perm};
use frappe_core::scheduler::Frequency;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Registry, Result, single};

use erp_accounts_core::controllers::get_fiscal_year;
use erp_stock_core::RepostItemValuation;
use erp_stock_core::closing;
use erp_stock_core::ledger::{posting_datetime, repost_stock};

use crate::common::flag;
use crate::reports::integrity::{checked_ledger, is_correct};
use crate::reports::text;
use crate::repost::repost;

const DOCTYPE: &str = "Repost Item Valuation";
const BASE: &str = "erpnext.stock.doctype.repost_item_valuation.repost_item_valuation";
/// Job audit mingguan.
pub const AUDIT_JOB: &str = "erpnext.stock.stock_ledger_audit.audit_stock_ledger_entries";

fn set_status(ctx: &mut Ctx<'_>, name: &str, status: &str, error: Option<&str>) -> Result<()> {
    let mut values = vec![("status", Value::from(status))];
    if let Some(error) = error {
        values.push(("error_log", Value::from(error)));
    }
    store::set_value(ctx.store, DOCTYPE, name, &values)
}

/// Entri ledger aktif yang dihitung ulang oleh sebuah antrean.
fn targets(ctx: &mut Ctx<'_>, entry: &Row) -> Result<Vec<(String, String, String, String)>> {
    if text(entry, "based_on") != "Transaction" {
        let date = NaiveDate::parse_from_str(text(entry, "posting_date"), "%Y-%m-%d")
            .map_err(|_| Error::validation("Posting date is required"))?;
        let time = NaiveTime::parse_from_str(text(entry, "posting_time"), "%H:%M:%S%.f").unwrap_or_default();
        // tanpa pecahan nol, supaya entri pada waktu yang sama ikut terhitung
        let from = posting_datetime(date, Some(time))
            .format("%Y-%m-%d %H:%M:%S%.f")
            .to_string();
        return Ok(vec![(
            text(entry, "item_code").to_string(),
            text(entry, "warehouse").to_string(),
            text(entry, "company").to_string(),
            from,
        )]);
    }
    let filters = [
        ("voucher_type", Value::from(text(entry, "voucher_type"))),
        ("voucher_no", Value::from(text(entry, "voucher_no"))),
        ("is_cancelled", Value::from(0)),
    ];
    Ok(ctx
        .store
        .find("Stock Ledger Entry", &filters)?
        .iter()
        .map(|r| {
            (
                text(r, "item_code").to_string(),
                text(r, "warehouse").to_string(),
                text(r, "company").to_string(),
                text(r, "posting_datetime").to_string(),
            )
        })
        .collect())
}

/// `repost(doc)`: hitung ulang ledger dan General Ledger. Galat dicatat di `error_log` dan status Failed.
pub fn execute(ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
    let Some(entry) = store::get(ctx.store, DOCTYPE, name)? else {
        return Ok(());
    };
    if !matches!(text(&entry, "status"), "Queued" | "In Progress") {
        return Ok(());
    }
    set_status(ctx, name, "In Progress", None)?;
    if let Some(date) = text(&entry, "posting_date")
        .get(..10)
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
    {
        closing::mark_outdated(ctx, text(&entry, "company"), date)?;
    }
    let outcome = ctx.transaction(|ctx| {
        let revalued = if flag(&entry, "repost_only_accounting_ledgers") {
            vec![(
                text(&entry, "voucher_type").to_string(),
                text(&entry, "voucher_no").to_string(),
            )]
        } else {
            let items = targets(ctx, &entry)?;
            repost_stock(ctx, &items, flag(&entry, "allow_negative_stock"))?
        };
        repost(ctx, &revalued)
    });
    match outcome {
        Ok(()) => set_status(ctx, name, "Completed", None),
        Err(error) => set_status(ctx, name, "Failed", Some(&error.to_string())),
    }
}

/// `in_configured_timeslot`.
pub fn in_configured_timeslot(ctx: &mut Ctx<'_>) -> Result<bool> {
    const SETTINGS: &str = "Stock Reposting Settings";
    let setting = |ctx: &mut Ctx<'_>, field: &str| -> Result<String> {
        Ok(single::get_value(ctx, SETTINGS, field)?
            .as_str()
            .unwrap_or("")
            .to_string())
    };
    let limited = single::get_value(ctx, SETTINGS, "limit_reposting_timeslot")?;
    if frappe_core::num::cint(&limited, 0) == 0 {
        return Ok(true);
    }
    let now = ctx.now();
    if now.format("%A").to_string() == setting(ctx, "limits_dont_apply_on")? {
        return Ok(true);
    }
    let time = |text: &str| NaiveTime::parse_from_str(text, "%H:%M:%S%.f").unwrap_or_default();
    let start = time(&setting(ctx, "start_time")?);
    let end = time(&setting(ctx, "end_time")?);
    let at = now.time();
    Ok(if start < end {
        start <= at && at <= end
    } else {
        at >= start || at <= end
    })
}

fn parallel(ctx: &mut Ctx<'_>) -> Result<bool> {
    let value = single::get_value(ctx, "Stock Reposting Settings", "enable_parallel_reposting")?;
    Ok(frappe_core::num::cint(&value, 0) != 0)
}

/// Memproses seluruh antrean yang sudah disubmit, urut waktu posting. Mengembalikan jumlah yang diproses.
pub fn process_queue(ctx: &mut Ctx<'_>) -> Result<usize> {
    let mut queued = ctx.store.find(DOCTYPE, &[("docstatus", Value::from(1))])?;
    queued.retain(|r| matches!(text(r, "status"), "Queued" | "In Progress"));
    queued.sort_by(|a, b| {
        ["posting_date", "posting_time", "creation"]
            .map(|k| text(a, k))
            .cmp(&["posting_date", "posting_time", "creation"].map(|k| text(b, k)))
    });
    for entry in &queued {
        execute(ctx, text(entry, "name"))?;
    }
    Ok(queued.len())
}

/// `repost_entries` (job `hourly_maintenance`): berjalan bila repost paralel mati.
pub fn repost_entries(ctx: &mut Ctx<'_>) -> Result<()> {
    if !parallel(ctx)? && in_configured_timeslot(ctx)? {
        process_queue(ctx)?;
    }
    Ok(())
}

/// `run_parallel_reposting` (job tiap 15 menit): antrean yang sama, dikerjakan berurutan.
pub fn run_parallel_reposting(ctx: &mut Ctx<'_>) -> Result<()> {
    if parallel(ctx)? && in_configured_timeslot(ctx)? {
        process_queue(ctx)?;
    }
    Ok(())
}

/// (item, gudang) yang sudah ada antreannya.
fn pending(ctx: &mut Ctx<'_>, company: &str) -> Result<Vec<(String, String)>> {
    let filters = [("docstatus", Value::from(1)), ("company", Value::from(company))];
    let mut out = Vec::new();
    for entry in ctx.store.find(DOCTYPE, &filters)? {
        if !matches!(text(&entry, "status"), "Queued" | "In Progress") {
            continue;
        }
        if flag(&entry, "repost_only_accounting_ledgers") {
            continue;
        }
        for (item, warehouse, ..) in targets(ctx, &entry)? {
            out.push((item, warehouse));
        }
    }
    Ok(out)
}

/// `StockLedgerAudit.run`: antrean repost untuk entri salah pertama tiap (item, gudang) sejak awal tahun buku.
pub fn audit_company(ctx: &mut Ctx<'_>, company: &str) -> Result<usize> {
    let today = ctx.now().date();
    let Ok((_, start, _)) = get_fiscal_year(ctx, today, Some(company)) else {
        return Ok(0);
    };
    let from = format!("{} 00:00:00", start.format("%Y-%m-%d"));
    let filters = [
        ("company", Value::from(company)),
        ("is_cancelled", Value::from(0)),
    ];
    let mut pairs: Vec<(String, String)> = ctx
        .store
        .find("Stock Ledger Entry", &filters)?
        .iter()
        .filter(|r| text(r, "posting_datetime") >= from.as_str())
        .map(|r| (text(r, "item_code").to_string(), text(r, "warehouse").to_string()))
        .collect();
    pairs.sort();
    pairs.dedup();
    let queued = pending(ctx, company)?;
    let mut created = 0;
    for (item, warehouse) in pairs {
        if queued.contains(&(item.clone(), warehouse.clone())) {
            continue;
        }
        let (rows, check) = checked_ledger(ctx, &item, &warehouse, Some(&from))?;
        let Some(wrong) = rows.iter().find(|r| !is_correct(r, &check)) else {
            continue;
        };
        let value = |key: &str| wrong.get(key).cloned().unwrap_or(Value::Null);
        let filters = [
            ("created_by_scheduler", Value::from(1)),
            ("docstatus", Value::from(1)),
            ("item_code", Value::from(item.as_str())),
            ("warehouse", Value::from(warehouse.as_str())),
            ("posting_date", value("posting_date")),
            ("posting_time", value("posting_time")),
        ];
        if !ctx.store.find(DOCTYPE, &filters)?.is_empty() {
            continue;
        }
        let entry = frappe_core::meta::serde_json::json!({
            "based_on": "Item and Warehouse",
            "company": company,
            "item_code": item,
            "warehouse": warehouse,
            "posting_date": value("posting_date"),
            "posting_time": value("posting_time"),
            "created_by_scheduler": 1,
        });
        let mut doc: RepostItemValuation = frappe_core::meta::serde_json::from_value(entry)?;
        document::insert(ctx, &mut doc)?;
        document::submit(ctx, &mut doc)?;
        created += 1;
    }
    Ok(created)
}

/// `audit_stock_ledger_entries` (job mingguan).
pub fn audit(ctx: &mut Ctx<'_>) -> Result<()> {
    let enabled = single::get_value(
        ctx,
        "Stock Reposting Settings",
        "repost_incorrect_valuation_entries",
    )?;
    if frappe_core::num::cint(&enabled, 0) == 0 {
        return Ok(());
    }
    let companies: Vec<String> = ctx
        .store
        .find("Company", &[])?
        .iter()
        .map(|c| text(c, "name").to_string())
        .collect();
    for company in companies {
        audit_company(ctx, &company)?;
    }
    Ok(())
}

/// Tanpa argumen.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct NoArgs {}

/// `execute_repost_item_valuation`: jalankan antrean sekarang bila dalam jendela waktu.
pub fn execute_repost_item_valuation(ctx: &mut Ctx<'_>, _args: NoArgs) -> Result<bool> {
    if !permissions::has_permission(ctx, DOCTYPE, Perm::Write, None)? {
        return Err(Error::PermissionDenied(format!("No permission for {DOCTYPE}")));
    }
    if !in_configured_timeslot(ctx)? {
        return Ok(false);
    }
    process_queue(ctx)?;
    Ok(true)
}

/// Argumen `bulk_restart_reposting`.
#[derive(Debug, Default, Deserialize)]
#[serde(crate = "frappe_core::meta::serde")]
pub struct RestartArgs {
    names: Value,
}

/// `bulk_restart_reposting`: antrean Failed/Completed diantrekan lagi.
pub fn bulk_restart_reposting(ctx: &mut Ctx<'_>, args: RestartArgs) -> Result<usize> {
    let names: Vec<String> = match args.names {
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        Value::String(text) => frappe_core::meta::serde_json::from_str(&text).unwrap_or_else(|_| vec![text]),
        _ => Vec::new(),
    };
    for name in &names {
        let row = store::get(ctx.store, DOCTYPE, name)?.ok_or_else(|| Error::not_found(DOCTYPE, name))?;
        if !permissions::has_permission(ctx, DOCTYPE, Perm::Write, Some(&row))? {
            return Err(Error::PermissionDenied(format!(
                "No permission for {DOCTYPE} {name}"
            )));
        }
        store::set_value(
            ctx.store,
            DOCTYPE,
            name,
            &[("status", Value::from("Queued")), ("error_log", Value::from(""))],
        )?;
    }
    Ok(names.len())
}

/// Mendaftarkan job dan endpoint.
pub fn register(reg: &mut Registry) -> &mut Registry {
    reg.scheduler_event(
        Frequency::Cron("0/15 * * * *".to_string()),
        &format!("{BASE}.run_parallel_reposting"),
        run_parallel_reposting,
    );
    reg.scheduler_event(
        Frequency::HourlyMaintenance,
        &format!("{BASE}.repost_entries"),
        repost_entries,
    );
    reg.scheduler_event(Frequency::Weekly, AUDIT_JOB, audit);
    reg.whitelist(
        &format!("{BASE}.execute_repost_item_valuation"),
        Method::new(execute_repost_item_valuation),
    );
    reg.whitelist(
        &format!("{BASE}.bulk_restart_reposting"),
        Method::new(bulk_restart_reposting),
    );
    reg
}
