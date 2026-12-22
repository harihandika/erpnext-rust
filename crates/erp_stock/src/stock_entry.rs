//! Stock Entry (STK-05-014, sebagian): Material Receipt, Material Issue, dan Material Transfer. Port
//! `stock/doctype/stock_entry/stock_entry.py`, `services/material_receipt_issue.py`, `material_transfer.py`, dan
//! `stock/services/base_stock_gl_composer.py`.
//!
//! Submit memposting Stock Ledger (dan General Ledger bila company memakai perpetual inventory); cancel
//! membalikkannya.
//!
//! Belum: manufaktur/repack/subkontrak/disassemble, serial/batch, biaya tambahan dan landed cost, work order,
//! material request, pick list, reservasi stok, putaway, transit, dan repost entri sesudahnya di gudang tujuan.

use erp_accounts_core::GlEntry;
use erp_accounts_core::controllers::get_fiscal_year;
use erp_accounts_core::general_ledger::{Posting, PostingOptions, make_gl_entries, reverse_gl_entries};
use erp_stock_core::StockLedgerEntry;
use erp_stock_core::ledger::{fallback_rate, make_sl_entries, outgoing_rate, posting_datetime};
use frappe_core::document::Controller;
use frappe_core::float::rounded;
use frappe_core::meta::DocStatus;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::{FromPrimitive, ToPrimitive};
use frappe_core::meta::serde_json::Value;
use frappe_core::num::{Rounding, cint, flt};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

use crate::StockEntry;

fn set(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn flag(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(|v| cint(v, 0) != 0)
}

fn float(value: Decimal) -> f64 {
    value.to_f64().unwrap_or(0.0)
}

fn decimal(value: f64) -> Decimal {
    Decimal::from_f64(value).map_or(Decimal::ZERO, |d| d.round_dp(9).normalize())
}

fn row_of(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Row> {
    Ok(store::get(ctx.store, doctype, name)?.unwrap_or_default())
}

/// Presisi mata uang dan kuantitas dengan metode pembulatan sistem.
#[derive(Clone, Copy)]
struct Precision {
    currency: u32,
    float: u32,
    rounding: Rounding,
}

impl Precision {
    fn of(ctx: &Ctx<'_>) -> Precision {
        let float = ctx.numbers.float_precision.unwrap_or(0);
        Precision {
            currency: ctx
                .numbers
                .currency_precision
                .unwrap_or(ctx.numbers.number_format_precision),
            float: if float == 0 { 3 } else { float },
            rounding: ctx.numbers.rounding,
        }
    }

    fn money(self, value: f64) -> f64 {
        rounded(value, self.currency, self.rounding)
    }

    fn qty(self, value: f64) -> f64 {
        rounded(value, self.float, self.rounding)
    }
}

/// Akun persediaan gudang (`get_warehouse_account`): akun gudang atau induknya, default company, atau satu-satunya
/// akun bertipe Stock.
pub fn warehouse_account(ctx: &mut Ctx<'_>, warehouse: &str, company: &str) -> Result<String> {
    let mut name = warehouse.to_string();
    for _ in 0..50 {
        let row = row_of(ctx, "Warehouse", &name)?;
        if !text(&row, "account").is_empty() {
            return Ok(text(&row, "account").to_string());
        }
        name = text(&row, "parent_warehouse").to_string();
        if name.is_empty() {
            break;
        }
    }
    let default = text(&row_of(ctx, "Company", company)?, "default_inventory_account").to_string();
    if !default.is_empty() {
        return Ok(default);
    }
    let stock = ctx.store.find(
        "Account",
        &[
            ("account_type", Value::from("Stock")),
            ("is_group", Value::from(0)),
            ("company", Value::from(company)),
        ],
    )?;
    match stock.as_slice() {
        [only] => Ok(text(only, "name").to_string()),
        _ => throw(format!(
            "Please set Account in Warehouse {warehouse} or Default Inventory Account in Company {company}"
        )),
    }
}

impl StockEntry {
    fn purpose(&self) -> &str {
        s(&self.purpose)
    }

    fn at(&self) -> Result<frappe_core::meta::chrono::NaiveDateTime> {
        let Some(date) = self.posting_date else {
            return throw("Posting Date is required");
        };
        Ok(posting_datetime(date, self.posting_time))
    }

    fn set_warehouses(&mut self) -> Result<()> {
        let (issue, receipt) = match self.purpose() {
            "Material Receipt" => (false, true),
            "Material Issue" => (true, false),
            "Material Transfer" => (true, true),
            other => return throw(format!("Stock Entry purpose {other} is not supported yet")),
        };
        if !issue {
            self.from_warehouse = None;
        }
        if !receipt {
            self.to_warehouse = None;
        }
        let (from, to) = (self.from_warehouse.clone(), self.to_warehouse.clone());
        for (i, row) in self.items.iter_mut().enumerate() {
            let item = s(&row.item_code).to_string();
            if !issue {
                row.s_warehouse = None;
            } else if set(&row.s_warehouse).is_none() {
                row.s_warehouse.clone_from(&from);
            }
            if !receipt {
                row.t_warehouse = None;
            } else if set(&row.t_warehouse).is_none() {
                row.t_warehouse.clone_from(&to);
            }
            if issue && set(&row.s_warehouse).is_none() {
                return throw(format!("Source Warehouse is required for item {item}"));
            }
            if receipt && set(&row.t_warehouse).is_none() {
                return throw(format!("Target Warehouse is required for item {item}"));
            }
            if issue && receipt && row.s_warehouse == row.t_warehouse {
                return throw(format!(
                    "Row #{}: Source and Target Warehouse cannot be the same for Material Transfer",
                    i + 1
                ));
            }
        }
        Ok(())
    }

    /// Detail item, `transfer_qty`, dan akun selisih/cost center bawaan company.
    fn set_item_details(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let company = row_of(ctx, "Company", s(&self.company))?;
        let p = Precision::of(ctx);
        let perpetual = flag(&company, "enable_perpetual_inventory");
        for (i, row) in self.items.iter_mut().enumerate() {
            let item_code = s(&row.item_code).to_string();
            let Some(item) = store::get(ctx.store, "Item", &item_code)? else {
                return throw(format!("Item {item_code} not found."));
            };
            if !flag(&item, "is_stock_item") {
                return throw(format!("Item {item_code} is not a stock Item"));
            }
            if flag(&item, "has_serial_no") || flag(&item, "has_batch_no") {
                return throw(format!("Item {item_code}: serial/batch is not supported yet"));
            }
            row.item_name = Some(text(&item, "item_name").to_string());
            row.stock_uom = Some(text(&item, "stock_uom").to_string());
            if set(&row.uom).is_none() {
                row.uom.clone_from(&row.stock_uom);
            }
            if row.conversion_factor.is_zero() || row.uom == row.stock_uom {
                row.conversion_factor = Decimal::ONE;
            }
            let transfer = p.qty(float(row.qty) * float(row.conversion_factor));
            if transfer <= 0.0 {
                return throw(format!(
                    "Row #{}: Quantity for Item {item_code} cannot be zero",
                    i + 1
                ));
            }
            row.transfer_qty = decimal(transfer);
            if set(&row.expense_account).is_none() {
                let default = text(&company, "stock_adjustment_account");
                row.expense_account = (!default.is_empty()).then(|| default.to_string());
            }
            if set(&row.cost_center).is_none() {
                let default = text(&company, "cost_center");
                row.cost_center = (!default.is_empty()).then(|| default.to_string());
            }
            if perpetual && set(&row.expense_account).is_none() {
                return throw(format!(
                    "Row #{}: Please set Difference Account for Item {item_code}",
                    i + 1
                ));
            }
        }
        Ok(())
    }

    /// `calculate_rate_and_amount`: rate keluar dari saldo gudang asal, rate masuk dari baris atau rate cadangan.
    fn set_rates(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let at = self.at()?;
        let p = Precision::of(ctx);
        let company = s(&self.company).to_string();
        let voucher = self.base.name.clone();
        for row in &mut self.items {
            let item = s(&row.item_code).to_string();
            if let Some(source) = set(&row.s_warehouse) {
                let rate = outgoing_rate(ctx, &item, source, &company, at, float(row.transfer_qty))?;
                if rate >= 0.0 {
                    row.basic_rate = decimal(rate);
                }
            } else if row.basic_rate.is_zero() && !row.allow_zero_valuation_rate {
                let target = s(&row.t_warehouse);
                let rate = fallback_rate(
                    ctx,
                    &item,
                    target,
                    ("Stock Entry", &voucher),
                    &company,
                    voucher.is_empty(),
                )?;
                row.basic_rate = decimal(rate);
            }
        }
        self.set_amounts(p);
        Ok(())
    }

    fn set_amounts(&mut self, p: Precision) {
        let (mut incoming, mut outgoing) = (0.0, 0.0);
        for row in &mut self.items {
            let amount = p.money(float(row.transfer_qty) * float(row.basic_rate));
            row.basic_amount = decimal(amount);
            row.amount = row.basic_amount;
            row.valuation_rate = row.basic_rate;
            if set(&row.t_warehouse).is_some() {
                incoming += amount;
            }
            if set(&row.s_warehouse).is_some() {
                outgoing += amount;
            }
        }
        self.total_incoming_value = decimal(incoming);
        self.total_outgoing_value = decimal(outgoing);
        self.value_difference = decimal(incoming - outgoing);
        self.total_amount = self.items.iter().map(|r| r.amount).sum();
    }

    fn sle(&self, detail: &str, item: &str, warehouse: &str, qty: Decimal) -> StockLedgerEntry {
        StockLedgerEntry {
            item_code: Some(item.into()),
            warehouse: Some(warehouse.into()),
            company: self.company.clone(),
            posting_date: self.posting_date,
            posting_time: self.posting_time,
            voucher_type: Some("Stock Entry".into()),
            voucher_no: Some(self.base.name.clone()),
            voucher_detail_no: Some(detail.into()),
            actual_qty: qty,
            project: self.project.clone(),
            is_cancelled: self.base.docstatus == DocStatus::Cancelled,
            ..StockLedgerEntry::default()
        }
    }

    fn sources(&self) -> Vec<StockLedgerEntry> {
        self.items
            .iter()
            .filter_map(|r| {
                let warehouse = set(&r.s_warehouse)?;
                // saat cancel tandanya dibalik lagi oleh `make_sl_entries`
                Some(self.sle(&r.base.name, s(&r.item_code), warehouse, -r.transfer_qty))
            })
            .collect()
    }

    fn targets(&self) -> Vec<StockLedgerEntry> {
        self.items
            .iter()
            .filter_map(|r| {
                let warehouse = set(&r.t_warehouse)?;
                let mut sle = self.sle(&r.base.name, s(&r.item_code), warehouse, r.transfer_qty);
                sle.incoming_rate = r.valuation_rate;
                Some(sle)
            })
            .collect()
    }

    /// Entri aktif voucher ini.
    fn ledger(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Row>> {
        ctx.store.find(
            "Stock Ledger Entry",
            &[
                ("voucher_type", Value::from("Stock Entry")),
                ("voucher_no", Value::from(self.base.name.as_str())),
                ("is_cancelled", Value::from(0)),
            ],
        )
    }

    /// `update_stock_ledger` saat submit: sumber dulu, lalu rate keluar sebenarnya dipakai untuk tujuan.
    fn post_stock(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        make_sl_entries(ctx, self.sources(), false)?;
        let p = Precision::of(ctx);
        let posted = self.ledger(ctx)?;
        for row in &mut self.items {
            // `update_rate_on_stock_entry`
            let outward = posted.iter().find(|e| {
                text(e, "voucher_detail_no") == row.base.name
                    && e.get("actual_qty").is_some_and(|q| flt(q) < Decimal::ZERO)
            });
            if let Some(entry) = outward {
                let number = |k: &str| float(entry.get(k).map_or(Decimal::ZERO, flt));
                row.basic_rate = decimal((number("stock_value_difference") / number("actual_qty")).abs());
            }
        }
        self.set_amounts(p);
        for row in &self.items {
            store::set_value(
                ctx.store,
                "Stock Entry Detail",
                &row.base.name,
                &[
                    ("basic_rate", number(row.basic_rate)),
                    ("basic_amount", number(row.basic_amount)),
                    ("amount", number(row.amount)),
                    ("valuation_rate", number(row.valuation_rate)),
                ],
            )?;
        }
        store::set_value(
            ctx.store,
            "Stock Entry",
            &self.base.name,
            &[
                ("total_incoming_value", number(self.total_incoming_value)),
                ("total_outgoing_value", number(self.total_outgoing_value)),
                ("value_difference", number(self.value_difference)),
                ("total_amount", number(self.total_amount)),
            ],
        )?;
        make_sl_entries(ctx, self.targets(), false)
    }

    /// GL perpetual inventory: akun persediaan lawan akun selisih, sebesar `stock_value_difference`.
    pub fn gl_map(&self, ctx: &mut Ctx<'_>) -> Result<Vec<Posting>> {
        let company = s(&self.company).to_string();
        let date = self.posting_date.unwrap_or_else(|| ctx.now().date());
        let fiscal_year = get_fiscal_year(ctx, date, Some(&company))?.0;
        let p = Precision::of(ctx);
        let currency = text(&row_of(ctx, "Company", &company)?, "default_currency").to_string();
        let remarks = set(&self.remarks)
            .unwrap_or("Accounting Entry for Stock")
            .to_string();
        let posted = self.ledger(ctx)?;
        let mut gl_map = Vec::new();
        for (i, row) in self.items.iter().enumerate() {
            for entry in posted
                .iter()
                .filter(|e| text(e, "voucher_detail_no") == row.base.name)
            {
                let account = warehouse_account(ctx, text(entry, "warehouse"), &company)?;
                let Some(expense) = set(&row.expense_account) else {
                    return throw(format!(
                        "Row #{}: Expense Account not set for the Item {}. Please set an Expense Account in the Items table",
                        i + 1,
                        s(&row.item_code)
                    ));
                };
                let account_row = row_of(ctx, "Account", expense)?;
                if text(&account_row, "report_type") == "Profit and Loss" && set(&row.cost_center).is_none() {
                    return throw(format!(
                        "Stock Entry {}: Cost Center is mandatory for Item {}",
                        self.base.name,
                        s(&row.item_code)
                    ));
                }
                let difference = p.money(float(
                    entry.get("stock_value_difference").map_or(Decimal::ZERO, flt),
                ));
                for (account, against, debit) in [
                    (account.as_str(), expense, difference),
                    (expense, account.as_str(), -difference),
                ] {
                    gl_map.push(
                        GlEntry {
                            company: self.company.clone(),
                            posting_date: Some(date),
                            fiscal_year: Some(fiscal_year.clone()),
                            voucher_type: Some("Stock Entry".into()),
                            voucher_no: Some(self.base.name.clone()),
                            voucher_subtype: self.purpose.clone(),
                            account: Some(account.into()),
                            against: Some(against.into()),
                            cost_center: row.cost_center.clone(),
                            project: set(&row.project)
                                .or_else(|| set(&self.project))
                                .map(str::to_string),
                            remarks: Some(remarks.clone()),
                            is_opening: Some(set(&self.is_opening).unwrap_or("No").into()),
                            account_currency: Some(currency.clone()),
                            debit: decimal(debit),
                            debit_in_account_currency: decimal(debit),
                            transaction_currency: Some(currency.clone()),
                            transaction_exchange_rate: Decimal::ONE,
                            debit_in_transaction_currency: decimal(debit),
                            ..GlEntry::default()
                        }
                        .into(),
                    );
                }
            }
        }
        Ok(gl_map)
    }

    fn perpetual(&self, ctx: &mut Ctx<'_>) -> Result<bool> {
        Ok(flag(
            &row_of(ctx, "Company", s(&self.company))?,
            "enable_perpetual_inventory",
        ))
    }
}

fn number(value: Decimal) -> Value {
    frappe_core::meta::serde_json::Number::from_f64(float(value)).map_or(Value::from(0), Value::Number)
}

impl Controller for StockEntry {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &["GL Entry", "Stock Ledger Entry", "Repost Item Valuation"]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if set(&self.purpose).is_none() {
            let kind = row_of(ctx, "Stock Entry Type", s(&self.stock_entry_type))?;
            let purpose = text(&kind, "purpose");
            self.purpose = Some(if purpose.is_empty() {
                s(&self.stock_entry_type).to_string()
            } else {
                purpose.to_string()
            });
        }
        if set(&self.company).is_none() {
            return throw("Company is required");
        }
        if !self.set_posting_time || self.posting_date.is_none() {
            let now = ctx.now();
            self.posting_date = Some(now.date());
            self.posting_time = Some(now.time());
        }
        if self.items.is_empty() {
            return throw("Items table cannot be empty");
        }
        if !self.additional_costs.is_empty() {
            return throw("Additional costs are not supported yet");
        }
        self.set_warehouses()?;
        self.set_item_details(ctx)?;
        self.set_rates(ctx)
    }

    fn on_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.post_stock(ctx)?;
        if self.perpetual(ctx)? {
            let gl_map = self.gl_map(ctx)?;
            make_gl_entries(ctx, gl_map, PostingOptions::default())?;
        }
        Ok(())
    }

    fn on_cancel(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut entries = self.sources();
        entries.extend(self.targets());
        entries.reverse();
        make_sl_entries(ctx, entries, false)?;
        reverse_gl_entries(ctx, "Stock Entry", &self.base.name, PostingOptions::default())
    }
}
