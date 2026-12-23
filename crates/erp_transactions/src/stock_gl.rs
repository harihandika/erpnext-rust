//! GL perpetual inventory (`StockController.make_gl_entries`/`get_gl_entries` dan
//! `erpnext/stock/services/base_stock_gl_composer.py`): akun persediaan gudang (atau item) lawan akun selisih
//! baris item, sebesar `stock_value_difference` setiap Stock Ledger Entry voucher.
//!
//! Hasilnya peta GL ([`Posting`]) untuk mesin GL `erp_accounts_core`. Controller voucher (Stock Entry, Delivery
//! Note, Purchase Receipt, ...) menambahkan baris khususnya sendiri ke hasil [`compose`] sebelum diposting.
//!
//! Dokumen dalam bentuk JSON ([`crate::value`]); baris item diberi kolom `name` yang sama dengan
//! `voucher_detail_no` Stock Ledger Entry.
//!
//! Belum: override regional dan hook app pada `get_gl_dict`, mode repost, `get_gl_entries` khusus Purchase Receipt
//! (biaya landed cost, pajak valuasi, akuntansi provisional), Delivery Note, dan Stock Entry.

use std::collections::BTreeMap;

use erp_accounts_core::GlEntry;
use erp_accounts_core::controllers::get_fiscal_year;
use erp_accounts_core::general_ledger::{
    Posting, PostingOptions, make_gl_entries as post_gl_entries, process_gl_map, reverse_gl_entries,
};
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::flt;
use frappe_core::{Ctx, Error, Result};

use crate::get_item_details::Defaults;
use crate::value::{
    date, document, flag, float, int, record, round, rows, set, setting_flag, text, throw, to_float,
};

/// Akun persediaan satu gudang atau item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InventoryAccount {
    /// Nama Account.
    pub account: String,
    /// `account_currency`.
    pub currency: String,
}

/// Peta gudang (atau item, bila company memakai akun persediaan per item) ke akun persediaan.
pub type InventoryAccounts = BTreeMap<String, InventoryAccount>;

/// Argumen `compose` dan sifat composer turunan.
#[derive(Debug, Clone)]
pub struct GlOptions {
    /// Akun selisih baris yang belum punya `expense_account`.
    pub default_expense_account: Option<String>,
    /// Cost center baris yang belum punya.
    pub default_cost_center: Option<String>,
    /// `enforce_pl_expense_account`: akun selisih harus akun laba rugi (tidak untuk transfer, pengiriman,
    /// rekonsiliasi).
    pub enforce_pl_expense_account: bool,
    /// `book_expenses_added_to_stock` (penerimaan barang).
    pub book_expenses_added_to_stock: bool,
}

impl Default for GlOptions {
    fn default() -> Self {
        GlOptions {
            default_expense_account: None,
            default_cost_center: None,
            enforce_pl_expense_account: true,
            book_expenses_added_to_stock: false,
        }
    }
}

fn bold(text: &str) -> String {
    format!("<strong>{text}</strong>")
}

fn decimal(value: f64) -> Decimal {
    flt(&Value::from(value))
}

fn owned(v: &Value, key: &str) -> Option<String> {
    set(v, key).map(str::to_string)
}

fn company(ctx: &mut Ctx<'_>, doc: &Value) -> Result<Value> {
    let name = text(doc, "company").to_string();
    record(ctx, "Company", &name)?.ok_or_else(|| Error::not_found("Company", name))
}

fn account_field(ctx: &mut Ctx<'_>, account: &str, field: &str) -> Result<String> {
    Ok(record(ctx, "Account", account)?.map_or_else(String::new, |a| text(&a, field).to_string()))
}

/// `is_internal_transfer`: pihak internal yang mewakili company dokumen.
fn is_internal_transfer(doctype: &str, doc: &Value) -> bool {
    let field = match doctype {
        "Sales Invoice" | "Delivery Note" | "Sales Order" => "is_internal_customer",
        "Purchase Invoice" | "Purchase Receipt" | "Purchase Order" => "is_internal_supplier",
        _ => return false,
    };
    flag(doc, field) && set(doc, "represents_company") == set(doc, "company")
}

/// `get_company_stock_accounts`.
fn stock_accounts(ctx: &mut Ctx<'_>, company: &str) -> Result<Vec<String>> {
    let filters = [
        ("account_type", Value::from("Stock")),
        ("is_group", Value::from(0)),
        ("company", Value::from(company)),
    ];
    Ok(ctx
        .store
        .find("Account", &filters)?
        .into_iter()
        .map(|a| text(&Value::Object(a), "name").to_string())
        .collect())
}

/// Akun dari gudang leluhur terdekat yang punya akun.
fn ancestor_account(ctx: &mut Ctx<'_>, warehouse: &Value) -> Result<Option<String>> {
    let (lft, rgt) = (int(warehouse, "lft"), int(warehouse, "rgt"));
    let filters = [("company", Value::from(text(warehouse, "company")))];
    Ok(ctx
        .store
        .find("Warehouse", &filters)?
        .into_iter()
        .map(Value::Object)
        .filter(|w| int(w, "lft") <= lft && int(w, "rgt") >= rgt && set(w, "account").is_some())
        .max_by_key(|w| int(w, "lft"))
        .and_then(|w| owned(&w, "account")))
}

/// `get_warehouse_account(warehouse, warehouse_account, raise_error, stock_accounts)`. `known` adalah peta yang
/// sedang dibangun [`warehouse_account_map`].
pub fn get_warehouse_account(
    ctx: &mut Ctx<'_>,
    warehouse: &Value,
    known: Option<&InventoryAccounts>,
    raise_error: bool,
) -> Result<Option<String>> {
    let company_name = text(warehouse, "company").to_string();
    let mut account = owned(warehouse, "account");
    if account.is_none() {
        if let Some(parent) = owned(warehouse, "parent_warehouse") {
            account = match known.filter(|k| !k.is_empty()) {
                Some(known) => known.get(&parent).map(|p| p.account.clone()),
                None => ancestor_account(ctx, warehouse)?,
            };
        }
    }
    if account.is_none() && !company_name.is_empty() {
        account = record(ctx, "Company", &company_name)?.and_then(|c| owned(&c, "default_inventory_account"));
        if account.is_none() {
            let mut all = stock_accounts(ctx, &company_name)?;
            if all.len() == 1 {
                account = all.pop();
            }
        }
    }
    if raise_error && account.is_none() && !company_name.is_empty() && !flag(warehouse, "is_group") {
        return throw(format!(
            "Please set Account in Warehouse {} or Default Inventory Account in Company {company_name}",
            text(warehouse, "name")
        ));
    }
    Ok(account)
}

/// `get_warehouse_account_map(company)`.
pub fn warehouse_account_map(ctx: &mut Ctx<'_>, company: &str) -> Result<InventoryAccounts> {
    let mut warehouses: Vec<Value> = ctx
        .store
        .find("Warehouse", &[("company", Value::from(company))])?
        .into_iter()
        .map(Value::Object)
        .collect();
    warehouses.sort_by_key(|w| (int(w, "lft"), int(w, "rgt")));
    let mut out = InventoryAccounts::new();
    for warehouse in warehouses {
        let Some(account) = get_warehouse_account(ctx, &warehouse, Some(&out), false)? else {
            continue;
        };
        let currency = account_field(ctx, &account, "account_currency")?;
        out.insert(
            text(&warehouse, "name").to_string(),
            InventoryAccount { account, currency },
        );
    }
    Ok(out)
}

fn item_code_of(row: &Value) -> &str {
    set(row, "rm_item_code").unwrap_or_else(|| text(row, "item_code"))
}

/// `get_item_wise_inventory_account_map(rows, company)`: akun persediaan dari default Item, Item Group, atau
/// Brand.
fn item_account_map(ctx: &mut Ctx<'_>, doc: &Value, company: &str) -> Result<InventoryAccounts> {
    let mut out = InventoryAccounts::new();
    for table in ["items", "packed_items", "supplied_items", "stock_items"] {
        for row in rows(doc, table) {
            let code = item_code_of(row).to_string();
            if code.is_empty() || out.contains_key(&code) {
                continue;
            }
            let Some(item) = document(ctx, "Item", &code)? else {
                continue;
            };
            let defaults = Defaults::load(ctx, &item, company)?;
            for source in [&defaults.item, &defaults.group, &defaults.brand] {
                if let Some(account) = owned(source, "default_inventory_account") {
                    let currency = text(source, "inventory_account_currency").to_string();
                    out.insert(code.clone(), InventoryAccount { account, currency });
                    break;
                }
            }
        }
    }
    Ok(out)
}

fn uses_item_accounts(ctx: &mut Ctx<'_>, doc: &Value) -> Result<bool> {
    Ok(flag(&company(ctx, doc)?, "enable_item_wise_inventory_account"))
}

/// `get_inventory_account_map`.
pub fn get_inventory_account_map(ctx: &mut Ctx<'_>, doc: &Value) -> Result<InventoryAccounts> {
    let name = text(doc, "company").to_string();
    if uses_item_accounts(ctx, doc)? {
        item_account_map(ctx, doc, &name)
    } else {
        warehouse_account_map(ctx, &name)
    }
}

/// `get_inventory_account_dict(row, inventory_account_map, warehouse_field)`.
pub fn get_inventory_account(
    ctx: &mut Ctx<'_>,
    doc: &Value,
    row: &Value,
    map: &mut InventoryAccounts,
    warehouse_field: &str,
) -> Result<Option<InventoryAccount>> {
    if uses_item_accounts(ctx, doc)? {
        let code = item_code_of(row);
        return match map.get(code) {
            Some(account) => Ok(Some(account.clone())),
            None => throw(format!(
                "Please set default inventory account for item {}, or their item group or brand.",
                bold(code)
            )),
        };
    }
    let Some(name) = owned(row, warehouse_field).or_else(|| owned(doc, warehouse_field)) else {
        return Ok(None);
    };
    if let Some(account) = map.get(&name) {
        return Ok(Some(account.clone()));
    }
    let Some(warehouse) = record(ctx, "Warehouse", &name)? else {
        return Err(Error::not_found("Warehouse", name));
    };
    let Some(account) = get_warehouse_account(ctx, &warehouse, None, true)? else {
        return Ok(None);
    };
    let currency = account_field(ctx, &account, "account_currency")?;
    let found = InventoryAccount { account, currency };
    map.insert(name, found.clone());
    Ok(Some(found))
}

/// `get_voucher_subtype(doc)`.
pub fn get_voucher_subtype(doctype: &str, doc: &Value) -> String {
    let field = match doctype {
        "Journal Entry" => Some("voucher_type"),
        "Payment Entry" => Some("payment_type"),
        "Stock Entry" => Some("stock_entry_type"),
        "Asset Capitalization" => Some("entry_type"),
        _ => None,
    };
    if let Some(field) = field {
        return text(doc, field).to_string();
    }
    let subtype = match doctype {
        "Purchase Receipt" if flag(doc, "is_return") => "Purchase Return",
        "Delivery Note" if flag(doc, "is_return") => "Sales Return",
        "Sales Invoice" if flag(doc, "is_return") => "Credit Note",
        "Sales Invoice" if flag(doc, "is_debit_note") => "Debit Note",
        "Purchase Invoice" if flag(doc, "is_return") => "Debit Note",
        other => other,
    };
    subtype.to_string()
}

/// Isi satu baris GL yang ditentukan composer.
#[derive(Debug, Clone, Default)]
struct Line<'a> {
    account: &'a str,
    against: &'a str,
    cost_center: Option<&'a str>,
    project: Option<String>,
    remarks: String,
    debit: f64,
    credit: f64,
    is_opening: String,
    account_currency: Option<&'a str>,
}

/// Fieldname Accounting Dimension aktif.
fn dimensions(ctx: &mut Ctx<'_>) -> Result<Vec<String>> {
    if !ctx.registry.has("Accounting Dimension") {
        return Ok(Vec::new());
    }
    Ok(ctx
        .store
        .find("Accounting Dimension", &[("disabled", Value::from(0))])?
        .into_iter()
        .filter_map(|d| owned(&Value::Object(d), "fieldname"))
        .collect())
}

/// `get_gl_dict(doc, args, account_currency, item)`.
fn gl_dict(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value, line: &Line<'_>, item: &Value) -> Result<Posting> {
    let company_name = text(doc, "company").to_string();
    let posting_date = date(doc, "posting_date").unwrap_or_else(|| ctx.now().date());
    let fiscal_year = get_fiscal_year(ctx, posting_date, Some(&company_name))?.0;
    let company_currency = text(&company(ctx, doc)?, "default_currency").to_string();
    let account_currency = match line.account_currency.filter(|c| !c.is_empty()) {
        Some(c) => c.to_string(),
        None => account_field(ctx, line.account, "account_currency")?,
    };
    let currency = owned(doc, "currency");
    let journal = matches!(
        doctype,
        "Journal Entry" | "Period Closing Voucher" | "Payment Entry"
    );

    if !line.account.is_empty()
        && !journal
        && !matches!(doctype, "Purchase Receipt" | "Purchase Invoice" | "Stock Entry")
    {
        let mut valid = vec![company_currency.clone()];
        valid.extend(currency.clone().filter(|c| *c != company_currency));
        if !valid.contains(&account_currency) {
            return throw(format!(
                "Account {} is invalid. Account Currency must be {}",
                line.account,
                valid.join(" or ")
            ));
        }
    }

    let conversion_rate = float(doc, "conversion_rate");
    let (mut debit_in_account, mut credit_in_account) = (0.0, 0.0);
    if !line.account.is_empty() && !journal {
        if conversion_rate == 0.0 && account_currency != company_currency {
            return throw(format!(
                "Account: {} with currency: {account_currency} can not be selected",
                line.account
            ));
        }
        let convert = |ctx: &Ctx<'_>, value: f64| {
            if account_currency == company_currency {
                value
            } else {
                round(ctx, value / conversion_rate, 2)
            }
        };
        if line.debit != 0.0 {
            debit_in_account = convert(ctx, line.debit);
        }
        if line.credit != 0.0 {
            credit_in_account = convert(ctx, line.credit);
        }
    }

    let mut entry = GlEntry {
        company: Some(company_name),
        posting_date: Some(posting_date),
        fiscal_year: Some(fiscal_year),
        voucher_type: Some(doctype.to_string()),
        voucher_no: owned(doc, "name"),
        voucher_subtype: Some(get_voucher_subtype(doctype, doc)),
        account: Some(line.account.to_string()),
        against: Some(line.against.to_string()),
        cost_center: line.cost_center.map(str::to_string),
        project: line.project.clone(),
        remarks: Some(line.remarks.clone()),
        is_opening: Some(line.is_opening.clone()),
        account_currency: Some(account_currency.clone()),
        debit: decimal(line.debit),
        credit: decimal(line.credit),
        debit_in_account_currency: decimal(debit_in_account),
        credit_in_account_currency: decimal(credit_in_account),
        against_voucher_type: owned(doc, "against_voucher_type"),
        against_voucher: owned(doc, "against_voucher"),
        ..GlEntry::default()
    };
    if !matches!(
        doctype,
        "Purchase Invoice" | "Sales Invoice" | "Journal Entry" | "Payment Entry"
    ) {
        let rate = match doc.get("conversion_rate") {
            Some(v) if to_float(v) != 0.0 => to_float(v),
            _ => 1.0,
        };
        let same = currency.as_deref() == Some(account_currency.as_str());
        // `flt()` tanpa presisi: tidak dibulatkan
        let in_transaction = |in_account: f64, base: f64| if same { in_account } else { base / rate };
        entry.transaction_currency = Some(currency.unwrap_or(company_currency));
        entry.transaction_exchange_rate = decimal(rate);
        entry.debit_in_transaction_currency = decimal(in_transaction(debit_in_account, line.debit));
        entry.credit_in_transaction_currency = decimal(in_transaction(credit_in_account, line.credit));
    }
    for field in dimensions(ctx)? {
        let value = owned(item, &field).or_else(|| owned(doc, &field));
        if let Some(value) = value {
            entry.extra.insert(field, Value::from(value));
        }
    }
    Ok(entry.into())
}

/// `check_expense_account(item)`.
fn check_expense_account(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    item: &Value,
    enforce_pl: bool,
) -> Result<()> {
    let Some(account) = set(item, "expense_account") else {
        return throw(format!(
            "Row #{}: Expense Account not set for the Item {}. Please set an Expense Account in the Items table",
            int(item, "idx"),
            bold(text(item, "item_code"))
        ));
    };
    let profit_and_loss = account_field(ctx, account, "report_type")? == "Profit and Loss";
    if enforce_pl && !profit_and_loss {
        return throw(format!(
            "Expense / Difference account ({account}) must be a 'Profit or Loss' account"
        ));
    }
    if profit_and_loss && set(item, "cost_center").is_none() {
        return throw(format!(
            "{doctype} {}: Cost Center is mandatory for Item {}",
            text(doc, "name"),
            text(item, "item_code")
        ));
    }
    Ok(())
}

/// Stock Ledger Entry voucher per `voucher_detail_no` (`get_stock_ledger_details`).
fn stock_ledger(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<BTreeMap<String, Vec<Value>>> {
    let filters = [
        ("voucher_type", Value::from(doctype)),
        ("voucher_no", Value::from(name)),
        ("is_cancelled", Value::from(0)),
    ];
    let mut out: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for row in ctx.store.find("Stock Ledger Entry", &filters)? {
        let row = Value::Object(row);
        out.entry(text(&row, "voucher_detail_no").to_string())
            .or_default()
            .push(row);
    }
    for entries in out.values_mut() {
        entries.sort_by(|a, b| text(a, "name").cmp(text(b, "name")));
    }
    Ok(out)
}

/// `frappe.get_precision("GL Entry", "debit_in_account_currency")`.
fn debit_precision(ctx: &Ctx<'_>) -> u32 {
    crate::value::precision(ctx, "GL Entry", "debit_in_account_currency")
}

/// `get_expenses_added_to_stock_accounts(item_code, company)`: `(akun, akun lawan)`.
fn expense_added_accounts(
    ctx: &mut Ctx<'_>,
    item: &Value,
    doc: &Value,
) -> Result<(Option<String>, Option<String>)> {
    const ACCOUNT: &str = "expenses_added_to_stock_account";
    const CONTRA: &str = "expenses_added_to_stock_contra_account";
    let name = text(doc, "company").to_string();
    let defaults = Defaults::load(ctx, item, &name)?;
    let source = [&defaults.item, &defaults.group, &defaults.brand]
        .into_iter()
        .find(|d| set(d, ACCOUNT).is_some())
        .unwrap_or(&defaults.brand);
    let fallback = company(ctx, doc)?;
    let pick = |field: &str| owned(source, field).or_else(|| owned(&fallback, field));
    Ok((pick(ACCOUNT), pick(CONTRA)))
}

/// `append_expenses_added_to_stock_entries`.
fn expenses_added_entries(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    items: &[Value],
    ledger: &BTreeMap<String, Vec<Value>>,
    out: &mut Vec<Posting>,
) -> Result<()> {
    if !setting_flag(ctx, "Accounts Settings", "book_stock_expense_gl_entries")? {
        return Ok(());
    }
    let precision = debit_precision(ctx);
    for row in items {
        if set(row, "is_opening").or_else(|| set(doc, "is_opening")) == Some("Yes") {
            continue;
        }
        let Some(entries) = ledger.get(text(row, "name")) else {
            continue;
        };
        let total = entries.iter().map(|e| float(e, "stock_value_difference")).sum();
        let amount = round(ctx, total, precision);
        if amount == 0.0 {
            continue;
        }
        let code = set(row, "item_code")
            .unwrap_or_else(|| entries.first().map_or("", |e| text(e, "item_code")))
            .to_string();
        let Some(item) = document(ctx, "Item", &code)?.filter(|i| flag(i, "is_stock_item")) else {
            continue;
        };
        let (account, contra) = match expense_added_accounts(ctx, &item, doc)? {
            (Some(account), Some(contra)) => (account, contra),
            (account, _) => {
                let label = if account.is_none() {
                    "Expenses Added To Stock Account"
                } else {
                    "Expenses Added To Stock Contra Account"
                };
                return throw(format!(
                    "Please set {} in Company {} or in the Item Defaults of Item {code}",
                    bold(label),
                    text(doc, "company")
                ));
            }
        };
        let cost_center = match owned(row, "cost_center") {
            Some(c) => Some(c),
            None => owned(&company(ctx, doc)?, "cost_center"),
        };
        let (account, contra) = (account.as_str(), contra.as_str());
        for (account, against, debit) in [(account, contra, amount), (contra, account, -amount)] {
            let line = Line {
                account,
                against,
                cost_center: cost_center.as_deref(),
                project: owned(row, "project").or_else(|| owned(doc, "project")),
                remarks: format!("Expenses Added To Stock for Item {code}"),
                debit,
                is_opening: text(doc, "is_opening").to_string(),
                ..Line::default()
            };
            let mut posting = gl_dict(ctx, doctype, doc, &line, row)?;
            if line.is_opening.is_empty() {
                posting.entry.is_opening = Some("No".into());
            }
            out.push(posting);
        }
    }
    Ok(())
}

/// `BaseStockGLComposer.compose` sebelum `process_gl_map`.
pub fn compose(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    mut accounts: InventoryAccounts,
    options: &GlOptions,
) -> Result<Vec<Posting>> {
    if accounts.is_empty() {
        accounts = get_inventory_account_map(ctx, doc)?;
    }
    let name = text(doc, "name").to_string();
    let ledger = stock_ledger(ctx, doctype, &name)?;
    let mut items = rows(doc, "items").to_vec();
    for item in &mut items {
        for (field, default) in [
            ("expense_account", &options.default_expense_account),
            ("cost_center", &options.default_cost_center),
        ] {
            if let Some(default) = default.as_deref().filter(|d| !d.is_empty()) {
                if set(item, field).is_none() {
                    crate::value::put(item, field, default);
                }
            }
        }
    }
    let precision = debit_precision(ctx);
    let mut out = Vec::new();
    let mut unlinked: Vec<String> = Vec::new();
    for row in &items {
        let mut difference = 0.0;
        for sle in ledger.get(text(row, "name")).map_or(&[][..], Vec::as_slice) {
            let Some(inventory) = get_inventory_account(ctx, doc, sle, &mut accounts, "warehouse")?
                .filter(|a| !a.account.is_empty())
            else {
                let warehouse = text(sle, "warehouse").to_string();
                if !unlinked.contains(&warehouse) {
                    unlinked.push(warehouse);
                }
                continue;
            };
            difference += float(sle, "stock_value_difference");
            check_expense_account(ctx, doctype, doc, row, options.enforce_pl_expense_account)?;
            let expense = if set(row, "target_warehouse").is_some() {
                get_inventory_account(ctx, doc, row, &mut accounts, "target_warehouse")?
                    .map_or_else(String::new, |a| a.account)
            } else {
                text(row, "expense_account").to_string()
            };
            let value = round(ctx, float(sle, "stock_value_difference"), precision);
            let project = owned(sle, "project")
                .or_else(|| owned(row, "project"))
                .or_else(|| owned(doc, "project"));
            let remarks = set(doc, "remarks")
                .unwrap_or("Accounting Entry for Stock")
                .to_string();
            let is_opening = set(row, "is_opening")
                .or_else(|| set(doc, "is_opening"))
                .unwrap_or("No")
                .to_string();
            let debit_line = Line {
                account: &inventory.account,
                against: &expense,
                cost_center: set(row, "cost_center"),
                project: project.clone(),
                remarks: remarks.clone(),
                debit: value,
                is_opening: is_opening.clone(),
                account_currency: Some(&inventory.currency),
                ..Line::default()
            };
            out.push(gl_dict(ctx, doctype, doc, &debit_line, row)?);
            let credit_line = Line {
                account: &expense,
                against: &inventory.account,
                cost_center: set(row, "cost_center"),
                project,
                remarks,
                debit: -value,
                is_opening,
                ..Line::default()
            };
            out.push(gl_dict(ctx, doctype, doc, &credit_line, row)?);
        }
        if difference.abs() > 1.0 / 10f64.powi(i32::try_from(precision).unwrap_or(2))
            && is_internal_transfer(doctype, doc)
        {
            rounding_entries(ctx, doctype, doc, row, &mut accounts, difference, &mut out)?;
        }
    }
    for warehouse in unlinked {
        if record(ctx, "Warehouse", &warehouse)?.is_some_and(|w| set(&w, "company").is_some()) {
            return throw(format!(
                "Warehouse {warehouse} is not linked to any account, please mention the account in the warehouse \
                 record or set default inventory account in company {}.",
                text(doc, "company")
            ));
        }
    }
    if options.book_expenses_added_to_stock {
        expenses_added_entries(ctx, doctype, doc, &items, &ledger, &mut out)?;
    }
    Ok(out)
}

/// Selisih pembulatan transfer internal ke akun harga pokok default company.
fn rounding_entries(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    row: &Value,
    accounts: &mut InventoryAccounts,
    difference: f64,
    out: &mut Vec<Posting>,
) -> Result<()> {
    let field = if flag(doc, "is_internal_customer") {
        "target_warehouse"
    } else {
        "warehouse"
    };
    let inventory = get_inventory_account(ctx, doc, row, accounts, field)?.unwrap_or_default();
    let Some(expense) = owned(&company(ctx, doc)?, "default_expense_account") else {
        return throw(format!(
            "Please set default cost of goods sold account in company {} for booking rounding gain and loss \
             during stock transfer",
            bold(text(doc, "company"))
        ));
    };
    let is_opening = set(row, "is_opening")
        .or_else(|| set(doc, "is_opening"))
        .unwrap_or("No")
        .to_string();
    let debit_line = Line {
        account: &expense,
        against: &inventory.account,
        cost_center: set(row, "cost_center"),
        project: owned(row, "project").or_else(|| owned(doc, "project")),
        remarks: "Rounding gain/loss Entry for Stock Transfer".into(),
        debit: difference,
        is_opening: is_opening.clone(),
        account_currency: Some(&inventory.currency),
        ..Line::default()
    };
    out.push(gl_dict(ctx, doctype, doc, &debit_line, row)?);
    let credit_line = Line {
        account: &inventory.account,
        against: &expense,
        cost_center: set(row, "cost_center"),
        project: owned(row, "project").or_else(|| owned(doc, "project")),
        remarks: "Rounding gain/loss Entry for Stock Transfer".into(),
        credit: difference,
        is_opening,
        ..Line::default()
    };
    out.push(gl_dict(ctx, doctype, doc, &credit_line, row)?);
    Ok(())
}

/// `StockController.get_gl_entries`: [`compose`] lalu `process_gl_map`.
pub fn get_gl_entries(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    accounts: InventoryAccounts,
    options: &GlOptions,
) -> Result<Vec<Posting>> {
    let gl_map = compose(ctx, doctype, doc, accounts, options)?;
    process_gl_map(ctx, gl_map, true)
}

/// `StockController.make_gl_entries`: posting GL saat submit, pembalikan saat cancel. Hanya untuk company dengan
/// perpetual inventory (atau akuntansi provisional dan aset).
pub fn make_gl_entries(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value, options: &GlOptions) -> Result<()> {
    let docstatus = int(doc, "docstatus");
    if docstatus == 2 {
        let name = text(doc, "name").to_string();
        return reverse_gl_entries(ctx, doctype, &name, PostingOptions::default());
    }
    let company_row = company(ctx, doc)?;
    let asset = rows(doc, "items").iter().any(|r| flag(r, "is_fixed_asset"));
    let mut has_stock = !rows(doc, "packed_items").is_empty();
    for row in rows(doc, "items") {
        if has_stock {
            break;
        }
        has_stock = record(ctx, "Item", text(row, "item_code"))?.is_some_and(|i| flag(&i, "is_stock_item"));
    }
    let perpetual = has_stock && flag(&company_row, "enable_perpetual_inventory");
    let accounts = if perpetual {
        get_inventory_account_map(ctx, doc)?
    } else {
        InventoryAccounts::new()
    };
    let provisional = flag(&company_row, "enable_provisional_accounting_for_non_stock_items");
    if docstatus == 1 && (perpetual || provisional || asset) {
        let gl_map = get_gl_entries(ctx, doctype, doc, accounts, options)?;
        post_gl_entries(ctx, gl_map, PostingOptions::default())?;
    }
    Ok(())
}
