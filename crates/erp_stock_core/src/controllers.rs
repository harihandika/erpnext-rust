//! Controller Stock Ledger Entry (STK-05-015), Bin, dan Warehouse.

use erp_accounts_core::controllers::{get_fiscal_year, name_with_number};
use frappe_core::document::Controller;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::Days;
use frappe_core::meta::serde_json::Value;
use frappe_core::naming::hash_name;
use frappe_core::num::cint;
use frappe_core::{Ctx, Error, Result, nestedset, permissions, single};

use crate::ledger::{posting_datetime, validate_warehouse};
use crate::{Bin, StockLedgerEntry, StockSettings, Warehouse};

fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

/// `check_stock_frozen_date`.
fn check_stock_frozen_date(ctx: &mut Ctx<'_>, sle: &StockLedgerEntry) -> Result<()> {
    let Some(date) = sle.posting_date else {
        return Ok(());
    };
    let setting = |ctx: &mut Ctx<'_>, field: &str| single::get_value(ctx, StockSettings::DOCTYPE, field);
    let frozen = setting(ctx, "stock_frozen_upto")?;
    let days = cint(&setting(ctx, "stock_frozen_upto_days")?, 0);
    let before = frozen
        .as_str()
        .filter(|f| !f.is_empty())
        .is_some_and(|f| date.format("%Y-%m-%d").to_string().as_str() <= f);
    let old = days != 0
        && u64::try_from(days)
            .ok()
            .and_then(|d| date.checked_add_days(Days::new(d)))
            .is_some_and(|d| d <= ctx.now().date());
    if !before && !old {
        return Ok(());
    }
    let role = setting(ctx, "stock_auth_role")?;
    let user = ctx.user.clone();
    if let Some(role) = role.as_str().filter(|r| !r.is_empty()) {
        if permissions::roles(ctx, &user)?.iter().any(|r| r == role) {
            return Ok(());
        }
    }
    let message = if before {
        format!(
            "Stock transactions before {} are frozen",
            frozen.as_str().unwrap_or("")
        )
    } else {
        format!("Not allowed to update stock transactions older than {days}")
    };
    Err(Error::validation_kind("StockFreezeError", message))
}

impl Controller for StockLedgerEntry {
    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.base.name = hash_name(ctx.now());
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let Some(date) = self.posting_date else {
            return throw("Posting Date is required");
        };
        self.posting_time = Some(self.posting_time.unwrap_or_default());
        self.posting_datetime = Some(posting_datetime(date, self.posting_time));
        for (label, value) in [
            ("Warehouse", &self.warehouse),
            ("Voucher Type", &self.voucher_type),
            ("Voucher No", &self.voucher_no),
            ("Company", &self.company),
        ] {
            if s(value).is_empty() {
                return throw(format!("{label} is required"));
            }
        }
        if s(&self.voucher_type) != "Stock Reconciliation" && self.actual_qty.is_zero() {
            return throw("Actual Qty is mandatory");
        }
        validate_warehouse(ctx, s(&self.warehouse), s(&self.company))?;
        if s(&self.fiscal_year).is_empty() {
            self.fiscal_year = Some(get_fiscal_year(ctx, date, self.company.as_deref())?.0);
        }
        check_stock_frozen_date(ctx, self)
    }

    fn on_cancel(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        throw("Individual Stock Ledger Entry cannot be cancelled.<br>Please cancel related transaction.")
    }
}

impl Controller for Bin {
    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.base.name = hash_name(ctx.now());
        Ok(())
    }

    fn before_save(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if s(&self.stock_uom).is_empty() {
            let item = ctx
                .store
                .find("Item", &[("name", Value::from(s(&self.item_code)))])?;
            self.stock_uom = item
                .first()
                .and_then(|r| r.get("stock_uom"))
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        self.projected_qty = self.actual_qty + self.ordered_qty + self.indented_qty + self.planned_qty
            - self.reserved_qty
            - self.reserved_qty_for_production
            - self.reserved_qty_for_sub_contract
            - self.reserved_qty_for_production_plan;
        Ok(())
    }
}

impl Controller for Warehouse {
    fn autoname(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let title = s(&self.warehouse_name).to_string();
        self.base.name = match self.company.clone().filter(|c| !c.is_empty()) {
            Some(company) => {
                let name = name_with_number(ctx, None, &title, &company)?;
                // judul yang sudah berakhiran singkatan tidak ditambah lagi
                let suffix = name.strip_prefix(title.trim()).unwrap_or("");
                if title.trim().ends_with(suffix) {
                    title.trim().to_string()
                } else {
                    name
                }
            }
            None => title,
        };
        Ok(())
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::validate_parent(ctx, self)
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        nestedset::on_update(ctx, self)
    }

    fn on_trash(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let filters = [("warehouse", Value::from(self.base.name.as_str()))];
        let bins = ctx.store.find(Bin::DOCTYPE, &filters)?;
        let busy = bins.iter().any(|b| {
            [
                "actual_qty",
                "reserved_qty",
                "ordered_qty",
                "indented_qty",
                "projected_qty",
                "planned_qty",
            ]
            .iter()
            .any(|k| b.get(*k).is_some_and(|v| !frappe_core::num::flt(v).is_zero()))
        });
        if busy {
            return throw(format!(
                "Warehouse {} can not be deleted as quantity exists for Item",
                self.base.name
            ));
        }
        ctx.store.delete(Bin::DOCTYPE, &filters)?;
        if !ctx.store.find(StockLedgerEntry::DOCTYPE, &filters)?.is_empty() {
            return throw("Warehouse can not be deleted as stock ledger entry exists for this warehouse.");
        }
        let children = [("parent_warehouse", Value::from(self.base.name.as_str()))];
        if !ctx.store.find(Self::DOCTYPE, &children)?.is_empty() {
            return throw("Child warehouse exists for this warehouse. You can not delete this warehouse.");
        }
        nestedset::on_trash(ctx, self)
    }
}
