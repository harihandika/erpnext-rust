//! Stock Closing Entry (STK-05-013): saldo stok per akhir periode. Controller dan pembekuan tanggal ada di
//! sini; pembuatan Stock Closing Balance ada di `erp_stock::closing` karena memakai antrean FIFO Stock Ageing.

use frappe_core::document::Controller;
use frappe_core::meta::chrono::{Days, NaiveDate};
use frappe_core::meta::serde_json::Value;
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::num::cint;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

use crate::{StockClosingBalance, StockClosingEntry};

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn day(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.get(..10)?, "%Y-%m-%d").ok()
}

/// Stock Closing Entry submitted milik `company`, tanpa dokumen `except`.
fn submitted(ctx: &mut Ctx<'_>, company: &str, except: &str) -> Result<Vec<Row>> {
    let filters = [("company", Value::from(company)), ("docstatus", Value::from(1))];
    let mut rows = ctx.store.find(StockClosingEntry::DOCTYPE, &filters)?;
    rows.retain(|r| text(r, "name") != except);
    Ok(rows)
}

/// `period_end_date` Period Closing Voucher terakhir milik `company`.
fn closed_upto(ctx: &mut Ctx<'_>, company: &str) -> Result<Option<NaiveDate>> {
    if !ctx.registry.has("Period Closing Voucher") {
        return Ok(None);
    }
    let filters = [("company", Value::from(company)), ("docstatus", Value::from(1))];
    Ok(ctx
        .store
        .find("Period Closing Voucher", &filters)?
        .iter()
        .filter_map(|r| day(text(r, "period_end_date")))
        .max())
}

/// `validate_stock_frozen_by_closing_entry`: transaksi stok pada periode yang sudah ditutup dan punya Stock
/// Closing Entry selesai ditolak.
pub fn validate_not_frozen(ctx: &mut Ctx<'_>, company: &str, posting_date: NaiveDate) -> Result<()> {
    if !ctx.registry.has(StockClosingEntry::DOCTYPE) {
        return Ok(());
    }
    let Some(closed) = closed_upto(ctx, company)? else {
        return Ok(());
    };
    let latest = submitted(ctx, company, "")?
        .into_iter()
        .filter(|r| text(r, "status") == "Completed")
        .filter_map(|r| day(text(&r, "to_date")).map(|to| (to, text(&r, "name").to_string())))
        .filter(|(to, _)| *to <= closed)
        .max();
    match latest {
        Some((to, name)) if posting_date <= to => Err(Error::validation(format!(
            "Stock transactions dated on or before {} are frozen because the period is closed and the Stock Closing Entry {name} has been generated. To make changes, cancel the Period Closing Voucher first.",
            to.format("%d-%m-%Y")
        ))),
        _ => Ok(()),
    }
}

/// `mark_closing_entries_outdated`: transaksi mundur membuat saldo penutupan sejak tanggal itu tidak berlaku.
pub fn mark_outdated(ctx: &mut Ctx<'_>, company: &str, posting_date: NaiveDate) -> Result<()> {
    if !ctx.registry.has(StockClosingEntry::DOCTYPE) {
        return Ok(());
    }
    for row in submitted(ctx, company, "")? {
        if text(&row, "status") == "Completed"
            && day(text(&row, "to_date")).is_some_and(|to| to >= posting_date)
        {
            store::set_value(
                ctx.store,
                StockClosingEntry::DOCTYPE,
                text(&row, "name"),
                &[("status", Value::from("Outdated"))],
            )?;
        }
    }
    Ok(())
}

/// Stock Closing Entry lain yang lebih baru (`to_date` sesudah `to`).
pub fn later_entry(ctx: &mut Ctx<'_>, company: &str, to: NaiveDate, except: &str) -> Result<Option<String>> {
    Ok(submitted(ctx, company, except)?
        .into_iter()
        .filter_map(|r| day(text(&r, "to_date")).map(|d| (d, text(&r, "name").to_string())))
        .filter(|(d, _)| *d > to)
        .max()
        .map(|(_, name)| name))
}

/// `validate_closed_period_lock`.
pub fn validate_period_open(ctx: &mut Ctx<'_>, company: &str, to: NaiveDate, name: &str) -> Result<()> {
    if closed_upto(ctx, company)?.is_some_and(|closed| closed >= to) {
        return Err(Error::validation(format!(
            "Stock Closing Entry {name} belongs to a closed accounting period. Cancel the Period Closing Voucher first."
        )));
    }
    Ok(())
}

/// Hapus Stock Closing Balance milik sebuah entry.
pub fn remove_balances(ctx: &mut Ctx<'_>, entry: &str) -> Result<()> {
    let filters = [("stock_closing_entry", Value::from(entry))];
    for row in ctx.store.find(StockClosingBalance::DOCTYPE, &filters)? {
        ctx.store
            .delete(StockClosingBalance::DOCTYPE, text(&row, "name"))?;
    }
    Ok(())
}

impl StockClosingEntry {
    /// `set_from_date`: sehari sesudah penutupan sebelumnya, atau SLE pertama company.
    fn set_from_date(&mut self, ctx: &mut Ctx<'_>, to: NaiveDate) -> Result<()> {
        let company = self.company.clone().unwrap_or_default();
        let previous = submitted(ctx, &company, &self.base.name)?
            .into_iter()
            .filter_map(|r| day(text(&r, "to_date")).map(|d| (d, text(&r, "name").to_string())))
            .max();
        if let Some((last, name)) = previous {
            if last >= to {
                return Err(Error::validation(format!(
                    "To Date must be after {}, the To Date of the last Stock Closing Entry {name}",
                    last.format("%d-%m-%Y")
                )));
            }
            self.from_date = last.checked_add_days(Days::new(1));
            return Ok(());
        }
        let filters = [
            ("company", Value::from(company.as_str())),
            ("is_cancelled", Value::from(0)),
            ("docstatus", Value::from(1)),
        ];
        let first = ctx
            .store
            .find("Stock Ledger Entry", &filters)?
            .iter()
            .filter_map(|r| day(text(r, "posting_date")))
            .min();
        self.from_date = Some(first.map_or(to, |d| d.min(to)));
        Ok(())
    }

    fn validate_duplicate(&self, ctx: &mut Ctx<'_>, to: NaiveDate) -> Result<()> {
        let company = self.company.as_deref().unwrap_or("");
        let from = self.from_date.unwrap_or(to);
        let overlapping = submitted(ctx, company, &self.base.name)?.into_iter().find(|r| {
            day(text(r, "from_date")).is_some_and(|d| d <= to)
                && day(text(r, "to_date")).is_some_and(|d| d >= from)
        });
        match overlapping {
            Some(row) => Err(Error::validation(format!(
                "Stock Closing Entry {} already exists for the selected date range",
                text(&row, "name")
            ))),
            None => Ok(()),
        }
    }
}

impl Controller for StockClosingEntry {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(to) = self.to_date else {
            return Err(Error::validation("To Date is mandatory"));
        };
        if to > ctx.now().date() {
            return Err(Error::validation("To Date cannot be a future date"));
        }
        self.set_from_date(ctx, to)?;
        self.validate_duplicate(ctx, to)
    }

    fn before_save(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        self.status = Some("Draft".to_string());
        Ok(())
    }

    fn before_submit(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        self.status = Some("Queued".to_string());
        Ok(())
    }

    fn before_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let (Some(company), Some(to)) = (self.company.clone(), self.to_date) else {
            return Ok(());
        };
        if let Some(later) = later_entry(ctx, &company, to, &self.base.name)? {
            return Err(Error::validation(format!(
                "Cannot cancel Stock Closing Entry {} because the later Stock Closing Entry {later} is built on it. Cancel {later} first.",
                self.base.name
            )));
        }
        Ok(())
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if let (Some(company), Some(to)) = (self.company.clone(), self.to_date) {
            validate_period_open(ctx, &company, to, &self.base.name)?;
        }
        self.base.docstatus = DocStatus::Cancelled;
        self.status = Some("Cancelled".to_string());
        store::set_value(
            ctx.store,
            StockClosingEntry::DOCTYPE,
            &self.base.name,
            &[("status", Value::from("Cancelled"))],
        )?;
        remove_balances(ctx, &self.base.name)
    }

    fn ignore_linked_doctypes(&self) -> &[&str] {
        &["Stock Closing Balance"]
    }
}

/// `check_pending_reposting`: ada Repost Item Valuation submitted yang belum selesai sampai `upto`.
pub fn has_pending_reposts(ctx: &mut Ctx<'_>, company: &str, upto: NaiveDate) -> Result<bool> {
    if !ctx.registry.has("Repost Item Valuation") {
        return Ok(false);
    }
    let filters = [("company", Value::from(company))];
    Ok(ctx
        .store
        .find("Repost Item Valuation", &filters)?
        .iter()
        .any(|r| {
            r.get("docstatus").map_or(0, |v| cint(v, 0)) == 1
                && matches!(text(r, "status"), "Queued" | "In Progress")
                && day(text(r, "posting_date")).is_some_and(|d| d <= upto)
        }))
}
