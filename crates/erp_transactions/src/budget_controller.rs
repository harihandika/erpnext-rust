//! `BudgetValidation` (`controllers/budget_controller.py`): cek anggaran saat Purchase Order atau Material Request
//! disubmit ([`validate_document`]) dan saat GL Entry akan diposting ([`validate_gl_map`]).
//!
//! Kedua fungsi dipanggil pemilik dokumen: Buying (`on_submit`) dan posting GL (`make_gl_entries`). Tanpa DocType
//! `Budget` di registri, tidak ada yang diperiksa. Pelanggaran `Stop` menjadi error [`BUDGET_ERROR`]; `Warn`
//! (dan pengguna dengan peran penyetuju anggaran) dikirim lewat `msgprint`.

use std::collections::HashMap;

use erp_accounts_core::controllers::get_fiscal_year;
use frappe_core::format::fmt_money;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::num::flt;
use frappe_core::{Ctx, Error, Result, permissions};

use crate::value::{date, flag, float, int, precision, record, round, rows, set, text};

/// Jenis error anggaran terlampaui (`BudgetError`).
pub const BUDGET_ERROR: &str = "BudgetError";
/// Jenis error bila transaksi lain mengubah komitmen anggaran (`BudgetCheckConflictError`); boleh diulang.
pub const BUDGET_CHECK_CONFLICT_ERROR: &str = "BudgetCheckConflictError";

const BUDGET: &str = "Budget";
const TITLE: &str = "Budget Exceeded";

/// Field aksi per kategori anggaran (`CATEGORY_ACTION_FIELDS`).
const CATEGORY_ACTION_FIELDS: [(&str, [&str; 2]); 4] = [
    (
        "applicable_on_material_request",
        [
            "action_if_annual_budget_exceeded_on_mr",
            "action_if_accumulated_monthly_budget_exceeded_on_mr",
        ],
    ),
    (
        "applicable_on_purchase_order",
        [
            "action_if_annual_budget_exceeded_on_po",
            "action_if_accumulated_monthly_budget_exceeded_on_po",
        ],
    ),
    (
        "applicable_on_booking_actual_expenses",
        [
            "action_if_annual_budget_exceeded",
            "action_if_accumulated_monthly_budget_exceeded",
        ],
    ),
    (
        "applicable_on_cumulative_expense",
        [
            "action_if_annual_exceeded_on_cumulative_expense",
            "action_if_accumulated_monthly_exceeded_on_cumulative_expense",
        ],
    ),
];

/// `(field dimensi, nilai dimensi, akun)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    field: String,
    dimension: String,
    account: String,
}

#[derive(Debug)]
struct Scope {
    company: String,
    fiscal_year: String,
    start: NaiveDate,
    end: NaiveDate,
    doc_date: NaiveDate,
    precision: u32,
    currency: String,
    approver: bool,
}

/// Nilai satu kunci anggaran.
#[derive(Debug, Default)]
struct Amounts {
    budget: f64,
    accumulated: f64,
    ordered: f64,
    requested: f64,
    actual: f64,
    /// Debit - kredit baris GL yang akan diposting.
    current_actual: f64,
}

/// Cek anggaran Purchase Order atau Material Request. DocType lain tidak diperiksa.
pub fn validate_document(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<()> {
    if !matches!(doctype, "Purchase Order" | "Material Request") {
        return Ok(());
    }
    let Some(doc_date) = date(doc, "transaction_date") else {
        return Ok(());
    };
    let items: Vec<&Value> = rows(doc, "items").iter().collect();
    validate(ctx, text(doc, "company"), doc_date, &items, false)
}

/// Cek anggaran atas baris GL yang akan diposting (satu company dan tahun buku, seperti Python).
pub fn validate_gl_map(ctx: &mut Ctx<'_>, gl_map: &[Value]) -> Result<()> {
    let Some(first) = gl_map.first() else {
        return Ok(());
    };
    let Some(doc_date) = date(first, "posting_date") else {
        return Ok(());
    };
    let entries: Vec<&Value> = gl_map.iter().collect();
    validate(ctx, text(first, "company"), doc_date, &entries, true)
}

/// Fieldname semua dimensi akuntansi.
fn dimensions(ctx: &mut Ctx<'_>) -> Result<Vec<String>> {
    let mut fields = Vec::new();
    if ctx.registry.has("Accounting Dimension") {
        for row in ctx.store.find("Accounting Dimension", &[])? {
            let row = Value::Object(row);
            if let Some(field) = set(&row, "fieldname") {
                fields.push(field.to_string());
            }
        }
    }
    fields.extend(["cost_center".to_string(), "project".to_string()]);
    Ok(fields)
}

fn has_field(ctx: &Ctx<'_>, doctype: &str, field: &str) -> bool {
    ctx.registry.has(doctype) && ctx.doctype(doctype).is_ok_and(|m| m.field(field).is_some())
}

fn find(ctx: &mut Ctx<'_>, doctype: &str, filters: &[(&str, Value)]) -> Result<Vec<Value>> {
    if !ctx.registry.has(doctype) {
        return Ok(Vec::new());
    }
    Ok(ctx
        .store
        .find(doctype, filters)?
        .into_iter()
        .map(Value::Object)
        .collect())
}

/// Anggaran submit company yang periodenya memuat tanggal dokumen.
fn budgets(ctx: &mut Ctx<'_>, company: &str, doc_date: NaiveDate) -> Result<Vec<Value>> {
    let filters = [("docstatus", json!(1)), ("company", json!(company))];
    let mut found = find(ctx, BUDGET, &filters)?;
    found.retain(|b| {
        date(b, "budget_start_date").is_some_and(|d| d <= doc_date)
            && date(b, "budget_end_date").is_some_and(|d| d >= doc_date)
    });
    found.sort_by(|a, b| text(a, "name").cmp(text(b, "name")));
    Ok(found)
}

/// Simpul pohon dimensi anggaran beserta turunannya; untuk simpul daun hanya dirinya.
fn dimension_nodes(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Vec<String>> {
    let tree = ctx.registry.has(doctype) && ctx.doctype(doctype).is_ok_and(|m| m.is_tree);
    let Some(node) = record(ctx, doctype, name)?.filter(|n| tree && flag(n, "is_group")) else {
        return Ok(vec![name.to_string()]);
    };
    let (lft, rgt) = (int(&node, "lft"), int(&node, "rgt"));
    Ok(find(ctx, doctype, &[])?
        .iter()
        .filter(|r| int(r, "lft") >= lft && int(r, "rgt") <= rgt)
        .map(|r| text(r, "name").to_string())
        .collect())
}

/// Kunci anggaran; anggaran berikutnya menimpa kunci yang sama tanpa memindah urutannya.
fn budget_keys(ctx: &mut Ctx<'_>, budgets: &[Value]) -> Result<Vec<(Key, usize)>> {
    let mut keys: Vec<(Key, usize)> = Vec::new();
    for (index, budget) in budgets.iter().enumerate() {
        let against = text(budget, "budget_against");
        let field = against.replace(' ', "_").to_lowercase();
        let dimension = text(budget, &field);
        for node in dimension_nodes(ctx, against, dimension)? {
            let key = Key {
                field: field.clone(),
                dimension: node,
                account: text(budget, "account").to_string(),
            };
            match keys.iter_mut().find(|(k, _)| *k == key) {
                Some(found) => found.1 = index,
                None => keys.push((key, index)),
            }
        }
    }
    Ok(keys)
}

fn expense(rows: &[&Value]) -> f64 {
    rows.iter().map(|r| float(r, "debit") - float(r, "credit")).sum()
}

fn in_year(scope: &Scope, row: &Value, field: &str) -> bool {
    date(row, field).is_some_and(|d| d >= scope.start && d <= scope.end)
}

fn validate(ctx: &mut Ctx<'_>, company: &str, doc_date: NaiveDate, items: &[&Value], gl: bool) -> Result<()> {
    if !ctx.registry.has(BUDGET) {
        return Ok(());
    }
    let budgets = budgets(ctx, company, doc_date)?;
    if budgets.is_empty() {
        return Ok(());
    }
    let account_field = if gl { "account" } else { "expense_account" };
    let mut item_map: HashMap<Key, Vec<&Value>> = HashMap::new();
    let dimensions = dimensions(ctx)?;
    for &item in items {
        for field in &dimensions {
            if let Some(dimension) = set(item, field) {
                let key = Key {
                    field: field.clone(),
                    dimension: dimension.to_string(),
                    account: text(item, account_field).to_string(),
                };
                item_map.entry(key).or_default().push(item);
            }
        }
    }

    let precision = precision(ctx, BUDGET, "budget_amount");
    let mut checked = Vec::new();
    for (key, index) in budget_keys(ctx, &budgets)? {
        let (Some(rows), Some(budget)) = (item_map.get(&key), budgets.get(index)) else {
            continue;
        };
        // Refund dan pembalikan mengurangi beban, jadi boleh meski anggaran sudah terlampaui.
        if gl && round(ctx, expense(rows), precision) <= 0.0 {
            continue;
        }
        checked.push((key, budget, if gl { expense(rows) } else { 0.0 }));
    }
    if checked.is_empty() {
        return Ok(());
    }

    let (fiscal_year, start, end) = get_fiscal_year(ctx, doc_date, None)?;
    let company_row = record(ctx, "Company", company)?.unwrap_or(Value::Null);
    let approver = match set(&company_row, "exception_budget_approver_role") {
        Some(role) => {
            let user = ctx.user.clone();
            permissions::roles(ctx, &user)?.iter().any(|r| r == role)
        }
        None => false,
    };
    let scope = Scope {
        company: company.to_string(),
        fiscal_year,
        start,
        end,
        doc_date,
        precision,
        currency: text(&company_row, "default_currency").to_string(),
        approver,
    };

    claim_budgets(ctx, &checked.iter().map(|(_, b, _)| *b).collect::<Vec<_>>())?;

    for (key, budget, current) in checked {
        let mut amounts = Amounts {
            budget: float(budget, "budget_amount"),
            accumulated: accumulated_budget(ctx, &scope, text(budget, "name"))?,
            ordered: ordered_amount(ctx, &scope, &key)?,
            requested: requested_amount(ctx, &scope, &key)?,
            ..Amounts::default()
        };
        // Pemeriksaan awal sebelum ledger dibaca, lalu sekali lagi dengan pengeluaran aktual.
        handle_actions(ctx, &scope, &key, budget, &amounts)?;
        amounts.current_actual = current;
        amounts.actual = actual_expense(ctx, &scope, &key)?;
        handle_actions(ctx, &scope, &key, budget, &amounts)?;
    }
    Ok(())
}

/// Ada kategori yang berlaku dengan aksi `Stop` (`has_stop_action`).
fn has_stop_action(budget: &Value) -> bool {
    CATEGORY_ACTION_FIELDS.iter().any(|(applicable, fields)| {
        flag(budget, applicable) && fields.iter().any(|f| text(budget, f) == "Stop")
    })
}

/// `claim_budgets`: kunci baris anggaran ber-`Stop` dan naikkan `commitment_version`, agar dua transaksi serentak
/// tidak sama-sama lolos.
fn claim_budgets(ctx: &mut Ctx<'_>, budgets: &[&Value]) -> Result<()> {
    let mut names: Vec<&str> = budgets
        .iter()
        .filter(|b| has_stop_action(b))
        .map(|b| text(b, "name"))
        .collect();
    names.sort_unstable();
    names.dedup();
    if names.is_empty() || !has_field(ctx, BUDGET, "commitment_version") {
        return Ok(());
    }
    let mut changed = Vec::new();
    let mut locked = Vec::new();
    for name in names {
        let seen = record(ctx, BUDGET, name)?.map_or(0, |r| int(&r, "commitment_version"));
        let version = ctx
            .store
            .find_for_update(BUDGET, &[("name", json!(name))])?
            .into_iter()
            .next()
            .map_or(0, |r| int(&Value::Object(r), "commitment_version"));
        if seen != version {
            changed.push(name);
        }
        locked.push((name, version));
    }
    if !changed.is_empty() {
        return Err(Error::validation_kind(
            BUDGET_CHECK_CONFLICT_ERROR,
            format!(
                "Another transaction changed the committed amount of Budget {}. Please try again.",
                changed.join(", ")
            ),
        ));
    }
    for (name, version) in locked {
        let mut update = frappe_core::Row::new();
        update.insert("name".into(), json!(name));
        update.insert("commitment_version".into(), json!(version + 1));
        ctx.store.update(BUDGET, update)?;
    }
    Ok(())
}

/// `get_accumulated_monthly_budget`: jumlah distribusi anggaran sampai tanggal dokumen.
fn accumulated_budget(ctx: &mut Ctx<'_>, scope: &Scope, budget: &str) -> Result<f64> {
    Ok(find(ctx, "Budget Distribution", &[("parent", json!(budget))])?
        .iter()
        .filter(|r| date(r, "start_date").is_some_and(|d| d <= scope.doc_date))
        .map(|r| float(r, "amount"))
        .sum())
}

/// Dokumen induk yang submit, milik company, dengan tanggal di tahun buku; dibaca sekali per nama.
fn parent_in_scope(
    ctx: &mut Ctx<'_>,
    scope: &Scope,
    doctype: &str,
    name: &str,
    cache: &mut HashMap<String, Option<Value>>,
) -> Result<Option<Value>> {
    if let Some(found) = cache.get(name) {
        return Ok(found.clone());
    }
    let found = record(ctx, doctype, name)?.filter(|p| {
        int(p, "docstatus") == 1
            && text(p, "company") == scope.company
            && in_year(scope, p, "transaction_date")
    });
    cache.insert(name.to_string(), found.clone());
    Ok(found)
}

/// Baris item dokumen pesanan untuk akun dan dimensi anggaran.
fn matching_items(ctx: &mut Ctx<'_>, doctype: &str, key: &Key) -> Result<Vec<Value>> {
    if !has_field(ctx, doctype, &key.field) || !has_field(ctx, doctype, "expense_account") {
        return Ok(Vec::new());
    }
    let filters = [
        ("expense_account", json!(key.account)),
        (key.field.as_str(), json!(key.dimension)),
    ];
    find(ctx, doctype, &filters)
}

/// Nilai Purchase Order yang belum ditagih (`get_ordered_amount`).
fn ordered_amount(ctx: &mut Ctx<'_>, scope: &Scope, key: &Key) -> Result<f64> {
    let mut cache = HashMap::new();
    let mut total = 0.0;
    for item in matching_items(ctx, "Purchase Order Item", key)? {
        let Some(order) = parent_in_scope(ctx, scope, "Purchase Order", text(&item, "parent"), &mut cache)?
        else {
            continue;
        };
        let (amount, billed) = (float(&item, "amount"), float(&item, "billed_amt"));
        if text(&order, "status") == "Closed" || amount <= billed || flag(&item, "closed") {
            continue;
        }
        let unbilled = amount - billed;
        total += if amount == 0.0 {
            let rate = float(&order, "conversion_rate");
            unbilled * if rate == 0.0 { 1.0 } else { rate }
        } else {
            unbilled * float(&item, "base_net_amount") / amount
        };
    }
    Ok(total)
}

/// Nilai Material Request pembelian yang belum dipesan (`get_requested_amount`).
fn requested_amount(ctx: &mut Ctx<'_>, scope: &Scope, key: &Key) -> Result<f64> {
    let mut cache = HashMap::new();
    let mut total = 0.0;
    for item in matching_items(ctx, "Material Request Item", key)? {
        let Some(request) =
            parent_in_scope(ctx, scope, "Material Request", text(&item, "parent"), &mut cache)?
        else {
            continue;
        };
        let (stock_qty, ordered) = (float(&item, "stock_qty"), float(&item, "ordered_qty"));
        let conversion = float(&item, "conversion_factor");
        if text(&request, "material_request_type") != "Purchase"
            || text(&request, "status") == "Stopped"
            || stock_qty <= ordered
            || conversion == 0.0
        {
            continue;
        }
        total += (stock_qty - ordered) * float(&item, "rate") / conversion;
    }
    Ok(total)
}

/// Debit - kredit GL Entry tahun buku ini (`get_actual_expense`).
fn actual_expense(ctx: &mut Ctx<'_>, scope: &Scope, key: &Key) -> Result<f64> {
    if !has_field(ctx, "GL Entry", &key.field) {
        return Ok(0.0);
    }
    let filters = [
        ("account", json!(key.account)),
        ("company", json!(scope.company)),
        ("fiscal_year", json!(scope.fiscal_year)),
        ("is_cancelled", json!(0)),
        (key.field.as_str(), json!(key.dimension)),
    ];
    Ok(find(ctx, "GL Entry", &filters)?
        .iter()
        .filter(|r| in_year(scope, r, "posting_date"))
        .map(|r| float(r, "debit") - float(r, "credit"))
        .sum())
}

fn money(ctx: &mut Ctx<'_>, scope: &Scope, amount: f64) -> Result<String> {
    fmt_money(ctx, flt(&Value::from(amount)), None, Some(&scope.currency))
}

/// `frappe.unscrub`.
fn unscrub(field: &str) -> String {
    field
        .split('_')
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn execute_action(ctx: &mut Ctx<'_>, scope: &Scope, action: &str, message: String) -> Result<()> {
    if scope.approver || action == "Warn" {
        ctx.msgprint_with(message, TITLE, None);
        return Ok(());
    }
    if action == "Stop" {
        return Err(Error::validation_kind(BUDGET_ERROR, message));
    }
    Ok(())
}

/// Anggaran satu kategori (`handle_individual_doctype_action`); `category` = (field berlaku, aksi tahunan, aksi
/// bulanan).
fn handle_category(
    ctx: &mut Ctx<'_>,
    scope: &Scope,
    key: &Key,
    budget: &Value,
    category: &(&str, [&str; 2]),
    (spent, amounts): (f64, &Amounts),
) -> Result<()> {
    let (applicable, [annual, monthly]) = category;
    if !flag(budget, applicable) {
        return Ok(());
    }
    let against = unscrub(&key.field);
    for (label, limit, action) in [
        ("Annual Budget", amounts.budget, annual),
        ("Accumulated Monthly Budget", amounts.accumulated, monthly),
    ] {
        let diff = round(ctx, spent - limit, scope.precision);
        if diff > 0.0 {
            let message = format!(
                "{label} for Account {} against {against}: {} is {}. It will be exceeded by {}",
                key.account,
                key.dimension,
                money(ctx, scope, limit)?,
                money(ctx, scope, diff)?
            );
            execute_action(ctx, scope, text(budget, action), message)?;
        }
    }
    Ok(())
}

fn handle_actions(
    ctx: &mut Ctx<'_>,
    scope: &Scope,
    key: &Key,
    budget: &Value,
    amounts: &Amounts,
) -> Result<()> {
    let [requests, orders, actuals, _] = &CATEGORY_ACTION_FIELDS;
    handle_category(ctx, scope, key, budget, orders, (amounts.ordered, amounts))?;
    handle_category(ctx, scope, key, budget, requests, (amounts.requested, amounts))?;
    let actual = amounts.actual + amounts.current_actual;
    handle_category(ctx, scope, key, budget, actuals, (actual, amounts))?;
    handle_cumulative(ctx, scope, key, budget, amounts)
}

/// PO + Material Request + pengeluaran aktual digabung.
fn handle_cumulative(
    ctx: &mut Ctx<'_>,
    scope: &Scope,
    key: &Key,
    budget: &Value,
    amounts: &Amounts,
) -> Result<()> {
    if !flag(budget, "applicable_on_cumulative_expense") {
        return Ok(());
    }
    let mut sources = Vec::new();
    for (applicable, used, name) in [
        (
            "applicable_on_purchase_order",
            amounts.ordered,
            "'Purchase Order'",
        ),
        (
            "applicable_on_material_request",
            amounts.requested,
            "'Material Request'",
        ),
        (
            "applicable_on_booking_actual_expenses",
            amounts.actual,
            "'Actual Expense'",
        ),
    ] {
        if flag(budget, applicable) && used != 0.0 {
            sources.push(name);
        }
    }
    if amounts.current_actual != 0.0 {
        sources.push("'This Document'");
    }
    let spent = amounts.ordered + amounts.requested + amounts.actual + amounts.current_actual;
    let against = unscrub(&key.field);
    for (label, limit, action) in [
        (
            "Accumulated Monthly Budget",
            amounts.accumulated,
            "action_if_accumulated_monthly_exceeded_on_cumulative_expense",
        ),
        (
            "Annual Budget",
            amounts.budget,
            "action_if_annual_exceeded_on_cumulative_expense",
        ),
    ] {
        let diff = round(ctx, spent - limit, scope.precision);
        if diff > 0.0 {
            let message = format!(
                "{label} for Account {} against {against} {} is {}. It will be collectively ({}) exceeded by {}",
                key.account,
                key.dimension,
                money(ctx, scope, limit)?,
                sources.join("+"),
                money(ctx, scope, diff)?
            );
            execute_action(ctx, scope, text(budget, action), message)?;
        }
    }
    Ok(())
}
