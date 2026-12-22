//! Bantuan bersama dokumen stok: presisi, akun persediaan gudang, dan peta GL perpetual inventory
//! (`stock/services/base_stock_gl_composer.py`).

use erp_accounts_core::GlEntry;
use erp_accounts_core::controllers::get_fiscal_year;
use erp_accounts_core::general_ledger::Posting;
use frappe_core::float::rounded;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::{FromPrimitive, ToPrimitive};
use frappe_core::meta::serde_json::{Number, Value};
use frappe_core::num::{Rounding, cint};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result};

pub(crate) fn set(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

pub(crate) fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

pub(crate) fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

pub(crate) fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn flag(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(|v| cint(v, 0) != 0)
}

pub(crate) fn float(value: Decimal) -> f64 {
    value.to_f64().unwrap_or(0.0)
}

pub(crate) fn decimal(value: f64) -> Decimal {
    Decimal::from_f64(value).map_or(Decimal::ZERO, |d| d.round_dp(9).normalize())
}

/// Nilai angka untuk `set_value`.
pub(crate) fn number(value: Decimal) -> Value {
    Number::from_f64(float(value)).map_or(Value::from(0), Value::Number)
}

pub(crate) fn row_of(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Row> {
    Ok(store::get(ctx.store, doctype, name)?.unwrap_or_default())
}

/// GL voucher lain belum bisa di-repost, jadi perubahan nilainya ditolak bila company memakai perpetual
/// inventory (agar General Ledger tidak menyimpang dari Stock Ledger).
pub(crate) fn reject_revaluation(
    ctx: &mut Ctx<'_>,
    company: &str,
    revalued: &[(String, String)],
) -> Result<()> {
    if revalued.is_empty() || !flag(&row_of(ctx, "Company", company)?, "enable_perpetual_inventory") {
        return Ok(());
    }
    let names: Vec<String> = revalued.iter().map(|(t, n)| format!("{t} {n}")).collect();
    throw(format!(
        "This entry changes the stock value of later transactions ({}), and reposting their General Ledger is not supported yet",
        names.join(", ")
    ))
}

/// Voucher yang diposting.
pub(crate) struct Voucher<'a> {
    pub doctype: &'a str,
    pub name: &'a str,
    pub company: &'a str,
    pub posting_date: Option<NaiveDate>,
    pub subtype: Option<&'a str>,
    pub remarks: Option<&'a str>,
    pub is_opening: Option<&'a str>,
}

/// Satu baris item voucher.
pub(crate) struct Line<'a> {
    pub detail: &'a str,
    pub item_code: &'a str,
    pub expense_account: Option<&'a str>,
    pub cost_center: Option<&'a str>,
    pub project: Option<&'a str>,
}

/// GL perpetual inventory: akun persediaan lawan akun selisih, sebesar `stock_value_difference` tiap Stock
/// Ledger Entry baris itu (`posted`).
pub(crate) fn stock_gl_map(
    ctx: &mut Ctx<'_>,
    voucher: &Voucher<'_>,
    lines: &[Line<'_>],
    posted: &[Row],
) -> Result<Vec<Posting>> {
    let company = voucher.company;
    let date = voucher.posting_date.unwrap_or_else(|| ctx.now().date());
    let fiscal_year = get_fiscal_year(ctx, date, Some(company))?.0;
    let p = Precision::of(ctx);
    let currency = text(&row_of(ctx, "Company", company)?, "default_currency").to_string();
    let remarks = voucher
        .remarks
        .unwrap_or("Accounting Entry for Stock")
        .to_string();
    let mut gl_map = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        for entry in posted
            .iter()
            .filter(|e| text(e, "voucher_detail_no") == line.detail)
        {
            let account = warehouse_account(ctx, text(entry, "warehouse"), company)?;
            let Some(expense) = line.expense_account else {
                return throw(format!(
                    "Row #{}: Expense Account not set for the Item {}. Please set an Expense Account in the Items table",
                    i + 1,
                    line.item_code
                ));
            };
            let report_type = text(&row_of(ctx, "Account", expense)?, "report_type").to_string();
            if report_type == "Profit and Loss" && line.cost_center.is_none() {
                return throw(format!(
                    "{} {}: Cost Center is mandatory for Item {}",
                    voucher.doctype, voucher.name, line.item_code
                ));
            }
            let value = entry
                .get("stock_value_difference")
                .map_or(Decimal::ZERO, frappe_core::num::flt);
            let difference = p.money(float(value));
            for (account, against, debit) in [
                (account.as_str(), expense, difference),
                (expense, account.as_str(), -difference),
            ] {
                gl_map.push(
                    GlEntry {
                        company: Some(company.into()),
                        posting_date: Some(date),
                        fiscal_year: Some(fiscal_year.clone()),
                        voucher_type: Some(voucher.doctype.into()),
                        voucher_no: Some(voucher.name.into()),
                        voucher_subtype: voucher.subtype.map(str::to_string),
                        account: Some(account.into()),
                        against: Some(against.into()),
                        cost_center: line.cost_center.map(str::to_string),
                        project: line.project.map(str::to_string),
                        remarks: Some(remarks.clone()),
                        is_opening: Some(voucher.is_opening.unwrap_or("No").into()),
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

/// Presisi mata uang dan kuantitas dengan metode pembulatan sistem.
#[derive(Clone, Copy)]
pub(crate) struct Precision {
    currency: u32,
    float: u32,
    rounding: Rounding,
}

impl Precision {
    pub(crate) fn of(ctx: &Ctx<'_>) -> Precision {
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

    pub(crate) fn money(self, value: f64) -> f64 {
        rounded(value, self.currency, self.rounding)
    }

    pub(crate) fn qty(self, value: f64) -> f64 {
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
