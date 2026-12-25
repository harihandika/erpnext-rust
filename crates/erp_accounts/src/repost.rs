//! Repost Payment Ledger (ACC-05-028) dan Repost Accounting Ledger (ACC-05-027): membangun ulang ledger voucher
//! dari dokumennya. Berjalan sinkron saat submit; Python memakai antrean.
//!
//! Belum: preview, Purchase Receipt dan DocType dari hook `repost_allowed_doctypes`.

use std::collections::BTreeSet;

use erp_accounts_core::general_ledger::{Posting, PostingOptions, repost_payment_ledger};
use erp_accounts_core::{GlEntry, PaymentLedgerEntry};
use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value};
use frappe_core::method::Method;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Perm, Registry, Result};

use crate::budget::{make_gl_entries, reverse_gl_entries};
use crate::common::{doc_arg, flag, require, s, text, throw};
use crate::{
    JournalEntry, PaymentEntry, PurchaseInvoice, RepostAccountingLedger, RepostPaymentLedger,
    RepostPaymentLedgerItems, SalesInvoice,
};

const VOUCHER_TYPES: [&str; 4] = [
    "Sales Invoice",
    "Purchase Invoice",
    "Payment Entry",
    "Journal Entry",
];
const MAX_VOUCHERS: usize = 50;

fn gl_map(ctx: &mut Ctx<'_>, voucher_type: &str, name: &str) -> Result<Vec<Posting>> {
    match voucher_type {
        "Sales Invoice" => {
            let doc: SalesInvoice = document::get(ctx, name)?;
            doc.gl_map(ctx)
        }
        "Purchase Invoice" => {
            let doc: PurchaseInvoice = document::get(ctx, name)?;
            doc.gl_map(ctx)
        }
        "Payment Entry" => {
            let doc: PaymentEntry = document::get(ctx, name)?;
            doc.gl_map(ctx)
        }
        "Journal Entry" => {
            let doc: JournalEntry = document::get(ctx, name)?;
            doc.gl_map(ctx)
        }
        _ => throw(format!("Reposting {voucher_type} is not supported yet")),
    }
}

fn docstatus(ctx: &mut Ctx<'_>, voucher_type: &str, name: &str) -> Result<i64> {
    let row = crate::common::row_of(ctx, voucher_type, name)?;
    Ok(row.get("docstatus").map_or(0, |v| frappe_core::num::cint(v, 0)))
}

impl Controller for RepostPaymentLedger {
    fn before_validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !self.add_manually {
            let types: Vec<&str> = match s(&self.voucher_type) {
                "" => VOUCHER_TYPES.to_vec(),
                one => vec![one],
            };
            self.repost_vouchers.clear();
            for voucher_type in types {
                if !ctx.registry.has(voucher_type) {
                    continue;
                }
                let filters = [
                    ("company", Value::from(s(&self.company))),
                    ("docstatus", Value::from(1)),
                ];
                for row in ctx.store.find(voucher_type, &filters)? {
                    let date = NaiveDate::parse_from_str(text(&row, "posting_date"), "%Y-%m-%d").ok();
                    if date < self.posting_date {
                        continue;
                    }
                    self.repost_vouchers.push(RepostPaymentLedgerItems {
                        voucher_type: Some(voucher_type.into()),
                        voucher_no: Some(text(&row, "name").into()),
                        ..RepostPaymentLedgerItems::default()
                    });
                }
            }
        }
        if self.base.docstatus == frappe_core::meta::DocStatus::Draft {
            self.repost_status = Some("Queued".into());
        }
        Ok(())
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        repost_payments(ctx, self)
    }
}

/// `start_payment_ledger_repost`: kegagalan dicatat pada dokumen, bukan dilempar.
fn repost_payments(ctx: &mut Ctx<'_>, doc: &RepostPaymentLedger) -> Result<()> {
    let done = ctx.transaction(|ctx| {
        for row in &doc.repost_vouchers {
            let map = gl_map(ctx, s(&row.voucher_type), s(&row.voucher_no))?;
            repost_payment_ledger(ctx, s(&row.voucher_type), s(&row.voucher_no), map)?;
        }
        Ok(())
    });
    let (status, log) = match done {
        Ok(()) => ("Completed", String::new()),
        Err(error) => ("Failed", error.to_string()),
    };
    let values = [
        ("repost_status", Value::from(status)),
        ("repost_error_log", Value::from(log)),
    ];
    store::set_value(ctx.store, RepostPaymentLedger::DOCTYPE, &doc.base.name, &values)
}

impl RepostAccountingLedger {
    fn check(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.vouchers.is_empty() {
            return throw("Add atleast one voucher to repost.");
        }
        if self.vouchers.len() > MAX_VOUCHERS {
            return throw(format!(
                "Cannot repost more than {MAX_VOUCHERS} vouchers at once. Split them into multiple documents."
            ));
        }
        let allowed: BTreeSet<String> = ctx
            .store
            .find("Repost Allowed Types", &[])?
            .iter()
            .map(|r| text(r, "document_type").to_string())
            .collect();
        if let Some(row) = self
            .vouchers
            .iter()
            .find(|r| !allowed.contains(s(&r.voucher_type)))
        {
            return throw(format!(
                "{} is not allowed to be reposted. You can enable it by adding it 'Allowed Doctype' table in \
                 Accounts Settings.",
                s(&row.voucher_type)
            ));
        }
        let unique: BTreeSet<(&str, &str)> = self
            .vouchers
            .iter()
            .map(|r| (s(&r.voucher_type), s(&r.voucher_no)))
            .collect();
        if unique.len() != self.vouchers.len() {
            return throw("Duplicate vouchers found. Remove the duplicate vouchers to continue to repost.");
        }
        let mut drafts = Vec::new();
        for row in &self.vouchers {
            if docstatus(ctx, s(&row.voucher_type), s(&row.voucher_no))? != 1 {
                drafts.push(format!("'{}'", s(&row.voucher_no)));
            }
        }
        if !drafts.is_empty() {
            return throw(format!(
                "The following vouchers are not submitted: {}",
                drafts.join(", ")
            ));
        }
        self.check_preconditions(ctx)
    }

    /// `validate_repost_preconditions`: tahun yang sudah ditutup dan deferred.
    fn check_preconditions(&self, ctx: &mut Ctx<'_>) -> Result<()> {
        let date = |row: &Row, key: &str| NaiveDate::parse_from_str(text(row, key), "%Y-%m-%d").ok();
        let filters = [
            ("company", Value::from(s(&self.company))),
            ("docstatus", Value::from(1)),
        ];
        let closed = ctx
            .store
            .find("Period Closing Voucher", &filters)?
            .iter()
            .filter_map(|r| date(r, "period_end_date"))
            .max();
        for row in &self.vouchers {
            if let Some(closed) = closed {
                let found = crate::common::row_of(ctx, s(&row.voucher_type), s(&row.voucher_no))?;
                if date(&found, "posting_date").is_some_and(|d| closed >= d) {
                    return throw("Cannot Resubmit Ledger entries for vouchers in Closed fiscal year.");
                }
            }
            let (child, field) = match s(&row.voucher_type) {
                "Sales Invoice" => ("Sales Invoice Item", "enable_deferred_revenue"),
                "Purchase Invoice" => ("Purchase Invoice Item", "enable_deferred_expense"),
                _ => continue,
            };
            let filters = [("parent", Value::from(s(&row.voucher_no)))];
            if ctx.store.find(child, &filters)?.iter().any(|r| flag(r, field)) {
                return throw(format!(
                    "Documents: {} have deferred revenue/expense enabled for them. Cannot repost.",
                    s(&row.voucher_no)
                ));
            }
        }
        Ok(())
    }
}

fn repost_voucher(ctx: &mut Ctx<'_>, voucher_type: &str, name: &str, delete: bool) -> Result<()> {
    ctx.transaction(|ctx| {
        if delete {
            let filters = [
                ("voucher_type", Value::from(voucher_type)),
                ("voucher_no", Value::from(name)),
            ];
            ctx.store.delete(GlEntry::DOCTYPE, &filters)?;
            ctx.store.delete(PaymentLedgerEntry::DOCTYPE, &filters)?;
        } else {
            reverse_gl_entries(ctx, voucher_type, name, PostingOptions::default())?;
        }
        let map = gl_map(ctx, voucher_type, name)?;
        make_gl_entries(ctx, map, PostingOptions::default())
    })
}

/// `repost`: voucher yang sudah selesai dilewati saat diulang.
fn repost_accounting(ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
    let doc: RepostAccountingLedger = document::get(ctx, name)?;
    doc.check_preconditions(ctx)?;
    let mut handled = 0;
    for row in &doc.vouchers {
        if matches!(row.status.as_deref(), Some("Reposted" | "Skipped")) {
            handled += 1;
            continue;
        }
        let (status, trace) = if docstatus(ctx, s(&row.voucher_type), s(&row.voucher_no))? == 2 {
            ("Skipped", String::new())
        } else {
            match repost_voucher(
                ctx,
                s(&row.voucher_type),
                s(&row.voucher_no),
                doc.delete_cancelled_entries,
            ) {
                Ok(()) => ("Reposted", String::new()),
                Err(error) => ("Failed", error.to_string()),
            }
        };
        if status != "Failed" {
            handled += 1;
        }
        let values = [("status", Value::from(status)), ("traceback", Value::from(trace))];
        store::set_value(
            ctx.store,
            "Repost Accounting Ledger Items",
            &row.base.name,
            &values,
        )?;
    }
    let status = if handled == doc.vouchers.len() {
        "Completed"
    } else if handled == 0 {
        "Failed"
    } else {
        "Partially Reposted"
    };
    let values = [("status", Value::from(status)), ("error_log", Value::from(""))];
    store::set_value(ctx.store, RepostAccountingLedger::DOCTYPE, name, &values)
}

impl Controller for RepostAccountingLedger {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.check(ctx)
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        repost_accounting(ctx, &self.base.name)
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let values = [("status", Value::from("Cancelled"))];
        store::set_value(ctx.store, Self::DOCTYPE, &self.base.name, &values)
    }
}

const PAYMENT_PATH: &str = "erpnext.accounts.doctype.repost_payment_ledger.repost_payment_ledger";
const LEDGER_PATH: &str = "erpnext.accounts.doctype.repost_accounting_ledger.repost_accounting_ledger";

fn name_of(args: &Row) -> Result<String> {
    Ok(match args.get("docname").or_else(|| args.get("name")) {
        Some(Value::String(name)) => name.clone(),
        _ => doc_arg(args)?
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    })
}

pub fn register(reg: &mut Registry) {
    for method in ["execute_repost_payment_ledger", "start_payment_ledger_repost"] {
        reg.whitelist(
            &format!("{PAYMENT_PATH}.{method}"),
            Method::new(|ctx: &mut Ctx<'_>, args: Row| {
                let name = name_of(&args)?;
                require(ctx, RepostPaymentLedger::DOCTYPE, Perm::Submit, &name)?;
                let doc: RepostPaymentLedger = document::get(ctx, &name)?;
                let pending = matches!(doc.repost_status.as_deref(), Some("Queued" | "Failed"));
                if doc.base.docstatus == frappe_core::meta::DocStatus::Submitted && pending {
                    repost_payments(ctx, &doc)?;
                }
                Ok(Value::Null)
            })
            .methods(&["POST"]),
        );
    }
    reg.whitelist(
        &format!("{LEDGER_PATH}.start_repost"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let name = name_of(&args)?;
            require(ctx, RepostAccountingLedger::DOCTYPE, Perm::Write, &name)?;
            let doc: RepostAccountingLedger = document::get(ctx, &name)?;
            if doc.base.docstatus != frappe_core::meta::DocStatus::Submitted {
                return throw("Reposting can be started only for submitted document.");
            }
            let status = doc.status.as_deref().unwrap_or("");
            if matches!(status, "Completed" | "Cancelled") {
                return throw(format!("Reposting cannot be started when status is {status}."));
            }
            repost_accounting(ctx, &name)?;
            Ok(Value::Null)
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{LEDGER_PATH}.get_repost_allowed_types"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, RepostAccountingLedger::DOCTYPE, Perm::Read, "")?;
            let txt = args
                .get("txt")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_lowercase();
            let names: BTreeSet<String> = ctx
                .store
                .find("Repost Allowed Types", &[])?
                .iter()
                .map(|r| text(r, "document_type").to_string())
                .filter(|n| n.to_lowercase().contains(&txt))
                .collect();
            Ok(serde_json::json!(
                names.into_iter().map(|n| vec![n]).collect::<Vec<_>>()
            ))
        }),
    );
}
