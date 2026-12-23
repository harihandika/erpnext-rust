//! Controller Repost Item Valuation (STK-05-010): validasi dan status antrean. Penghitungan ulangnya dikerjakan
//! `erp_stock::reposting`, yang juga membuat ulang General Ledger.

use frappe_core::document::Controller;
use frappe_core::meta::DocStatus;
use frappe_core::meta::serde_json::Value;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

use crate::RepostItemValuation;

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn filled(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

impl Controller for RepostItemValuation {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if self.posting_time.is_none() {
            self.posting_time = Some(ctx.now().time());
        }
        if self.posting_date.is_none() {
            return Err(Error::validation("Posting date is required"));
        }
        let by_voucher = filled(&self.based_on) == Some("Transaction");
        if by_voucher {
            if filled(&self.voucher_type).is_none() || filled(&self.voucher_no).is_none() {
                return Err(Error::validation("Voucher Type and Voucher No are required"));
            }
            self.item_code = None;
            self.warehouse = None;
        } else {
            if filled(&self.item_code).is_none() || filled(&self.warehouse).is_none() {
                return Err(Error::validation("Item Code and Warehouse are required"));
            }
            self.voucher_type = None;
            self.voucher_no = None;
            self.repost_only_accounting_ledgers = false;
            self.recreate_stock_ledgers = false;
        }
        let source = match (filled(&self.voucher_type), filled(&self.voucher_no)) {
            (Some(doctype), Some(name)) => Some((doctype.to_string(), name.to_string())),
            _ => filled(&self.warehouse).map(|w| ("Warehouse".to_string(), w.to_string())),
        };
        if let Some((doctype, name)) = source {
            if let Some(found) = store::get(ctx.store, &doctype, &name)? {
                self.company = Some(text(&found, "company").to_string()).filter(|c| !c.is_empty());
            }
        }
        if filled(&self.status).is_none() || self.base.docstatus == DocStatus::Draft {
            self.status = Some("Queued".to_string());
        }
        Ok(())
    }

    fn before_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let pending = matches!(filled(&self.status), Some("Queued" | "In Progress"));
        let (Some(doctype), Some(name)) = (filled(&self.voucher_type), filled(&self.voucher_no)) else {
            return Ok(());
        };
        let cancelled = store::get(ctx.store, doctype, name)?
            .is_some_and(|r| r.get("docstatus").and_then(Value::as_i64) == Some(2));
        if pending && cancelled {
            return Err(Error::validation(format!(
                "Cannot cancel the repost entry until the reposting of {doctype} {name} is completed"
            )));
        }
        Ok(())
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.status = Some("Cancelled".to_string());
        store::set_value(
            ctx.store,
            "Repost Item Valuation",
            &self.base.name,
            &[("status", Value::from("Cancelled"))],
        )
    }
}
