//! Akun bawaan Company per kegunaan (`default_accounts.py`, ACC-04-015 dan ACC-09-004).

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::method::Method;
use frappe_core::permissions::Perm;
use frappe_core::store::Row;
use frappe_core::{Ctx, Registry, Result};

use crate::common::{require, row_of, text, throw};

/// (kunci, label, field Company, kegunaan cadangan, filter akun)
type Purpose = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

const EXPENSE: &str = r#"{"root_type": "Expense"}"#;
const EXPENSE_OR_INCOME: &str = r#"{"root_type": ["in", ["Expense", "Income"]]}"#;
const ASSET_OR_LIABILITY: &str = r#"{"root_type": ["in", ["Liability", "Asset"]]}"#;

/// Urutan form Company.
const PURPOSES: &[Purpose] = &[
    (
        "BANK",
        "Default Bank Account",
        "default_bank_account",
        "",
        r#"{"account_type": "Bank"}"#,
    ),
    (
        "CASH",
        "Default Cash Account",
        "default_cash_account",
        "",
        r#"{"account_type": "Cash"}"#,
    ),
    (
        "RECEIVABLE",
        "Default Receivable Account",
        "default_receivable_account",
        "",
        r#"{"root_type": "Asset", "account_type": "Receivable"}"#,
    ),
    (
        "PAYABLE",
        "Default Payable Account",
        "default_payable_account",
        "",
        r#"{"root_type": "Liability", "account_type": "Payable"}"#,
    ),
    ("WRITE_OFF", "Write Off Account", "write_off_account", "", EXPENSE),
    (
        "BANK_CHARGES",
        "Bank Charges Account",
        "bank_charges_account",
        "",
        EXPENSE,
    ),
    (
        "UNREALIZED_PROFIT_LOSS",
        "Unrealized Profit / Loss Account",
        "unrealized_profit_loss_account",
        "",
        ASSET_OR_LIABILITY,
    ),
    (
        "COST_OF_GOODS_SOLD",
        "Default Cost of Goods Sold Account",
        "default_expense_account",
        "",
        EXPENSE,
    ),
    (
        "INCOME",
        "Default Income Account",
        "default_income_account",
        "",
        r#"{"root_type": "Income"}"#,
    ),
    (
        "PAYMENT_DISCOUNT",
        "Default Payment Discount Account",
        "default_discount_account",
        "",
        "{}",
    ),
    (
        "EXCHANGE_GAIN_LOSS",
        "Exchange Gain / Loss Account",
        "exchange_gain_loss_account",
        "",
        EXPENSE_OR_INCOME,
    ),
    (
        "EXCHANGE_GAIN",
        "Exchange Gain Account",
        "exchange_gain_account",
        "EXCHANGE_GAIN_LOSS",
        EXPENSE_OR_INCOME,
    ),
    (
        "EXCHANGE_LOSS",
        "Exchange Loss Account",
        "exchange_loss_account",
        "EXCHANGE_GAIN_LOSS",
        EXPENSE_OR_INCOME,
    ),
    (
        "UNREALIZED_EXCHANGE_GAIN_LOSS",
        "Unrealized Exchange Gain/Loss Account",
        "unrealized_exchange_gain_loss_account",
        "",
        r#"{"root_type": ["in", ["Expense", "Income", "Equity", "Liability"]]}"#,
    ),
    (
        "ROUND_OFF",
        "Round Off Account",
        "round_off_account",
        "",
        EXPENSE_OR_INCOME,
    ),
    (
        "ROUND_OFF_FOR_OPENING",
        "Round Off for Opening",
        "round_off_for_opening",
        "",
        r#"{"root_type": "Liability", "account_type": "Round Off for Opening"}"#,
    ),
    (
        "DEFERRED_REVENUE",
        "Default Deferred Revenue Account",
        "default_deferred_revenue_account",
        "",
        "{}",
    ),
    (
        "DEFERRED_EXPENSE",
        "Default Deferred Expense Account",
        "default_deferred_expense_account",
        "",
        "{}",
    ),
    (
        "ADVANCE_RECEIVED",
        "Default Advance Received Account",
        "default_advance_received_account",
        "",
        r#"{"root_type": "Liability", "account_type": "Receivable"}"#,
    ),
    (
        "ADVANCE_PAID",
        "Default Advance Paid Account",
        "default_advance_paid_account",
        "",
        r#"{"root_type": "Asset", "account_type": "Payable"}"#,
    ),
    (
        "ACCUMULATED_DEPRECIATION",
        "Accumulated Depreciation Account",
        "accumulated_depreciation_account",
        "",
        r#"{"root_type": "Asset", "account_type": "Accumulated Depreciation"}"#,
    ),
    (
        "DEPRECIATION_EXPENSE",
        "Depreciation Expense Account",
        "depreciation_expense_account",
        "",
        r#"{"root_type": "Expense", "account_type": "Depreciation"}"#,
    ),
    (
        "ASSET_DISPOSAL",
        "Gain/Loss Account on Asset Disposal",
        "disposal_account",
        "",
        r#"{"report_type": "Profit and Loss"}"#,
    ),
    (
        "CAPITAL_WORK_IN_PROGRESS",
        "Capital Work In Progress Account",
        "capital_work_in_progress_account",
        "",
        r#"{"account_type": "Capital Work in Progress"}"#,
    ),
    (
        "ASSET_RECEIVED_BUT_NOT_BILLED",
        "Asset Received But Not Billed",
        "asset_received_but_not_billed",
        "",
        r#"{"account_type": "Asset Received But Not Billed"}"#,
    ),
    (
        "PURCHASE_EXPENSE",
        "Purchase Expense Account",
        "purchase_expense_account",
        "",
        EXPENSE,
    ),
    (
        "SERVICE_EXPENSE",
        "Service Expense Account",
        "service_expense_account",
        "",
        EXPENSE,
    ),
    (
        "PURCHASE_EXPENSE_CONTRA",
        "Purchase Expense Contra Account",
        "purchase_expense_contra_account",
        "",
        EXPENSE,
    ),
    (
        "EXPENSES_ADDED_TO_STOCK",
        "Expenses Added To Stock Account",
        "expenses_added_to_stock_account",
        "",
        EXPENSE,
    ),
    (
        "EXPENSES_ADDED_TO_STOCK_CONTRA",
        "Expenses Added To Stock Contra Account",
        "expenses_added_to_stock_contra_account",
        "",
        EXPENSE,
    ),
    (
        "INVENTORY",
        "Default Inventory Account",
        "default_inventory_account",
        "",
        r#"{"account_type": "Stock"}"#,
    ),
    (
        "STOCK_ADJUSTMENT",
        "Stock Adjustment Account",
        "stock_adjustment_account",
        "",
        r#"{"root_type": "Expense", "account_type": "Stock Adjustment"}"#,
    ),
    (
        "PURCHASE_PRICE_VARIANCE",
        "Default Purchase Price Variance Account",
        "default_purchase_price_variance_account",
        "",
        "{}",
    ),
    (
        "MANUFACTURING_VARIANCE",
        "Default Manufacturing Variance Account",
        "default_manufacturing_variance_account",
        "",
        "{}",
    ),
    (
        "STOCK_RECEIVED_BUT_NOT_BILLED",
        "Stock Received But Not Billed",
        "stock_received_but_not_billed",
        "",
        r#"{"root_type": "Liability", "account_type": "Stock Received But Not Billed"}"#,
    ),
    (
        "STOCK_DELIVERED_BUT_NOT_BILLED",
        "Stock Delivered But Not Billed",
        "stock_delivered_but_not_billed",
        "",
        r#"{"root_type": "Asset", "account_type": "Stock Delivered But Not Billed"}"#,
    ),
    (
        "PROVISIONAL",
        "Default Provisional Account",
        "default_provisional_account",
        "",
        ASSET_OR_LIABILITY,
    ),
    (
        "OPERATING_COST",
        "Default Operating Cost Account",
        "default_operating_cost_account",
        "",
        EXPENSE,
    ),
];

fn purpose(key: &str) -> Result<&'static Purpose> {
    match PURPOSES.iter().find(|p| p.0 == key) {
        Some(purpose) => Ok(purpose),
        None => throw(format!("{key} is not a valid default account purpose")),
    }
}

/// `get_default_account`: akun kegunaan ini, atau akun kegunaan cadangannya.
pub fn get_default_account(
    ctx: &mut Ctx<'_>,
    company: &str,
    key: &str,
    required: bool,
) -> Result<Option<String>> {
    if company.is_empty() && !required {
        return Ok(None);
    }
    let found = purpose(key)?;
    let row = row_of(ctx, "Company", company)?;
    let mut account = text(&row, found.2);
    if account.is_empty() && !found.3.is_empty() {
        account = text(&row, purpose(found.3)?.2);
    }
    if account.is_empty() && required {
        return throw(format!("Please set {} in Company {company}", found.1));
    }
    Ok(Some(account.to_string()).filter(|a| !a.is_empty()))
}

pub fn register(reg: &mut Registry) {
    const PATH: &str = "erpnext.accounts.default_accounts";
    reg.whitelist(
        &format!("{PATH}.get_purpose_options"),
        Method::new(|_: &mut Ctx<'_>, _: Row| {
            PURPOSES
                .iter()
                .map(|(key, label, field, _, filters)| {
                    let filters: Value = frappe_core::meta::serde_json::from_str(filters)?;
                    Ok(json!({"value": key, "label": label, "filters": filters, "fieldname": field}))
                })
                .collect::<Result<Vec<_>>>()
                .map(Value::Array)
        }),
    );
    reg.whitelist(
        &format!("{PATH}.get_company_default_account"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let company = text(&args, "company");
            require(ctx, "Company", Perm::Read, company)?;
            Ok(get_default_account(ctx, company, text(&args, "purpose"), false)?
                .map_or(Value::Null, Value::from))
        }),
    );
}
