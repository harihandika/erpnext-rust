//! Sesi kasir: POS Opening Entry (ACC-05-016) dan POS Closing Entry (ACC-05-013), mode Sales Invoice.
//!
//! Belum: mode "POS Invoice" (konsolidasi lewat POS Invoice Merge Log), antrean latar belakang dan retry.

use std::collections::BTreeMap;

use frappe_core::document::{self, Controller};
use frappe_core::meta::chrono::NaiveDateTime;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::method::Method;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Perm, Registry, Result, single};

use crate::common::{flag, float, require, row_of, s, set, text, throw};
use crate::payment_mapper::child_rows;
use crate::{PosClosingEntry, PosInvoiceMergeLog, PosOpeningEntry, SalesInvoice};

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

fn stamp(value: &str) -> &str {
    value.get(..19).unwrap_or(value)
}

fn now_stamp(value: NaiveDateTime) -> String {
    value.format("%Y-%m-%d %H:%M:%S").to_string()
}

fn invoice_type(ctx: &mut Ctx<'_>) -> Result<String> {
    let value = if ctx.registry.has("POS Settings") {
        single::get_value(ctx, "POS Settings", "invoice_type")?
    } else {
        Value::Null
    };
    let value = value
        .as_str()
        .filter(|v| !v.is_empty())
        .unwrap_or("Sales Invoice");
    Ok(value.to_string())
}

/// Sesi kasir terbuka dengan saringan `field = value`.
fn has_open_entry(ctx: &mut Ctx<'_>, field: &str, value: &str) -> Result<bool> {
    let filters = [(field, Value::from(value)), ("status", Value::from("Open"))];
    Ok(!ctx.store.find(PosOpeningEntry::DOCTYPE, &filters)?.is_empty())
}

/// DocType transaksi POS menurut POS Settings.
fn transaction_doctype(ctx: &mut Ctx<'_>) -> Result<&'static str> {
    Ok(if invoice_type(ctx)? == "POS Invoice" {
        "POS Invoice"
    } else {
        SalesInvoice::DOCTYPE
    })
}

/// `get_session_invoices`: invoice POS tersubmit milik kasir yang belum ditutup, urut waktu.
fn session_invoices(
    ctx: &mut Ctx<'_>,
    (start, end): (&str, &str),
    profile: &str,
    user: &str,
) -> Result<Vec<Row>> {
    let filters = [
        ("pos_profile", Value::from(profile)),
        ("docstatus", Value::from(1)),
    ];
    let doctype = transaction_doctype(ctx)?;
    let merged = doctype == "POS Invoice";
    let mut found: Vec<(String, Row)> = ctx
        .store
        .find(doctype, &filters)?
        .into_iter()
        .filter(|r| text(r, "owner") == user && flag(r, "is_pos"))
        .filter(|r| {
            if merged {
                text(r, "consolidated_invoice").is_empty()
            } else {
                flag(r, "is_created_using_pos") && text(r, "pos_closing_entry").is_empty()
            }
        })
        .map(|r| {
            let time = text(&r, "posting_time");
            let time = time.get(..8).unwrap_or(time);
            (format!("{} {time}", text(&r, "posting_date")), r)
        })
        .filter(|(at, _)| at.as_str() >= stamp(start) && at.as_str() <= stamp(end))
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found.into_iter().map(|(_, r)| r).collect())
}

/// Baris pembayaran yang dipakai untuk kembalian (`get_change_payment_row`).
fn change_row(rows: &[Row], account: &str) -> Option<usize> {
    let on_account = |r: &Row| text(r, "account") == account;
    let cash = |r: &Row| text(r, "type") == "Cash";
    rows.iter()
        .position(|r| on_account(r) && cash(r))
        .or_else(|| rows.iter().position(on_account))
        .or_else(|| rows.iter().position(cash))
}

/// `get_payments`: jumlah per Mode of Payment setelah dikurangi kembalian.
fn payments_of(ctx: &mut Ctx<'_>, invoices: &[Row]) -> Result<Vec<(String, f64)>> {
    let mut totals: BTreeMap<String, f64> = BTreeMap::new();
    for invoice in invoices {
        let rows = child_rows(ctx, "Sales Invoice Payment", text(invoice, "name"), "payments")?;
        let change = num(invoice, "change_amount");
        let from = if change == 0.0 {
            None
        } else {
            change_row(&rows, text(invoice, "account_for_change_amount"))
        };
        for (i, row) in rows.iter().enumerate() {
            let mut amount = num(row, "amount");
            if Some(i) == from {
                amount -= change;
            }
            *totals
                .entry(text(row, "mode_of_payment").to_string())
                .or_default() += amount;
        }
    }
    Ok(totals.into_iter().collect())
}

/// `get_taxes`: pajak per akun.
fn taxes_of(ctx: &mut Ctx<'_>, invoices: &[Row]) -> Result<Vec<(String, f64)>> {
    let mut totals: BTreeMap<String, f64> = BTreeMap::new();
    for invoice in invoices {
        for row in child_rows(ctx, "Sales Taxes and Charges", text(invoice, "name"), "taxes")? {
            *totals.entry(text(&row, "account_head").to_string()).or_default() +=
                num(&row, "tax_amount_after_discount_amount");
        }
    }
    Ok(totals.into_iter().collect())
}

/// `make_closing_entry_from_opening`: draft penutupan sebuah sesi kasir (mode Sales Invoice).
pub fn make_closing_entry_from_opening(ctx: &mut Ctx<'_>, opening: &str) -> Result<PosClosingEntry> {
    let entry: PosOpeningEntry = document::get(ctx, opening)?;
    let start = entry.period_start_date.map(now_stamp).unwrap_or_default();
    let end = now_stamp(ctx.now());
    let profile = s(&entry.pos_profile).to_string();
    let user = s(&entry.user).to_string();
    let invoices = session_invoices(ctx, (&start, &end), &profile, &user)?;
    let number = crate::common::json;
    let sum = |key: &str| number(invoices.iter().map(|r| num(r, key)).sum());
    let merged = transaction_doctype(ctx)? == "POS Invoice";
    let (link, table) = if merged {
        ("pos_invoice", "pos_invoices")
    } else {
        ("sales_invoice", "sales_invoices")
    };
    let lines: Vec<Value> = invoices
        .iter()
        .map(|r| {
            json!({link: r.get("name"), "posting_date": r.get("posting_date"),
                "grand_total": r.get("grand_total"), "customer": r.get("customer"),
                "is_return": r.get("is_return"), "return_against": r.get("return_against")})
        })
        .collect();
    let taxes: Vec<Value> = taxes_of(ctx, &invoices)?
        .into_iter()
        .map(|(account, amount)| json!({"account_head": account, "amount": number(amount)}))
        .collect();
    let mut payments = payments_of(ctx, &invoices)?;
    let mut opening_amounts: BTreeMap<String, f64> = BTreeMap::new();
    for row in &entry.balance_details {
        let mode = s(&row.mode_of_payment).to_string();
        if !payments.iter().any(|(m, _)| m == &mode) {
            payments.push((mode.clone(), 0.0));
        }
        opening_amounts.insert(mode, float(row.opening_amount));
    }
    let reconciliation: Vec<Value> = payments
        .into_iter()
        .map(|(mode, amount)| {
            let opening = opening_amounts.get(&mode).copied().unwrap_or(0.0);
            json!({"mode_of_payment": mode, "opening_amount": number(opening),
                "expected_amount": number(opening + amount)})
        })
        .collect();
    let mut closing = json!({
        "pos_opening_entry": opening, "period_start_date": start, "period_end_date": end,
        "pos_profile": profile, "user": user, "company": entry.company,
        "grand_total": sum("grand_total"), "net_total": sum("net_total"),
        "total_quantity": sum("total_qty"), "total_taxes_and_charges": sum("total_taxes_and_charges"),
        "payment_reconciliation": reconciliation, "taxes": taxes,
    });
    closing[table] = Value::Array(lines);
    Ok(serde_json::from_value(closing)?)
}

impl PosOpeningEntry {
    fn check_profile_and_cashier(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let name = s(&self.pos_profile);
        let profile = row_of(ctx, "POS Profile", name)?;
        if profile.is_empty() {
            return throw(format!("POS Profile {name} does not exist."));
        }
        if flag(&profile, "disabled") {
            return throw(format!("POS Profile {name} is disabled."));
        }
        if s(&self.company) != text(&profile, "company") {
            return throw(format!(
                "POS Profile {name} does not belong to company {}",
                s(&self.company)
            ));
        }
        let user = s(&self.user);
        if !flag(&row_of(ctx, "User", user)?, "enabled") {
            return throw(format!(
                "User {user} is disabled. Please select valid user/cashier"
            ));
        }
        let cashiers = child_rows(ctx, "POS Profile User", name, "applicable_for_users")?;
        if !cashiers.is_empty()
            && cashiers.iter().all(|r| !text(r, "user").is_empty())
            && !cashiers.iter().any(|r| text(r, "user") == user)
        {
            return throw(format!(
                "User {user} is not in Applicable for Users of POS Profile {name}"
            ));
        }
        Ok(())
    }

    fn check_balance_details(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut seen: Vec<&str> = Vec::new();
        for (i, row) in self.balance_details.iter().enumerate() {
            let (idx, mode) = (i + 1, s(&row.mode_of_payment));
            if row.opening_amount.is_sign_negative() && !row.opening_amount.is_zero() {
                return throw(format!(
                    "Row #{idx}: Opening Amount for {mode} cannot be negative"
                ));
            }
            if seen.contains(&mode) {
                return throw(format!(
                    "Row #{idx}: Mode of Payment {mode} is added more than once"
                ));
            }
            seen.push(mode);
        }
        let mut invalid = Vec::new();
        for mode in seen.into_iter().filter(|m| !m.is_empty()) {
            let accounts = child_rows(ctx, "Mode of Payment Account", mode, "accounts")?;
            let found = accounts
                .iter()
                .any(|r| text(r, "company") == s(&self.company) && !text(r, "default_account").is_empty());
            if !found {
                invalid.push(mode);
            }
        }
        if !invalid.is_empty() {
            return throw(format!(
                "Please set default Cash or Bank account in Mode of Payments {}",
                invalid.join(", ")
            ));
        }
        Ok(())
    }
}

impl Controller for PosOpeningEntry {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.check_profile_and_cashier(ctx)?;
        let profile = s(&self.pos_profile).to_string();
        if has_open_entry(ctx, "pos_profile", &profile)? {
            return throw(format!(
                "{profile} is open. Close the POS or cancel the existing POS Opening Entry to create a new POS Opening Entry."
            ));
        }
        if has_open_entry(ctx, "user", s(&self.user))? {
            return throw("Cashier is currently assigned to another POS.");
        }
        self.check_balance_details(ctx)?;
        let status = match self.base.docstatus {
            DocStatus::Draft => "Draft",
            DocStatus::Submitted if set(&self.pos_closing_entry).is_none() => "Open",
            DocStatus::Submitted => "Closed",
            DocStatus::Cancelled => "Cancelled",
        };
        self.status = Some(status.into());
        Ok(())
    }

    fn before_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let start = self.period_start_date.map(now_stamp).unwrap_or_default();
        let end = now_stamp(ctx.now());
        let period = (start.as_str(), end.as_str());
        if !session_invoices(ctx, period, s(&self.pos_profile), s(&self.user))?.is_empty() {
            return throw("POS Opening Entry cannot be cancelled as unconsolidated Invoices exists.");
        }
        Ok(())
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.status = Some("Cancelled".into());
        let values = [("status", Value::from("Cancelled"))];
        store::set_value(ctx.store, Self::DOCTYPE, &self.base.name, &values)
    }
}

/// Pesan per baris untuk invoice yang tidak boleh ikut ditutup.
fn invalid_reasons(doctype: &str, invoice: &Row, profile: &str, user: &str) -> Vec<String> {
    let merged = doctype == "POS Invoice";
    let consolidated = if merged {
        "consolidated_invoice"
    } else {
        "pos_closing_entry"
    };
    if !text(invoice, consolidated).is_empty() {
        return vec![format!("{doctype} is already consolidated")];
    }
    let mut reasons = Vec::new();
    if !flag(invoice, "is_pos") {
        reasons.push(format!("{doctype} does not have Payments"));
    }
    if !merged && !flag(invoice, "is_created_using_pos") {
        reasons.push(format!("{doctype} is not created using POS"));
    }
    if text(invoice, "pos_profile") != profile {
        reasons.push(format!("POS Profile doesn't match {profile}"));
    }
    if invoice
        .get("docstatus")
        .map_or(0, |v| frappe_core::num::cint(v, 0))
        != 1
    {
        reasons.push(format!("{doctype} is not submitted"));
    }
    if text(invoice, "owner") != user {
        reasons.push(format!("{doctype} isn't created by user {user}"));
    }
    reasons
}

impl PosClosingEntry {
    fn invoice_names(&self) -> Vec<String> {
        let sales = self.sales_invoices.iter().map(|r| s(&r.sales_invoice));
        let pos = self.pos_invoices.iter().map(|r| s(&r.pos_invoice));
        sales.chain(pos).map(str::to_string).collect()
    }

    /// `consolidate_pos_invoices`: satu Merge Log per pelanggan.
    fn consolidate(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut customers: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for row in &self.pos_invoices {
            let name = s(&row.pos_invoice);
            let invoice = row_of(ctx, "POS Invoice", name)?;
            let line = json!({"pos_invoice": name, "customer": invoice.get("customer"),
                "posting_date": invoice.get("posting_date"), "grand_total": invoice.get("grand_total")});
            customers
                .entry(text(&invoice, "customer").to_string())
                .or_default()
                .push(line);
        }
        for (customer, lines) in customers {
            let mut log: PosInvoiceMergeLog = serde_json::from_value(json!({
                "company": self.company, "customer": customer, "merge_invoices_based_on": "Customer",
                "posting_date": self.posting_date.map(|d| d.to_string()),
                "posting_time": self.posting_time.map(|t| t.to_string()),
                "pos_closing_entry": self.base.name, "pos_invoices": lines,
            }))?;
            let previous = ctx.flags.ignore_permissions;
            ctx.flags.ignore_permissions = true;
            let done = document::insert(ctx, &mut log);
            let done = done.and_then(|()| document::submit(ctx, &mut log));
            ctx.flags.ignore_permissions = previous;
            done?;
        }
        Ok(())
    }

    fn unconsolidate(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let filters = [
            ("pos_closing_entry", Value::from(self.base.name.as_str())),
            ("docstatus", Value::from(1)),
        ];
        for row in ctx.store.find(PosInvoiceMergeLog::DOCTYPE, &filters)? {
            let mut log: PosInvoiceMergeLog = document::get(ctx, text(&row, "name"))?;
            let previous = ctx.flags.ignore_permissions;
            ctx.flags.ignore_permissions = true;
            let done = document::cancel(ctx, &mut log);
            ctx.flags.ignore_permissions = previous;
            done?;
        }
        Ok(())
    }

    /// Tandai atau lepas Sales Invoice dan sesi kasirnya.
    fn mark_session(&self, ctx: &mut Ctx<'_>, closing: Option<&str>) -> Result<()> {
        let value = closing.map_or(Value::Null, Value::from);
        for name in self.sales_invoices.iter().map(|r| s(&r.sales_invoice)) {
            let values = [("pos_closing_entry", value.clone())];
            store::set_value(ctx.store, SalesInvoice::DOCTYPE, name, &values)?;
        }
        let status = if closing.is_some() { "Closed" } else { "Open" };
        let values = [("pos_closing_entry", value), ("status", Value::from(status))];
        let opening = s(&self.pos_opening_entry);
        store::set_value(ctx.store, PosOpeningEntry::DOCTYPE, opening, &values)
    }
}

impl Controller for PosClosingEntry {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let now = ctx.now();
        if self.posting_date.is_none() {
            self.posting_date = Some(now.date());
        }
        if self.posting_time.is_none() {
            self.posting_time = Some(now.time());
        }
        let opening = row_of(ctx, PosOpeningEntry::DOCTYPE, s(&self.pos_opening_entry))?;
        if text(&opening, "status") != "Open" {
            return throw("Selected POS Opening Entry should be open.");
        }
        let doctype = transaction_doctype(ctx)?;
        if doctype == SalesInvoice::DOCTYPE && !self.pos_invoices.is_empty() {
            return throw("POS Invoices can't be added when Sales Invoice is enabled");
        }
        if doctype == "POS Invoice" && !self.sales_invoices.is_empty() {
            return throw("Sales Invoices are not supported yet when POS Invoice is enabled");
        }
        let names = self.invoice_names();
        for (i, name) in names.iter().enumerate() {
            if names[..i].contains(name) {
                return throw(format!("{name} is added multiple times"));
            }
        }
        let (profile, user) = (s(&self.pos_profile).to_string(), s(&self.user).to_string());
        let mut errors = Vec::new();
        for (i, name) in names.iter().enumerate() {
            let invoice = row_of(ctx, doctype, name)?;
            for reason in invalid_reasons(doctype, &invoice, &profile, &user) {
                errors.push(format!("Row #{}: {reason}", i + 1));
            }
        }
        if !errors.is_empty() {
            return throw(errors.join("\n"));
        }
        let status = match self.base.docstatus {
            DocStatus::Draft => "Draft",
            DocStatus::Submitted => "Submitted",
            DocStatus::Cancelled => "Cancelled",
        };
        self.status = Some(status.into());
        Ok(())
    }

    fn before_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let start = self.period_start_date.map(now_stamp).unwrap_or_default();
        let end = now_stamp(ctx.now());
        let period = (start.as_str(), end.as_str());
        let included = self.invoice_names();
        let missing: Vec<String> = session_invoices(ctx, period, s(&self.pos_profile), s(&self.user))?
            .iter()
            .map(|r| text(r, "name").to_string())
            .filter(|n| !included.contains(n))
            .collect();
        if !missing.is_empty() {
            let shown = missing.iter().take(10).cloned().collect::<Vec<_>>().join(", ");
            let more = match missing.len().saturating_sub(10) {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            return throw(format!(
                "Invoices {shown}{more} of this POS session are not in this POS Closing Entry. Create the POS Closing Entry again to include them."
            ));
        }
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.consolidate(ctx)?;
        self.mark_session(ctx, Some(&self.base.name))
    }

    fn before_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let profile = s(&self.pos_profile).to_string();
        if has_open_entry(ctx, "pos_profile", &profile)? {
            return throw(format!(
                "POS Profile - {profile} is currently open. Please close the POS or cancel the existing POS Opening Entry before cancelling this POS Closing Entry."
            ));
        }
        Ok(())
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.unconsolidate(ctx)?;
        self.mark_session(ctx, None)?;
        self.status = Some("Cancelled".into());
        let values = [("status", Value::from("Cancelled"))];
        store::set_value(ctx.store, Self::DOCTYPE, &self.base.name, &values)
    }
}

pub fn register(reg: &mut Registry) {
    const PATH: &str = "erpnext.accounts.doctype.pos_closing_entry.pos_closing_entry";
    reg.whitelist(
        &format!("{PATH}.get_invoices"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let arg = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").to_string();
            let (profile, user) = (arg("pos_profile"), arg("user"));
            require(ctx, "POS Profile", Perm::Read, &profile)?;
            require(ctx, SalesInvoice::DOCTYPE, Perm::Read, "")?;
            let invoices = session_invoices(ctx, (&arg("start"), &arg("end")), &profile, &user)?;
            let payments: Vec<Value> = payments_of(ctx, &invoices)?
                .into_iter()
                .map(|(mode, amount)| json!({"mode_of_payment": mode, "amount": crate::common::json(amount)}))
                .collect();
            let taxes: Vec<Value> = taxes_of(ctx, &invoices)?
                .into_iter()
                .map(|(account, amount)| {
                    json!({"account_head": account, "tax_amount": crate::common::json(amount)})
                })
                .collect();
            Ok(json!({"invoices": invoices, "payments": payments, "taxes": taxes}))
        }),
    );
    reg.whitelist(
        &format!("{PATH}.get_cashiers"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let parent = args
                .get("filters")
                .and_then(|f| f.get("parent"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if parent.is_empty() || row_of(ctx, "POS Profile", &parent)?.is_empty() {
                return Ok(json!([]));
            }
            require(ctx, "POS Profile", Perm::Read, &parent)?;
            let cashiers = child_rows(ctx, "POS Profile User", &parent, "applicable_for_users")?;
            Ok(Value::Array(
                cashiers.iter().map(|r| json!([text(r, "user")])).collect(),
            ))
        }),
    );
}
