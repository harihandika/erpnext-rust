//! Posting General Ledger (ACC-04-008). Port `erpnext/accounts/general_ledger.py`, `services/gl_validator.py`, dan
//! pembuatan Payment Ledger Entry dari `accounts/utils.py`.
//!
//! Alur: [`make_gl_entries`] menerima peta GL dari dokumen transaksi, menggabungkan baris serupa, membalik nilai
//! negatif, menyeimbangkan selisih pembulatan ke akun Round Off, lalu menulis `GL Entry` (submit) dan
//! `Payment Ledger Entry`. [`reverse_gl_entries`] membatalkan posting satu voucher.
//!
//! Belum: anggaran (budget), alokasi Cost Center, entri penyeimbang Accounting Dimension, Accounting Dimension
//! Filter, buku besar immutable, partial cancel, dan CWIP.

use frappe_core::document::{self, Controller};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::meta::{DocStatus, DocTypeInfo};
use frappe_core::num::{Rounding, cint, flt, rounded};
use frappe_core::query::{self, Filter, ListQuery};
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Error, Result, permissions};

use crate::controllers::{company_row, get_fiscal_year};
use crate::*;

/// Satu baris peta GL: isi `GL Entry` beserta flag yang tidak disimpan.
#[derive(Debug, Clone, Default)]
pub struct Posting {
    /// Field GL Entry.
    pub entry: GlEntry,
    /// `_skip_merge`: jangan digabung dengan baris lain.
    pub skip_merge: bool,
    /// `post_net_value`: debit dan kredit dinetokan.
    pub post_net_value: bool,
}

impl From<GlEntry> for Posting {
    fn from(entry: GlEntry) -> Posting {
        Posting {
            entry,
            ..Posting::default()
        }
    }
}

/// Pilihan posting.
#[derive(Debug, Clone, Copy)]
pub struct PostingOptions {
    /// `merge_entries`.
    pub merge_entries: bool,
    /// `adv_adj`: penyesuaian uang muka, melewati cek pembekuan.
    pub adv_adj: bool,
    /// Perbarui `outstanding_amount` voucher lawan.
    pub update_outstanding: bool,
}

impl Default for PostingOptions {
    fn default() -> Self {
        PostingOptions {
            merge_entries: true,
            adv_adj: false,
            update_outstanding: true,
        }
    }
}

fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn flag(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(|v| cint(v, 0) != 0)
}

fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

fn voucher(e: &GlEntry) -> (String, String) {
    (s(&e.voucher_type).to_string(), s(&e.voucher_no).to_string())
}

/// Presisi mata uang (field `debit` GL Entry).
fn precision(ctx: &Ctx<'_>) -> u32 {
    ctx.numbers
        .currency_precision
        .unwrap_or(ctx.numbers.number_format_precision)
}

fn round(ctx: &Ctx<'_>, value: Decimal, precision: u32) -> Decimal {
    let method: Rounding = ctx.numbers.rounding;
    rounded(value, precision, method)
}

/// `is_exchange_gain_loss`: Journal Entry selisih kurs boleh bernilai nol dan tidak seimbang.
fn exchange_gain_loss(ctx: &mut Ctx<'_>, voucher_type: &str, voucher_no: &str) -> Result<bool> {
    if voucher_type != "Journal Entry" || !ctx.registry.has("Journal Entry") {
        return Ok(false);
    }
    Ok(store::get(ctx.store, "Journal Entry", voucher_no)?
        .is_some_and(|r| text(&r, "voucher_type") == "Exchange Gain Or Loss"))
}

/// `get_accounting_dimensions()`: fieldname Accounting Dimension yang aktif.
pub fn dimension_fields(ctx: &mut Ctx<'_>) -> Result<Vec<String>> {
    if !ctx.registry.has("Accounting Dimension") {
        return Ok(Vec::new());
    }
    Ok(ctx
        .store
        .find("Accounting Dimension", &[("disabled", Value::from(0))])?
        .iter()
        .map(|r| text(r, "fieldname").to_string())
        .filter(|f| !f.is_empty())
        .collect())
}

fn merge_key(entry: &GlEntry, dimensions: &[String]) -> Vec<String> {
    let extra = |k: &str| {
        entry.extra.get(k).map_or_else(String::new, |v| {
            v.as_str().map_or_else(|| v.to_string(), str::to_string)
        })
    };
    let mut key = vec![
        s(&entry.account).to_string(),
        s(&entry.cost_center).to_string(),
        s(&entry.party).to_string(),
        s(&entry.party_type).to_string(),
        s(&entry.voucher_detail_no).to_string(),
        s(&entry.against_voucher).to_string(),
        s(&entry.against_voucher_type).to_string(),
        s(&entry.project).to_string(),
        s(&entry.finance_book).to_string(),
        s(&entry.voucher_no).to_string(),
        extra("advance_voucher_type"),
        extra("advance_voucher_no"),
    ];
    key.extend(dimensions.iter().map(|d| extra(d)));
    key
}

/// `merge_similar_entries`, lalu baris bernilai nol dibuang.
fn merge(ctx: &mut Ctx<'_>, gl_map: Vec<Posting>) -> Result<Vec<Posting>> {
    let dimensions = dimension_fields(ctx)?;
    let mut merged: Vec<(Option<Vec<String>>, Posting)> = Vec::new();
    for posting in gl_map {
        if posting.skip_merge {
            merged.push((None, posting));
            continue;
        }
        let key = merge_key(&posting.entry, &dimensions);
        match merged.iter_mut().find(|(k, _)| k.as_ref() == Some(&key)) {
            Some((_, same)) => {
                let (a, b) = (&mut same.entry, &posting.entry);
                a.debit += b.debit;
                a.debit_in_account_currency += b.debit_in_account_currency;
                a.debit_in_transaction_currency += b.debit_in_transaction_currency;
                a.credit += b.credit;
                a.credit_in_account_currency += b.credit_in_account_currency;
                a.credit_in_transaction_currency += b.credit_in_transaction_currency;
            }
            None => merged.push((Some(key), posting)),
        }
    }
    let p = precision(ctx);
    let mut out = Vec::new();
    for (_, posting) in merged {
        let e = &posting.entry;
        if !round(ctx, e.debit, p).is_zero()
            || !round(ctx, e.credit, p).is_zero()
            || exchange_gain_loss(ctx, s(&e.voucher_type), s(&e.voucher_no))?
        {
            out.push(posting);
        }
    }
    Ok(out)
}

/// `toggle_debit_credit_if_negative`.
pub fn toggle_negative(posting: &mut Posting) {
    let net = posting.post_net_value;
    let e = &mut posting.entry;
    for (debit, credit) in [
        (&mut e.debit, &mut e.credit),
        (
            &mut e.debit_in_account_currency,
            &mut e.credit_in_account_currency,
        ),
        (
            &mut e.debit_in_transaction_currency,
            &mut e.credit_in_transaction_currency,
        ),
    ] {
        if *debit < Decimal::ZERO && *credit < Decimal::ZERO && debit == credit {
            *debit = -*debit;
            *credit = -*credit;
        }
        if *debit < Decimal::ZERO {
            *credit -= *debit;
            *debit = Decimal::ZERO;
        }
        if *credit < Decimal::ZERO {
            *debit -= *credit;
            *credit = Decimal::ZERO;
        }
        if net && !debit.is_zero() && !credit.is_zero() {
            if *debit > *credit {
                *debit -= *credit;
                *credit = Decimal::ZERO;
            } else {
                *credit -= *debit;
                *debit = Decimal::ZERO;
            }
        }
    }
}

/// `get_cost_center_allocation_data`: (cost center, persen) Cost Center Allocation yang berlaku.
pub fn cost_center_allocation(
    ctx: &mut Ctx<'_>,
    company: &str,
    posting_date: Option<NaiveDate>,
    cost_center: &str,
) -> Result<Vec<(String, Decimal)>> {
    if cost_center.is_empty() || !ctx.registry.has("Cost Center Allocation") {
        return Ok(Vec::new());
    }
    let date = posting_date.map(|d| d.to_string()).unwrap_or_default();
    let filters = vec![
        Filter::eq("docstatus", 1),
        Filter::eq("company", company),
        Filter::new("valid_from", "<=", date),
        Filter::eq("main_cost_center", cost_center),
    ];
    let found = query::get_all(
        ctx,
        "Cost Center Allocation",
        &ListQuery::filtered(filters)
            .fields(&["name"])
            .order_by("valid_from desc, creation desc")
            .limit(1),
    )?;
    let Some(name) = found.first().map(|r| text(r, "name").to_string()) else {
        return Ok(Vec::new());
    };
    let mut rows = ctx.store.find(
        "Cost Center Allocation Percentage",
        &[("parent", Value::from(name.as_str()))],
    )?;
    rows.sort_by_key(|r| r.get("idx").map_or(0, |v| cint(v, 0)));
    Ok(rows
        .iter()
        .map(|r| {
            (
                text(r, "cost_center").to_string(),
                flt(r.get("percentage").unwrap_or(&Value::Null)),
            )
        })
        .collect())
}

/// `distribute_gl_based_on_cost_center_allocation`: baris dengan cost center utama dipecah per persentase.
fn distribute_by_allocation(ctx: &mut Ctx<'_>, gl_map: Vec<Posting>) -> Result<Vec<Posting>> {
    if !ctx.registry.has("Cost Center Allocation") {
        return Ok(gl_map);
    }
    let company = s(&gl_map[0].entry.company).to_string();
    let date = gl_map[0].entry.posting_date;
    let round_off_account = text(&company_row(ctx, &company)?, "round_off_account").to_string();
    let p = precision(ctx);
    let mut out = Vec::with_capacity(gl_map.len());
    for mut posting in gl_map {
        let allocation = cost_center_allocation(ctx, &company, date, s(&posting.entry.cost_center))?;
        if allocation.is_empty() {
            out.push(posting);
            continue;
        }
        if s(&posting.entry.account) == round_off_account {
            posting.entry.cost_center = Some(allocation[0].0.clone());
            out.push(posting);
            continue;
        }
        // split_gl_entry_by_cost_center_allocation
        let e = &posting.entry;
        let source = [
            e.debit,
            e.credit,
            e.debit_in_account_currency,
            e.credit_in_account_currency,
            e.debit_in_transaction_currency,
            e.credit_in_transaction_currency,
        ];
        let mut cumulative = Decimal::ZERO;
        let mut allocated = [Decimal::ZERO; 6];
        for (cost_center, percentage) in allocation {
            cumulative += percentage;
            let parts: Vec<Decimal> = source
                .iter()
                .zip(allocated.iter_mut())
                .map(|(value, done)| {
                    let till_now = round(ctx, *value * cumulative / Decimal::from(100), p);
                    let part = round(ctx, till_now - *done, p);
                    *done = till_now;
                    part
                })
                .collect();
            let mut split = posting.clone();
            let e = &mut split.entry;
            e.cost_center = Some(cost_center);
            e.debit = parts[0];
            e.credit = parts[1];
            e.debit_in_account_currency = parts[2];
            e.credit_in_account_currency = parts[3];
            e.debit_in_transaction_currency = parts[4];
            e.credit_in_transaction_currency = parts[5];
            out.push(split);
        }
    }
    Ok(out)
}

/// `process_gl_map`.
pub fn process_gl_map(ctx: &mut Ctx<'_>, gl_map: Vec<Posting>, merge_entries: bool) -> Result<Vec<Posting>> {
    let gl_map = if !gl_map.is_empty() && s(&gl_map[0].entry.voucher_type) != "Period Closing Voucher" {
        distribute_by_allocation(ctx, gl_map)?
    } else {
        gl_map
    };
    let mut gl_map = if merge_entries && !gl_map.is_empty() {
        merge(ctx, gl_map)?
    } else {
        gl_map
    };
    gl_map.iter_mut().for_each(toggle_negative);
    Ok(gl_map)
}

fn difference(ctx: &Ctx<'_>, gl_map: &mut [Posting], p: u32) -> (Decimal, Decimal) {
    let (mut diff, mut transaction) = (Decimal::ZERO, Decimal::ZERO);
    for posting in gl_map {
        let e = &mut posting.entry;
        e.debit = round(ctx, e.debit, p);
        e.credit = round(ctx, e.credit, p);
        diff += e.debit - e.credit;
        e.debit_in_transaction_currency = round(ctx, e.debit_in_transaction_currency, p);
        e.credit_in_transaction_currency = round(ctx, e.credit_in_transaction_currency, p);
        transaction += e.debit_in_transaction_currency - e.credit_in_transaction_currency;
    }
    (round(ctx, diff, p), round(ctx, transaction, p))
}

/// `make_round_off_gle`: selisih kecil dibebankan ke akun Round Off (atau menyesuaikan baris akun itu).
fn round_off(
    ctx: &mut Ctx<'_>,
    gl_map: &mut Vec<Posting>,
    diff: Decimal,
    transaction: Decimal,
) -> Result<()> {
    let first = gl_map[0].entry.clone();
    let company = company_row(ctx, s(&first.company))?;
    let (voucher_type, voucher_no) = voucher(&first);
    let mut cost_center = text(&company, "round_off_cost_center").to_string();
    let has_cost_center = ctx
        .registry
        .get(&voucher_type)
        .is_ok_and(|m| m.fields.iter().any(|f| f.fieldname == "cost_center"));
    if has_cost_center {
        if let Some(doc) = store::get(ctx.store, &voucher_type, &voucher_no)? {
            if !text(&doc, "cost_center").is_empty() {
                cost_center = text(&doc, "cost_center").to_string();
            }
        }
    }
    let round_off_account = text(&company, "round_off_account").to_string();
    if round_off_account.is_empty() {
        return throw(format!(
            "Please mention 'Round Off Account' in Company: {}",
            s(&first.company)
        ));
    }
    if cost_center.is_empty() {
        return throw(format!(
            "Please mention 'Round Off Cost Center' in Company: {}",
            s(&first.company)
        ));
    }
    let opening = gl_map.iter().any(|p| s(&p.entry.is_opening) == "Yes");
    let account = if opening {
        let account = text(&company, "round_off_for_opening").to_string();
        if account.is_empty() {
            return throw(format!(
                "Please set 'Round Off for Opening' in Company: {}",
                s(&first.company)
            ));
        }
        account
    } else {
        round_off_account
    };

    let p = precision(ctx);
    let (mut diff, mut transaction) = (diff, transaction);
    let existing = gl_map.iter().rposition(|g| s(&g.entry.account) == account); // Python: baris terakhir
    if voucher_type != "Period Closing Voucher" {
        for posting in gl_map.iter().filter(|g| s(&g.entry.account) == account) {
            let e = &posting.entry;
            if e.debit.is_zero() {
                diff += e.credit;
            } else {
                diff -= e.debit - e.credit;
            }
            transaction -= e.debit_in_transaction_currency - e.credit_in_transaction_currency;
        }
        diff = round(ctx, diff, p);
        let tiny = Decimal::new(1, p);
        if let Some(i) = existing {
            if diff.abs() < tiny {
                gl_map.remove(i);
                return Ok(());
            }
        }
    }
    let side = |value: Decimal| {
        let debit = if value < Decimal::ZERO {
            value.abs()
        } else {
            Decimal::ZERO
        };
        let credit = if value > Decimal::ZERO {
            value
        } else {
            Decimal::ZERO
        };
        (debit, credit)
    };
    let mut entry = match existing {
        Some(i) => gl_map[i].entry.clone(),
        None => GlEntry {
            voucher_type: first.voucher_type.clone(),
            voucher_no: first.voucher_no.clone(),
            company: first.company.clone(),
            posting_date: first.posting_date,
            remarks: first.remarks.clone(),
            ..GlEntry::default()
        },
    };
    let (debit, credit) = side(diff);
    entry.account = Some(account);
    entry.debit = debit;
    entry.credit = credit;
    entry.debit_in_account_currency = debit;
    entry.credit_in_account_currency = credit;
    let (debit, credit) = side(transaction);
    entry.debit_in_transaction_currency = debit;
    entry.credit_in_transaction_currency = credit;
    entry.cost_center = Some(cost_center);
    entry.party_type = None;
    entry.party = None;
    entry.is_opening = Some(if opening { "Yes" } else { "No" }.into());
    entry.against_voucher_type = None;
    entry.against_voucher = None;
    match existing {
        Some(i) => gl_map[i].entry = entry,
        None => gl_map.push(entry.into()),
    }
    Ok(())
}

/// `process_debit_credit_difference`.
pub fn balance_gl_map(ctx: &mut Ctx<'_>, gl_map: &mut Vec<Posting>) -> Result<()> {
    let p = precision(ctx);
    let (voucher_type, voucher_no) = voucher(&gl_map[0].entry);
    let allowance = if matches!(voucher_type.as_str(), "Journal Entry" | "Payment Entry") {
        Decimal::new(5, p)
    } else {
        Decimal::new(5, 1)
    };
    let unequal = |diff: Decimal| -> Result<()> {
        throw(format!(
            "Debit and Credit not equal for {voucher_type} #{voucher_no}. Difference is {diff}."
        ))
    };
    let (diff, transaction) = difference(ctx, gl_map, p);
    if diff.abs() > allowance {
        if !exchange_gain_loss(ctx, &voucher_type, &voucher_no)? {
            unequal(diff)?;
        }
    } else if diff.abs() >= Decimal::new(1, p) {
        round_off(ctx, gl_map, diff, transaction)?;
    }
    let (diff, _) = difference(ctx, gl_map, p);
    if diff.abs() > allowance && !exchange_gain_loss(ctx, &voucher_type, &voucher_no)? {
        unequal(diff)?;
    }
    Ok(())
}

fn validate_disabled_accounts(ctx: &mut Ctx<'_>, gl_map: &[Posting]) -> Result<()> {
    let mut used = Vec::new();
    for posting in gl_map {
        let account = s(&posting.entry.account);
        if account.is_empty() || used.iter().any(|a| a == account) {
            continue;
        }
        let disabled = store::get(ctx.store, Account::DOCTYPE, account)?
            .is_some_and(|a| flag(&a, "disabled") && !flag(&a, "is_group"));
        if disabled {
            used.push(account.to_string());
        }
    }
    if used.is_empty() {
        return Ok(());
    }
    throw(format!(
        "Cannot create accounting entries against disabled accounts: {}",
        used.join(", ")
    ))
}

fn has_role(ctx: &mut Ctx<'_>, role: &str) -> Result<bool> {
    if ctx.user == permissions::ADMINISTRATOR {
        return Ok(true);
    }
    let user = ctx.user.clone();
    Ok(permissions::roles(ctx, &user)?.iter().any(|r| r == role))
}

/// Nama Accounting Period yang menutup `doctype` pada `date`; `None` bila tidak ada atau pemakai dikecualikan.
fn closed_period(ctx: &mut Ctx<'_>, company: &str, date: &str, doctype: &str) -> Result<Option<String>> {
    let periods = ctx
        .store
        .find(AccountingPeriod::DOCTYPE, &[("company", Value::from(company))])?;
    for period in periods {
        let inside = text(&period, "start_date") <= date && text(&period, "end_date") >= date;
        if flag(&period, "disabled") || !inside {
            continue;
        }
        let name = text(&period, "name").to_string();
        let closed = ctx
            .store
            .find(ClosedDocument::DOCTYPE, &[("parent", Value::from(name.as_str()))])?
            .iter()
            .any(|d| flag(d, "closed") && text(d, "document_type") == doctype);
        if !closed {
            continue;
        }
        let exempt = text(&period, "exempted_role");
        if !exempt.is_empty() && has_role(ctx, exempt)? {
            return Ok(None);
        }
        return Ok(Some(name));
    }
    Ok(None)
}

fn closed_error(message: String) -> Error {
    Error::validation_kind("ClosedAccountingPeriod", message)
}

fn validate_accounting_period(ctx: &mut Ctx<'_>, entry: &GlEntry) -> Result<()> {
    let date = entry
        .posting_date
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_default();
    match closed_period(ctx, s(&entry.company), &date, s(&entry.voucher_type))? {
        Some(name) => Err(closed_error(format!(
            "You cannot create or cancel any accounting entries within the closed Accounting Period {name}"
        ))),
        None => Ok(()),
    }
}

/// `validate_accounting_period_on_doc_save` (event validate `period_closing_doctypes`): dokumen tidak boleh
/// disimpan pada periode yang menutup DocType-nya.
pub fn validate_accounting_period_on_doc_save(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    company: &str,
    date: Option<NaiveDate>,
) -> Result<()> {
    let Some(date) = date else {
        return Ok(());
    };
    match closed_period(ctx, company, &date.format("%Y-%m-%d").to_string(), doctype)? {
        Some(name) => Err(closed_error(format!(
            "You cannot create a {doctype} within the closed Accounting Period {name}"
        ))),
        None => Ok(()),
    }
}

/// `check_freezing_date`: tanggal sebelum `accounts_frozen_till_date` Company ditolak, kecuali role yang diizinkan.
pub fn check_freezing_date(
    ctx: &mut Ctx<'_>,
    date: Option<NaiveDate>,
    company: &str,
    adv_adj: bool,
) -> Result<()> {
    if adv_adj {
        return Ok(());
    }
    let row = company_row(ctx, company)?;
    let Ok(frozen) = NaiveDate::parse_from_str(text(&row, "accounts_frozen_till_date"), "%Y-%m-%d") else {
        return Ok(());
    };
    let role = text(&row, "role_allowed_for_frozen_entries").to_string();
    let allowed = !role.is_empty() && ctx.user != permissions::ADMINISTRATOR && has_role(ctx, &role)?;
    if date.is_some_and(|d| d <= frozen) && !allowed {
        return throw(format!(
            "You are not authorized to add or update entries before {}",
            frozen.format("%d-%m-%Y")
        ));
    }
    Ok(())
}

fn validate_against_pcv(
    ctx: &mut Ctx<'_>,
    opening: bool,
    date: Option<NaiveDate>,
    company: &str,
) -> Result<()> {
    if !ctx.registry.has("Period Closing Voucher") {
        return Ok(());
    }
    let closed = ctx.store.find(
        "Period Closing Voucher",
        &[("company", Value::from(company)), ("docstatus", Value::from(1))],
    )?;
    if opening && !closed.is_empty() {
        return throw(
            "A Period Closing Voucher is already submitted and an Opening Entry can no longer be created.",
        );
    }
    let last = closed
        .iter()
        .filter_map(|r| NaiveDate::parse_from_str(text(r, "period_end_date"), "%Y-%m-%d").ok())
        .max();
    if let Some(last) = last {
        if date.is_some_and(|d| d <= last) {
            return throw(format!(
                "Books have been closed until the period ending on {}. You cannot create/amend any accounting entries until this date.",
                last.format("%d-%m-%Y")
            ));
        }
    }
    Ok(())
}

/// Akun piutang/utang baris GL: `Some("Receivable" | "Payable")`.
fn party_account_type(ctx: &mut Ctx<'_>, account: &str) -> Result<Option<String>> {
    Ok(store::get(ctx.store, Account::DOCTYPE, account)?
        .map(|a| text(&a, "account_type").to_string())
        .filter(|t| matches!(t.as_str(), "Receivable" | "Payable")))
}

/// `get_payment_ledger_entries` + submit; saat cancel entri asli ditandai `delinked`.
fn payment_ledger(ctx: &mut Ctx<'_>, gl_map: &[GlEntry], cancel: bool) -> Result<()> {
    if !ctx.registry.has(PaymentLedgerEntry::DOCTYPE) {
        return Ok(());
    }
    let p = precision(ctx);
    let mut entries = Vec::new();
    let mut advances = Vec::new();
    for gle in gl_map {
        let Some(kind) = party_account_type(ctx, s(&gle.account))? else {
            continue;
        };
        let (debit, credit) = (round(ctx, gle.debit, p), round(ctx, gle.credit, p));
        let (mut amount, mut in_account) = if kind == "Receivable" {
            (
                debit - credit,
                gle.debit_in_account_currency - gle.credit_in_account_currency,
            )
        } else {
            (
                credit - debit,
                gle.credit_in_account_currency - gle.debit_in_account_currency,
            )
        };
        if cancel {
            amount = -amount;
            in_account = -in_account;
        }
        let or_own = |value: &Option<String>, own: &Option<String>| {
            value.clone().filter(|v| !v.is_empty()).or_else(|| own.clone())
        };
        let advance = |key: &str| {
            gle.extra
                .get(key)
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        if let (Some(kind), Some(name)) = (advance("advance_voucher_type"), advance("advance_voucher_no")) {
            // `get_advance_ledger_entry`
            let own = or_own(&gle.against_voucher_type, &gle.voucher_type) == gle.voucher_type
                && or_own(&gle.against_voucher, &gle.voucher_no) == gle.voucher_no;
            advances.push(AdvancePaymentLedgerEntry {
                company: gle.company.clone(),
                voucher_type: gle.voucher_type.clone(),
                voucher_no: gle.voucher_no.clone(),
                against_voucher_type: Some(kind),
                against_voucher_no: Some(name),
                amount: in_account,
                currency: gle.account_currency.clone(),
                event: Some(if own { "Submit" } else { "Adjustment" }.into()),
                delinked: cancel,
                ..AdvancePaymentLedgerEntry::default()
            });
        }
        entries.push(PaymentLedgerEntry {
            posting_date: gle.posting_date,
            company: gle.company.clone(),
            account_type: Some(kind),
            account: gle.account.clone(),
            party_type: gle.party_type.clone(),
            party: gle.party.clone(),
            project: gle.project.clone(),
            cost_center: gle.cost_center.clone(),
            finance_book: gle.finance_book.clone(),
            due_date: gle.due_date,
            voucher_type: gle.voucher_type.clone(),
            voucher_no: gle.voucher_no.clone(),
            voucher_detail_no: gle.voucher_detail_no.clone(),
            against_voucher_type: or_own(&gle.against_voucher_type, &gle.voucher_type),
            against_voucher_no: or_own(&gle.against_voucher, &gle.voucher_no),
            account_currency: gle.account_currency.clone(),
            amount,
            amount_in_account_currency: in_account,
            delinked: cancel,
            remarks: gle.remarks.clone(),
            ..PaymentLedgerEntry::default()
        });
    }
    for mut entry in entries {
        if cancel {
            // `delink_original_entry`
            let filters = [
                ("voucher_type", Value::from(s(&entry.voucher_type))),
                ("voucher_no", Value::from(s(&entry.voucher_no))),
                ("account", Value::from(s(&entry.account))),
                ("against_voucher_no", Value::from(s(&entry.against_voucher_no))),
            ];
            for original in ctx.store.find(PaymentLedgerEntry::DOCTYPE, &filters)? {
                store::set_value(
                    ctx.store,
                    PaymentLedgerEntry::DOCTYPE,
                    text(&original, "name"),
                    &[("delinked", Value::from(1))],
                )?;
            }
        }
        entry.base.docstatus = DocStatus::Submitted;
        ctx.with_flags(
            |f| {
                f.ignore_permissions = true;
                f.ignore_links |= cancel;
            },
            |ctx| document::insert(ctx, &mut entry),
        )?;
    }
    if !ctx.registry.has(AdvancePaymentLedgerEntry::DOCTYPE) {
        return Ok(());
    }
    for mut entry in advances {
        if cancel {
            delink_advances(
                ctx,
                &[
                    ("voucher_type", Value::from(s(&entry.voucher_type))),
                    ("voucher_no", Value::from(s(&entry.voucher_no))),
                    (
                        "against_voucher_type",
                        Value::from(s(&entry.against_voucher_type)),
                    ),
                    ("against_voucher_no", Value::from(s(&entry.against_voucher_no))),
                    ("event", Value::from(s(&entry.event))),
                ],
            )?;
        }
        entry.base.docstatus = DocStatus::Submitted;
        ctx.with_flags(
            |f| {
                f.ignore_permissions = true;
                // order dirujuk lintas crate, tidak selalu terdaftar
                f.ignore_links = true;
            },
            |ctx| document::insert(ctx, &mut entry),
        )?;
    }
    Ok(())
}

fn delink_advances(ctx: &mut Ctx<'_>, filters: &[(&str, Value)]) -> Result<()> {
    if !ctx.registry.has(AdvancePaymentLedgerEntry::DOCTYPE) {
        return Ok(());
    }
    for row in ctx.store.find(AdvancePaymentLedgerEntry::DOCTYPE, filters)? {
        store::set_value(
            ctx.store,
            AdvancePaymentLedgerEntry::DOCTYPE,
            text(&row, "name"),
            &[("delinked", Value::from(1)), ("event", Value::from("Cancel"))],
        )?;
    }
    Ok(())
}

/// Ganti Payment Ledger satu voucher dengan hasil `gl_map` terbarunya (rekonsiliasi: referensi voucher berubah
/// setelah submit, GL tetap).
pub fn repost_payment_ledger(
    ctx: &mut Ctx<'_>,
    voucher_type: &str,
    voucher_no: &str,
    gl_map: Vec<Posting>,
) -> Result<()> {
    ctx.transaction(|ctx| {
        // `_delete_pl_entries`
        ctx.store.delete(
            PaymentLedgerEntry::DOCTYPE,
            &[
                ("voucher_type", Value::from(voucher_type)),
                ("voucher_no", Value::from(voucher_no)),
            ],
        )?;
        if ctx.registry.has(AdvancePaymentLedgerEntry::DOCTYPE) {
            ctx.store.delete(
                AdvancePaymentLedgerEntry::DOCTYPE,
                &[
                    ("voucher_type", Value::from(voucher_type)),
                    ("voucher_no", Value::from(voucher_no)),
                ],
            )?;
        }
        let entries: Vec<GlEntry> = gl_map.iter().map(|p| p.entry.clone()).collect();
        payment_ledger(ctx, &entries, false)?;
        update_outstanding(ctx, &entries, PostingOptions::default())
    })
}

/// Lepas sisa Payment Ledger satu voucher yang dibatalkan dan hitung ulang outstanding voucher lawannya. Entri
/// hasil rekonsiliasi tidak ditemukan lewat GL Entry, yang masih menunjuk voucher lawan lama.
pub fn delink_payment_ledger(ctx: &mut Ctx<'_>, voucher_type: &str, voucher_no: &str) -> Result<()> {
    if !ctx.registry.has(PaymentLedgerEntry::DOCTYPE) {
        return Ok(());
    }
    ctx.transaction(|ctx| {
        delink_advances(
            ctx,
            &[
                ("voucher_type", Value::from(voucher_type)),
                ("voucher_no", Value::from(voucher_no)),
            ],
        )?;
        let rows = ctx.store.find(
            PaymentLedgerEntry::DOCTYPE,
            &[
                ("voucher_type", Value::from(voucher_type)),
                ("voucher_no", Value::from(voucher_no)),
                ("delinked", Value::from(0)),
            ],
        )?;
        let optional = |row: &Row, key: &str| Some(text(row, key).to_string()).filter(|v| !v.is_empty());
        let mut entries = Vec::new();
        for row in rows {
            store::set_value(
                ctx.store,
                PaymentLedgerEntry::DOCTYPE,
                text(&row, "name"),
                &[("delinked", Value::from(1))],
            )?;
            entries.push(GlEntry {
                account: optional(&row, "account"),
                party: optional(&row, "party"),
                against_voucher_type: optional(&row, "against_voucher_type"),
                against_voucher: optional(&row, "against_voucher_no"),
                ..GlEntry::default()
            });
        }
        update_outstanding(ctx, &entries, PostingOptions::default())
    })
}

/// `make_entry`: satu GL Entry dibuat dan langsung submit.
fn make_entry(ctx: &mut Ctx<'_>, entry: &GlEntry) -> Result<()> {
    let mut gle = entry.clone();
    gle.base = Default::default();
    gle.base.docstatus = DocStatus::Submitted;
    // hanya untuk Advance Payment Ledger, bukan kolom GL Entry
    gle.extra.remove("advance_voucher_type");
    gle.extra.remove("advance_voucher_no");
    let cancelled = gle.is_cancelled;
    ctx.with_flags(
        |f| {
            f.ignore_permissions = true;
            f.ignore_links |= cancelled;
        },
        |ctx| document::insert(ctx, &mut gle),
    )
}

/// `make_gl_entries(gl_map)`: posting dalam satu transaksi.
pub fn make_gl_entries(ctx: &mut Ctx<'_>, gl_map: Vec<Posting>, options: PostingOptions) -> Result<()> {
    if gl_map.is_empty() {
        return Ok(());
    }
    ctx.transaction(|ctx| {
        let head = gl_map[0].entry.clone();
        validate_accounting_period(ctx, &head)?;
        validate_disabled_accounts(ctx, &gl_map)?;
        let mut gl_map = process_gl_map(ctx, gl_map, options.merge_entries)?;
        if gl_map.len() < 2 {
            return if gl_map.is_empty() {
                Ok(())
            } else {
                throw(
                    "Incorrect number of General Ledger Entries found. You might have selected a wrong Account in the transaction.",
                )
            };
        }
        if s(&gl_map[0].entry.voucher_type) != "Period Closing Voucher" {
            let entries: Vec<GlEntry> = gl_map.iter().map(|p| p.entry.clone()).collect();
            payment_ledger(ctx, &entries, false)?;
        }
        balance_gl_map(ctx, &mut gl_map)?;
        let head = gl_map[0].entry.clone();
        check_freezing_date(ctx, head.posting_date, s(&head.company), options.adv_adj)?;
        if s(&head.voucher_type) != "Period Closing Voucher" {
            let opening = gl_map.iter().any(|p| s(&p.entry.is_opening) == "Yes");
            validate_against_pcv(ctx, opening, head.posting_date, s(&head.company))?;
        }
        for posting in &gl_map {
            make_entry(ctx, &posting.entry)?;
        }
        update_outstanding(ctx, &gl_map.iter().map(|p| p.entry.clone()).collect::<Vec<_>>(), options)
    })
}

/// `make_reverse_gl_entries(voucher_type, voucher_no)`: entri asli ditandai `is_cancelled`, lalu entri pembalik
/// (juga `is_cancelled`) dibuat.
pub fn reverse_gl_entries(
    ctx: &mut Ctx<'_>,
    voucher_type: &str,
    voucher_no: &str,
    options: PostingOptions,
) -> Result<()> {
    let filters = [
        ("voucher_type", Value::from(voucher_type)),
        ("voucher_no", Value::from(voucher_no)),
        ("is_cancelled", Value::from(0)),
    ];
    reverse_matching(ctx, &filters, voucher_no, options)
}

/// Balik hanya entri yang menunjuk `against_voucher` ini (mis. booking Process Deferred Accounting yang
/// tercatat atas voucher invoice).
pub fn reverse_gl_entries_against(
    ctx: &mut Ctx<'_>,
    against_type: &str,
    against_no: &str,
    options: PostingOptions,
) -> Result<()> {
    let filters = [
        ("against_voucher_type", Value::from(against_type)),
        ("against_voucher", Value::from(against_no)),
        ("is_cancelled", Value::from(0)),
    ];
    reverse_matching(ctx, &filters, against_no, options)
}

fn reverse_matching(
    ctx: &mut Ctx<'_>,
    filters: &[(&str, Value)],
    label: &str,
    options: PostingOptions,
) -> Result<()> {
    ctx.transaction(|ctx| {
        let rows = ctx.store.find_for_update(GlEntry::DOCTYPE, filters)?;
        if rows.is_empty() {
            return Ok(());
        }
        let mut entries = Vec::new();
        let mut names = Vec::new();
        for row in rows {
            names.push(text(&row, "name").to_string());
            entries.push(document::get::<GlEntry>(ctx, text(&row, "name"))?);
        }
        payment_ledger(ctx, &entries, true)?;
        validate_accounting_period(ctx, &entries[0])?;
        let opening = entries.iter().any(|e| s(&e.is_opening) == "Yes");
        let (date, company) = (entries[0].posting_date, s(&entries[0].company).to_string());
        check_freezing_date(ctx, date, &company, options.adv_adj)?;
        validate_against_pcv(ctx, opening, date, &company)?;
        for name in &names {
            store::set_value(
                ctx.store,
                GlEntry::DOCTYPE,
                name,
                &[("is_cancelled", Value::from(1))],
            )?;
        }
        for entry in &entries {
            let mut reverse = entry.clone();
            std::mem::swap(&mut reverse.debit, &mut reverse.credit);
            std::mem::swap(
                &mut reverse.debit_in_account_currency,
                &mut reverse.credit_in_account_currency,
            );
            std::mem::swap(
                &mut reverse.debit_in_transaction_currency,
                &mut reverse.credit_in_transaction_currency,
            );
            reverse.remarks = Some(format!("On cancellation of {label}"));
            reverse.is_cancelled = true;
            let nothing = entry.debit.is_zero()
                && entry.credit.is_zero()
                && entry.debit_in_account_currency.is_zero()
                && entry.credit_in_account_currency.is_zero();
            if !nothing {
                make_entry(ctx, &reverse)?;
            }
        }
        update_outstanding(ctx, &entries, options)
    })
}

/// `outstanding_amount` voucher lawan mengikuti Payment Ledger (`update_voucher_outstanding`).
fn update_outstanding(ctx: &mut Ctx<'_>, entries: &[GlEntry], options: PostingOptions) -> Result<()> {
    if !options.update_outstanding || !ctx.registry.has(PaymentLedgerEntry::DOCTYPE) {
        return Ok(());
    }
    let mut done: Vec<(String, String)> = Vec::new();
    for entry in entries {
        if party_account_type(ctx, s(&entry.account))?.is_none() {
            continue;
        }
        let against = if s(&entry.against_voucher).is_empty() {
            voucher(entry)
        } else {
            (
                s(&entry.against_voucher_type).to_string(),
                s(&entry.against_voucher).to_string(),
            )
        };
        if done.contains(&against)
            || !matches!(against.0.as_str(), "Sales Invoice" | "Purchase Invoice" | "Fees")
            || !ctx.registry.has(&against.0)
            || store::get(ctx.store, &against.0, &against.1)?.is_none()
        {
            continue;
        }
        let filters = [
            ("against_voucher_type", Value::from(against.0.as_str())),
            ("against_voucher_no", Value::from(against.1.as_str())),
            ("account", Value::from(s(&entry.account))),
            ("party", Value::from(s(&entry.party))),
        ];
        let rows = ctx.store.find(PaymentLedgerEntry::DOCTYPE, &filters)?;
        // Seperti `get_voucher_outstandings`: tanpa baris voucher itu sendiri di akun ini (mis. akun
        // diskonto faktur), sisa tagihan tidak diubah.
        // Baris `delinked` tidak dihitung: saat voucher itu sendiri dibatalkan, sisa tagihannya tetap.
        if !rows.iter().any(|r| {
            !flag(r, "delinked") && text(r, "voucher_type") == against.0 && text(r, "voucher_no") == against.1
        }) {
            continue;
        }
        let outstanding: Decimal = rows
            .iter()
            .filter(|r| !flag(r, "delinked"))
            .map(|r| flt(r.get("amount_in_account_currency").unwrap_or(&Value::Null)))
            .sum();
        let value = frappe_core::meta::serde_json::from_str(&outstanding.normalize().to_string())
            .unwrap_or(Value::Null);
        store::set_value(
            ctx.store,
            &against.0,
            &against.1,
            &[("outstanding_amount", value)],
        )?;
        done.push(against);
    }
    Ok(())
}

/// `validate_frozen_account`: akun `freeze_account = Yes` hanya boleh diposting role yang diizinkan Company.
pub fn validate_frozen_account(ctx: &mut Ctx<'_>, company: &str, account: &str, adv_adj: bool) -> Result<()> {
    let row = store::get(ctx.store, Account::DOCTYPE, account)?.unwrap_or_default();
    if text(&row, "freeze_account") != "Yes" || adv_adj {
        return Ok(());
    }
    let company = company_row(ctx, company)?;
    let role = text(&company, "role_allowed_for_frozen_entries").to_string();
    if role.is_empty() {
        return throw(format!("Account {account} is frozen"));
    }
    if !has_role(ctx, &role)? {
        return throw(format!("Not authorized to edit frozen Account {account}"));
    }
    Ok(())
}

impl Controller for GlEntry {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if s(&self.fiscal_year).is_empty() {
            let date = self.posting_date.unwrap_or_else(|| ctx.now().date());
            self.fiscal_year = Some(get_fiscal_year(ctx, date, self.company.as_deref())?.0);
        }
        let account = store::get(ctx.store, Account::DOCTYPE, s(&self.account))?.unwrap_or_default();
        let (voucher_type, voucher_no) = voucher(self);
        let profit_and_loss = text(&account, "report_type") == "Profit and Loss";
        let closing = voucher_type == "Period Closing Voucher";
        if s(&self.cost_center).is_empty() && !closing && profit_and_loss {
            return throw(format!(
                "{voucher_type} {voucher_no}: Cost Center is required for 'Profit and Loss' account {}. Please set the cost center field in {voucher_type} or setup a default Cost Center for the Company.",
                s(&self.account)
            ));
        }
        if closing {
            return Ok(());
        }
        // check_mandatory
        for (label, value) in [
            ("Account", &self.account),
            ("Voucher Type", &self.voucher_type),
            ("Voucher No", &self.voucher_no),
            ("Company", &self.company),
        ] {
            if s(value).is_empty() {
                return throw(format!("{label} is required"));
            }
        }
        let account_type = text(&account, "account_type").to_string();
        if !self.is_cancelled && (s(&self.party_type).is_empty() || s(&self.party).is_empty()) {
            let party = match account_type.as_str() {
                "Receivable" => Some("Customer"),
                "Payable" => Some("Supplier"),
                _ => None,
            };
            if let Some(party) = party {
                return throw(format!(
                    "{voucher_type} {voucher_no}: {party} is required against {account_type} account {}",
                    s(&self.account)
                ));
            }
        }
        let p = precision(ctx);
        if round(ctx, self.debit, p).is_zero()
            && round(ctx, self.credit, p).is_zero()
            && !exchange_gain_loss(ctx, &voucher_type, &voucher_no)?
        {
            return throw(format!(
                "{voucher_type} {voucher_no}: Either debit or credit amount is required for {}",
                s(&self.account)
            ));
        }
        // validate_cost_center
        if !s(&self.cost_center).is_empty() && !self.is_cancelled {
            let center =
                store::get(ctx.store, CostCenter::DOCTYPE, s(&self.cost_center))?.unwrap_or_default();
            if text(&center, "company") != s(&self.company) {
                return throw(format!(
                    "{voucher_type} {voucher_no}: Cost Center {} does not belong to Company {}",
                    s(&self.cost_center),
                    s(&self.company)
                ));
            }
            if flag(&center, "is_group") {
                return throw(format!(
                    "{voucher_type} {voucher_no}: Cost Center {} is a group cost center and group cost centers cannot be used in transactions",
                    s(&self.cost_center)
                ));
            }
        }
        if s(&self.is_opening) == "Yes" && profit_and_loss && !self.is_cancelled {
            return throw(format!(
                "{voucher_type} {voucher_no}: 'Profit and Loss' type account {} not allowed in Opening Entry",
                s(&self.account)
            ));
        }
        // validate_currency
        if !self.is_cancelled {
            let company = company_row(ctx, s(&self.company))?;
            let company_currency = text(&company, "default_currency");
            let account_currency = match text(&account, "account_currency") {
                "" => company_currency,
                currency => currency,
            }
            .to_string();
            if s(&self.account_currency).is_empty() {
                self.account_currency = Some(account_currency.clone());
            }
            if s(&self.account_currency) != account_currency {
                return Err(Error::validation_kind(
                    "InvalidAccountCurrency",
                    format!(
                        "{voucher_type} {voucher_no}: Accounting Entry for {} can only be made in currency: {account_currency}",
                        s(&self.account)
                    ),
                ));
            }
        }
        Ok(())
    }

    fn on_update(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if s(&self.voucher_type) == "Period Closing Voucher" {
            return Ok(());
        }
        let account = store::get(ctx.store, Account::DOCTYPE, s(&self.account))?.unwrap_or_default();
        let prefix = format!("{} {}", s(&self.voucher_type), s(&self.voucher_no));
        // validate_account_details
        if flag(&account, "is_group") {
            return throw(format!(
                "{prefix}: Account {} is a Group Account and group accounts cannot be used in transactions",
                s(&self.account)
            ));
        }
        if account.get("docstatus").and_then(Value::as_i64) == Some(2) {
            return throw(format!("{prefix}: Account {} is inactive", s(&self.account)));
        }
        if text(&account, "company") != s(&self.company) {
            return throw(format!(
                "{prefix}: Account {} does not belong to Company {}",
                s(&self.account),
                s(&self.company)
            ));
        }
        // validate_balance_type
        let must_be = text(&account, "balance_must_be");
        if !must_be.is_empty() {
            let balance: Decimal = ctx
                .store
                .find(Self::DOCTYPE, &[("account", Value::from(s(&self.account)))])?
                .iter()
                .filter(|r| !flag(r, "is_cancelled"))
                .map(|r| {
                    let n = |k: &str| flt(r.get(k).unwrap_or(&Value::Null));
                    n("debit") - n("credit")
                })
                .sum();
            if (must_be == "Debit" && balance < Decimal::ZERO)
                || (must_be == "Credit" && balance > Decimal::ZERO)
            {
                return throw(format!(
                    "Balance for Account {} must always be {must_be}",
                    s(&self.account)
                ));
            }
        }
        validate_frozen_account(ctx, s(&self.company), s(&self.account), false)
    }

    fn on_cancel(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        throw("Individual GL Entry cannot be cancelled.<br>Please cancel related transaction.")
    }
}

impl Controller for AdvancePaymentLedgerEntry {}

impl Controller for PaymentLedgerEntry {
    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let account = store::get(ctx.store, Account::DOCTYPE, s(&self.account))?.unwrap_or_default();
        if text(&account, "company") != s(&self.company) {
            return throw(format!(
                "{} account is not of company {}",
                s(&self.account),
                s(&self.company)
            ));
        }
        if text(&account, "account_type") != s(&self.account_type) {
            return throw(format!(
                "{} account is not of type {}",
                s(&self.account),
                s(&self.account_type)
            ));
        }
        Ok(())
    }
}
