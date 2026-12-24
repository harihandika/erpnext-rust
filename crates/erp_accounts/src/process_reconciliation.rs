//! Process Payment Reconciliation (ACC-05-023). Port `process_payment_reconciliation.py`.
//!
//! Beda dari Python: antrean diganti satu kali proses sinkron saat dipicu (ambil, alokasi FIFO, rekonsiliasi,
//! catat ke Log). Jeda (`pause_job_for_doc`) hanya mengubah status.

use frappe_core::document::{self, Controller};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::method::Method;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Perm, Registry, Result, single};

use crate::common::{object_arg, require, row_of, s, set, text, throw};
use crate::payment_reconciliation::{allocate_entries, get_unreconciled_entries, reconcile};
use crate::{PaymentReconciliation, ProcessPaymentReconciliation};

const LOG: &str = "Process Payment Reconciliation Log";

fn set_status(ctx: &mut Ctx<'_>, name: &str, status: &str) -> Result<()> {
    let values = [("status", Value::from(status))];
    store::set_value(ctx.store, ProcessPaymentReconciliation::DOCTYPE, name, &values)
}

fn log_name(ctx: &mut Ctx<'_>, process: &str) -> Result<Option<String>> {
    if !ctx.registry.has(LOG) {
        return Ok(None);
    }
    let logs = ctx.store.find(LOG, &[("process_pr", Value::from(process))])?;
    Ok(logs.first().map(|r| text(r, "name").to_string()))
}

impl Controller for ProcessPaymentReconciliation {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        for (account, label) in [
            (&self.receivable_payable_account, "Receivable/Payable Account:"),
            (&self.bank_cash_account, "Bank/Cash Account"),
        ] {
            if let Some(account) = set(account) {
                if text(&row_of(ctx, "Account", account)?, "company") != s(&self.company) {
                    return throw(format!(
                        "{label} {account} doesn't belong to company {}",
                        s(&self.company)
                    ));
                }
            }
        }
        if self.base.docstatus == DocStatus::Draft {
            self.status = None;
            self.error_log = None;
        }
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.status = Some("Queued".into());
        set_status(ctx, &self.base.name, "Queued")
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.status = Some("Cancelled".into());
        set_status(ctx, &self.base.name, "Cancelled")?;
        if let Some(log) = log_name(ctx, &self.base.name)? {
            store::set_value(ctx.store, LOG, &log, &[("status", Value::from("Cancelled"))])?;
        }
        Ok(())
    }
}

/// `fetch_and_allocate` lalu `reconcile` untuk satu dokumen, dan catat alokasinya di Log.
fn process(ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
    let doc: ProcessPaymentReconciliation = document::get(ctx, name)?;
    let mut tool: PaymentReconciliation = serde_json::from_value(json!({
        "company": doc.company, "party_type": doc.party_type, "party": doc.party,
        "receivable_payable_account": doc.receivable_payable_account,
        "default_advance_account": doc.default_advance_account,
        "bank_cash_account": doc.bank_cash_account, "cost_center": doc.cost_center,
        "from_invoice_date": doc.from_invoice_date, "to_invoice_date": doc.to_invoice_date,
        "from_payment_date": doc.from_payment_date, "to_payment_date": doc.to_payment_date,
        "invoice_limit": 1000, "payment_limit": 1000,
    }))?;
    get_unreconciled_entries(ctx, &mut tool)?;
    let mut allocations = Vec::new();
    if !tool.invoices.is_empty() && !tool.payments.is_empty() {
        allocate_entries(ctx, &mut tool)?;
        for row in &tool.allocation {
            let mut line = serde_json::to_value(row)?;
            if let Some(map) = line.as_object_mut() {
                for key in ["name", "parent", "parenttype", "parentfield", "doctype", "idx"] {
                    map.remove(key);
                }
                map.insert("reconciled".into(), Value::from(1));
            }
            allocations.push(line);
        }
        reconcile(ctx, &mut tool)?;
    }
    if ctx.registry.has(LOG) {
        let count = allocations.len();
        let mut log: erp_accounts_core::ProcessPaymentReconciliationLog = serde_json::from_value(json!({
            "process_pr": name, "status": "Reconciled", "allocated": 1, "reconciled": 1,
            "total_allocations": count, "reconciled_entries": count, "allocations": allocations,
        }))?;
        let kept = ctx.flags.ignore_permissions;
        ctx.flags.ignore_permissions = true;
        let saved = document::insert(ctx, &mut log);
        ctx.flags.ignore_permissions = kept;
        saved?;
    }
    set_status(ctx, name, "Completed")
}

/// `trigger_job_for_doc`.
pub fn trigger_job_for_doc(ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
    require(ctx, ProcessPaymentReconciliation::DOCTYPE, Perm::Write, name)?;
    let enabled = single::get_value(ctx, "Accounts Settings", "auto_reconcile_payments")?;
    if frappe_core::num::cint(&enabled, 0) == 0 {
        return throw(
            "Auto Reconciliation of Payments has been disabled. Enable it through Accounts Settings",
        );
    }
    let row = row_of(ctx, ProcessPaymentReconciliation::DOCTYPE, name)?;
    if matches!(text(&row, "status"), "Queued" | "Paused") {
        ctx.transaction(|ctx| process(ctx, name))?;
    }
    Ok(())
}

pub fn register(reg: &mut Registry) {
    const PATH: &str =
        "erpnext.accounts.doctype.process_payment_reconciliation.process_payment_reconciliation";
    fn docname(args: &Row) -> &str {
        args.get("docname").and_then(Value::as_str).unwrap_or("")
    }
    reg.whitelist(
        &format!("{PATH}.trigger_job_for_doc"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            if !docname(&args).is_empty() {
                trigger_job_for_doc(ctx, docname(&args))?;
            }
            Ok(Value::Null)
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{PATH}.pause_job_for_doc"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let name = docname(&args);
            if !name.is_empty() {
                require(ctx, ProcessPaymentReconciliation::DOCTYPE, Perm::Write, name)?;
                set_status(ctx, name, "Paused")?;
                if let Some(log) = log_name(ctx, name)? {
                    store::set_value(ctx.store, LOG, &log, &[("status", Value::from("Paused"))])?;
                }
            }
            Ok(Value::Null)
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{PATH}.get_reconciled_count"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let name = docname(&args);
            let mut out = json!({});
            if !name.is_empty() {
                require(ctx, ProcessPaymentReconciliation::DOCTYPE, Perm::Read, name)?;
                if let Some(log) = log_name(ctx, name)? {
                    let row = row_of(ctx, LOG, &log)?;
                    out = json!({"processed": row.get("reconciled_entries"),
                        "total": row.get("total_allocations")});
                }
            }
            Ok(out)
        }),
    );
    reg.whitelist(
        &format!("{PATH}.is_any_doc_running"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, ProcessPaymentReconciliation::DOCTYPE, Perm::Read, "")?;
            let wanted = object_arg(&args, "for_filter")?;
            let filters = [("docstatus", Value::from(1))];
            let running = ctx
                .store
                .find(ProcessPaymentReconciliation::DOCTYPE, &filters)?
                .iter()
                .find(|r| {
                    if wanted.is_empty() {
                        return text(r, "status") == "Running";
                    }
                    matches!(text(r, "status"), "Running" | "Paused")
                        && ["company", "party_type", "party", "receivable_payable_account"]
                            .iter()
                            .all(|k| text(r, k) == text(&wanted, k))
                })
                .map(|r| text(r, "name").to_string());
            Ok(running.map_or(Value::Null, Value::from))
        }),
    );
}
