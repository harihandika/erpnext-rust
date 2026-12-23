//! Exchange Rate Revaluation (ACC-05-009, ACC-09-026): selisih kurs belum terealisasi akun neraca valuta asing
//! dan Journal Entry pembukuannya. Port `exchange_rate_revaluation.py`.
//!
//! Belum: proses otomatis (`auto_exchange_rate_revaluation`), dan kurs yang tidak ditemukan menjadi error
//! (Python memakai nol).

use std::collections::BTreeMap;

use frappe_core::document::{self, Controller};
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Registry, Result};

use crate::bank::{date_of, num};
use crate::common::{
    Money, decimal, doc_arg, exchange_rate, float, json as number, require, row_of, s, set, text, throw,
};
use crate::{ExchangeRateRevaluation, ExchangeRateRevaluationAccount, JournalEntry};

const REFERENCE: &str = "Exchange Rate Revaluation";

/// Saldo satu akun (dan pihaknya) dari GL Entry.
#[derive(Debug, Clone, Default)]
pub struct AccountBalance {
    /// Akun.
    pub account: String,
    /// Tipe pihak.
    pub party_type: String,
    /// Pihak.
    pub party: String,
    /// Mata uang akun.
    pub account_currency: String,
    /// Saldo dalam mata uang akun.
    pub balance_in_account_currency: f64,
    /// Saldo dalam mata uang company.
    pub balance: f64,
    /// Salah satu saldo sudah nol.
    pub zero_balance: bool,
}

fn company_currency(ctx: &mut Ctx<'_>, company: &str) -> Result<String> {
    Ok(text(&row_of(ctx, "Company", company)?, "default_currency").to_string())
}

/// Akun neraca (bukan stok) bermata uang asing.
fn foreign_accounts(ctx: &mut Ctx<'_>, company: &str) -> Result<Vec<String>> {
    let currency = company_currency(ctx, company)?;
    Ok(ctx
        .store
        .find("Account", &[("company", Value::from(company))])?
        .into_iter()
        .filter(|a| {
            let own = text(a, "account_currency");
            num(a, "is_group") == 0.0
                && text(a, "report_type") == "Balance Sheet"
                && matches!(text(a, "root_type"), "Asset" | "Liability" | "Equity")
                && text(a, "account_type") != "Stock"
                && !own.is_empty()
                && own != currency
        })
        .map(|a| text(&a, "name").to_string())
        .collect())
}

/// `get_account_balance_from_gle`.
pub fn account_balances(
    ctx: &mut Ctx<'_>,
    company: &str,
    posting_date: NaiveDate,
    account: Option<&str>,
    party: Option<(&str, &str)>,
    rounding_loss_allowance: f64,
) -> Result<Vec<AccountBalance>> {
    let accounts = match account {
        Some(account) => vec![account.to_string()],
        None => foreign_accounts(ctx, company)?,
    };
    let mut groups: BTreeMap<(String, String, String), AccountBalance> = BTreeMap::new();
    for account in &accounts {
        for r in ctx.store.find(
            "GL Entry",
            &[
                ("account", Value::from(account.as_str())),
                ("is_cancelled", Value::from(0)),
            ],
        )? {
            let (party_type, name) = (text(&r, "party_type"), text(&r, "party"));
            if date_of(&r, "posting_date").is_none_or(|d| d > posting_date)
                || party.is_some_and(|(t, p)| t != party_type || p != name)
            {
                continue;
            }
            let group = groups
                .entry((account.clone(), party_type.to_string(), name.to_string()))
                .or_insert_with(|| AccountBalance {
                    account: account.clone(),
                    party_type: party_type.to_string(),
                    party: name.to_string(),
                    account_currency: text(&r, "account_currency").to_string(),
                    ..AccountBalance::default()
                });
            group.balance += num(&r, "debit") - num(&r, "credit");
            group.balance_in_account_currency +=
                num(&r, "debit_in_account_currency") - num(&r, "credit_in_account_currency");
        }
    }
    let money = Money::of(ctx);
    let mut out = Vec::new();
    for mut group in groups.into_values() {
        let (balance, own) = (
            money.flt(group.balance),
            money.flt(group.balance_in_account_currency),
        );
        // `having`: saldo berbeda antar mata uang dan tidak keduanya nol.
        if balance == own {
            continue;
        }
        let trimmed = |v: f64| {
            if v.abs() <= rounding_loss_allowance {
                0.0
            } else {
                v
            }
        };
        group.balance = trimmed(balance);
        group.balance_in_account_currency = trimmed(own);
        group.zero_balance = group.balance == 0.0 || group.balance_in_account_currency == 0.0;
        out.push(group);
    }
    Ok(out)
}

fn current_rate(ctx: &mut Ctx<'_>, currency: &str, company: &str, date: NaiveDate) -> Result<f64> {
    let to = company_currency(ctx, company)?;
    match exchange_rate(ctx, currency, &to, Some(date))? {
        Some(rate) if !rate.is_zero() => Ok(float(rate)),
        _ => throw(format!(
            "No exchange rate found for {currency} to {to}. Create a Currency Exchange record, or enable live rates in Currency Exchange Settings."
        )),
    }
}

/// `calculate_exchange_rate_using_last_gle`.
fn rate_of_last_entry(ctx: &mut Ctx<'_>, company: &str, balance: &AccountBalance) -> Result<f64> {
    let mut rows = ctx.store.find(
        "GL Entry",
        &[
            ("company", Value::from(company)),
            ("account", Value::from(balance.account.as_str())),
        ],
    )?;
    rows.sort_by(|a, b| {
        let key = |r: &Row| {
            (
                date_of(r, "posting_date"),
                text(r, "creation").to_string(),
                text(r, "name").to_string(),
            )
        };
        key(b).cmp(&key(a))
    });
    let last = rows.iter().find(|r| {
        num(r, "is_cancelled") == 0.0
            && (num(r, "debit") > 0.0 || num(r, "credit") > 0.0)
            && (num(r, "debit_in_account_currency") > 0.0 || num(r, "credit_in_account_currency") > 0.0)
            && (balance.party_type.is_empty() || text(r, "party_type") == balance.party_type)
            && (balance.party.is_empty() || text(r, "party") == balance.party)
    });
    let Some(last) = last else {
        return Ok(0.0);
    };
    let voucher = (text(last, "voucher_type"), text(last, "voucher_no"));
    Ok(rows
        .iter()
        .find(|r| (text(r, "voucher_type"), text(r, "voucher_no")) == voucher)
        .map_or(0.0, |r| {
            let own = num(r, "debit_in_account_currency") - num(r, "credit_in_account_currency");
            if own == 0.0 {
                0.0
            } else {
                (num(r, "debit") - num(r, "credit")) / own
            }
        }))
}

/// `calculate_new_account_balance`: baris akun dengan kurs baru; akun bersaldo nol di belakang.
pub fn revalued_accounts(
    ctx: &mut Ctx<'_>,
    company: &str,
    posting_date: NaiveDate,
    balances: &[AccountBalance],
) -> Result<Vec<ExchangeRateRevaluationAccount>> {
    let money = Money::of(ctx);
    let optional = |v: &str| Some(v.to_string()).filter(|v| !v.is_empty());
    let mut out = Vec::new();
    for zero in [false, true] {
        for d in balances.iter().filter(|d| d.zero_balance == zero) {
            let (current, new, new_base, gain_loss) = if !zero {
                let current = if d.balance_in_account_currency == 0.0 {
                    0.0
                } else {
                    d.balance / d.balance_in_account_currency
                };
                let new = current_rate(ctx, &d.account_currency, company, posting_date)?;
                let new_base = d.balance_in_account_currency * new;
                (current, new, new_base, money.flt(new_base) - money.flt(d.balance))
            } else if d.balance != 0.0 {
                (0.0, 0.0, 0.0, -money.flt(d.balance))
            } else {
                let current = rate_of_last_entry(ctx, company, d)?;
                (current, 0.0, 0.0, -(current * d.balance_in_account_currency))
            };
            let new_own = if zero { 0.0 } else { d.balance_in_account_currency };
            out.push(ExchangeRateRevaluationAccount {
                account: optional(&d.account),
                party_type: optional(&d.party_type),
                party: optional(&d.party),
                account_currency: optional(&d.account_currency),
                balance_in_base_currency: decimal(d.balance),
                balance_in_account_currency: decimal(d.balance_in_account_currency),
                zero_balance: d.zero_balance,
                current_exchange_rate: decimal(current),
                new_exchange_rate: decimal(new),
                new_balance_in_base_currency: decimal(new_base),
                new_balance_in_account_currency: decimal(new_own),
                gain_loss: decimal(gain_loss),
                ..ExchangeRateRevaluationAccount::default()
            });
        }
    }
    Ok(out)
}

/// `get_accounts_data`.
pub fn get_accounts_data(
    ctx: &mut Ctx<'_>,
    doc: &ExchangeRateRevaluation,
) -> Result<Vec<ExchangeRateRevaluationAccount>> {
    let (Some(company), Some(date)) = (set(&doc.company), doc.posting_date) else {
        return throw("Please select Company and Posting Date to get entries");
    };
    let balances = account_balances(ctx, company, date, None, None, float(doc.rounding_loss_allowance))?;
    revalued_accounts(ctx, company, date, &balances)
}

impl ExchangeRateRevaluation {
    fn set_total_gain_loss(&mut self, ctx: &Ctx<'_>) {
        let money = Money::of(ctx);
        let (mut booked, mut unbooked, mut total) = (0.0, 0.0, 0.0);
        for d in &mut self.accounts {
            if !d.zero_balance {
                d.gain_loss = decimal(
                    money.flt(float(d.new_balance_in_base_currency))
                        - money.flt(float(d.balance_in_base_currency)),
                );
            }
            let gain_loss = money.flt(float(d.gain_loss));
            if d.zero_balance {
                booked += gain_loss;
            } else {
                unbooked += gain_loss;
            }
            total += gain_loss;
        }
        self.gain_loss_booked = decimal(booked);
        self.gain_loss_unbooked = decimal(unbooked);
        self.total_gain_loss = decimal(money.flt(total));
    }
}

impl Controller for ExchangeRateRevaluation {
    fn ignore_linked_doctypes(&self) -> &[&str] {
        &["GL Entry", "Payment Ledger Entry"]
    }

    fn validate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let allowance = float(self.rounding_loss_allowance);
        if !(0.0..1.0).contains(&allowance) {
            return throw("Rounding Loss Allowance should be between 0 and 1");
        }
        self.set_total_gain_loss(ctx);
        Ok(())
    }

    fn before_submit(&mut self, _ctx: &mut Ctx<'_>) -> Result<()> {
        self.accounts.retain(|a| !a.gain_loss.is_zero());
        if self.accounts.is_empty() {
            return throw("At least one account with exchange gain or loss is required");
        }
        Ok(())
    }
}

fn gain_loss_account(ctx: &mut Ctx<'_>, company: &str) -> Result<String> {
    let account = text(
        &row_of(ctx, "Company", company)?,
        "unrealized_exchange_gain_loss_account",
    )
    .to_string();
    if account.is_empty() {
        return throw(format!(
            "Please set Unrealized Exchange Gain/Loss Account in Company {company}"
        ));
    }
    Ok(account)
}

/// Konteks penyusunan baris jurnal revaluasi.
struct Draft {
    company: String,
    cost_center: Value,
    gain_loss_account: String,
    name: String,
}

impl Draft {
    fn line(&self, row: Option<&ExchangeRateRevaluationAccount>, rate: f64) -> Row {
        let mut line = Row::new();
        let account = row.and_then(|r| r.account.clone());
        line.insert(
            "account".into(),
            Value::from(account.unwrap_or_else(|| self.gain_loss_account.clone())),
        );
        if let Some(row) = row {
            line.insert("party_type".into(), json!(row.party_type));
            line.insert("party".into(), json!(row.party));
            line.insert("account_currency".into(), json!(row.account_currency));
        }
        line.insert("exchange_rate".into(), number(rate));
        line.insert("cost_center".into(), self.cost_center.clone());
        line.insert("reference_type".into(), Value::from(REFERENCE));
        line.insert("reference_name".into(), Value::from(self.name.as_str()));
        line
    }

    fn insert(
        &self,
        ctx: &mut Ctx<'_>,
        doc: &ExchangeRateRevaluation,
        voucher_type: &str,
        lines: Vec<Row>,
    ) -> Result<String> {
        let mut entry: JournalEntry = serde_json::from_value(json!({
            "voucher_type": voucher_type,
            "company": self.company,
            "naming_series": "ACC-JV-.YYYY.-",
            "posting_date": doc.posting_date.map(|d| d.to_string()),
            "multi_currency": 1,
            "accounts": lines,
        }))?;
        document::insert(ctx, &mut entry)?;
        Ok(entry.base.name)
    }
}

fn put(line: &mut Row, debit_field: &str, credit_field: &str, debit: f64, credit: f64) {
    line.insert(debit_field.into(), number(debit));
    line.insert(credit_field.into(), number(credit));
}

/// `make_jv_for_zero_balance`: akun yang salah satu saldonya sudah nol.
fn zero_balance_journal(
    ctx: &mut Ctx<'_>,
    doc: &ExchangeRateRevaluation,
    draft: &Draft,
) -> Result<Option<String>> {
    if doc.gain_loss_booked.is_zero() || !doc.accounts.iter().any(|a| a.zero_balance) {
        return Ok(None);
    }
    const OWN: (&str, &str) = ("debit_in_account_currency", "credit_in_account_currency");
    let money = Money::of(ctx);
    let mut lines = Vec::new();
    for d in doc.accounts.iter().filter(|a| a.zero_balance) {
        let own = money.flt(float(d.balance_in_account_currency));
        let base = money.flt(float(d.balance_in_base_currency));
        let gain_loss = float(d.gain_loss);
        let (loss, gain) = (
            if gain_loss < 0.0 { gain_loss.abs() } else { 0.0 },
            if gain_loss > 0.0 { gain_loss } else { 0.0 },
        );
        let mut line = draft.line(Some(d), 0.0);
        let mut other = draft.line(None, 1.0);
        if own != 0.0 && d.new_balance_in_account_currency.is_zero() {
            put(&mut line, OWN.0, OWN.1, (-own).max(0.0), own.max(0.0));
            put(&mut line, "debit", "credit", 0.0, 0.0);
            put(&mut other, "debit", "credit", 0.0, 0.0);
            put(&mut other, OWN.0, OWN.1, loss, gain);
        } else if base != 0.0 && d.new_balance_in_base_currency.is_zero() {
            put(&mut line, "debit", "credit", (-base).max(0.0), base.max(0.0));
            put(&mut line, OWN.0, OWN.1, 0.0, 0.0);
            put(&mut other, "debit", "credit", loss, gain);
            put(&mut other, OWN.0, OWN.1, 0.0, 0.0);
        } else {
            continue;
        }
        lines.push(line);
        lines.push(other);
    }
    draft.insert(ctx, doc, "Exchange Gain Or Loss", lines).map(Some)
}

/// `make_jv_for_revaluation`: balik pada kurs lama, buku ulang pada kurs baru, selisihnya ke akun laba rugi kurs.
fn revaluation_journal(
    ctx: &mut Ctx<'_>,
    doc: &ExchangeRateRevaluation,
    draft: &Draft,
) -> Result<Option<String>> {
    if doc.gain_loss_unbooked.is_zero() || !doc.accounts.iter().any(|a| !a.zero_balance) {
        return Ok(None);
    }
    let money = Money::of(ctx);
    let mut lines = Vec::new();
    let mut difference = 0.0;
    for d in doc.accounts.iter().filter(|a| !a.zero_balance) {
        let own = money.flt(float(d.balance_in_account_currency));
        if own == 0.0 {
            continue;
        }
        let amount = own.abs();
        // baris pertama searah saldo pada kurs baru, baris kedua berlawanan pada kurs lama
        for (rate, reverse) in [
            (float(d.new_exchange_rate), false),
            (float(d.current_exchange_rate), true),
        ] {
            let debit_side = (own > 0.0) != reverse;
            let (debit, credit) = if debit_side { (amount, 0.0) } else { (0.0, amount) };
            let mut line = draft.line(Some(d), rate);
            put(
                &mut line,
                "debit_in_account_currency",
                "credit_in_account_currency",
                debit,
                credit,
            );
            difference += money.flt(debit * rate) - money.flt(credit * rate);
            lines.push(line);
        }
    }
    let difference = money.flt(difference);
    let mut other = draft.line(None, 1.0);
    put(
        &mut other,
        "debit_in_account_currency",
        "credit_in_account_currency",
        (-difference).max(0.0),
        difference.max(0.0),
    );
    lines.push(other);
    draft.insert(ctx, doc, REFERENCE, lines).map(Some)
}

/// `make_jv_entries`: (jurnal revaluasi, jurnal saldo nol), keduanya draft.
pub fn make_jv_entries(ctx: &mut Ctx<'_>, name: &str) -> Result<(Option<String>, Option<String>)> {
    let doc: ExchangeRateRevaluation = document::get(ctx, name)?;
    let company = s(&doc.company).to_string();
    let draft = Draft {
        cost_center: Some(text(&row_of(ctx, "Company", &company)?, "cost_center").to_string())
            .filter(|c| !c.is_empty())
            .map_or(Value::Null, Value::from),
        gain_loss_account: gain_loss_account(ctx, &company)?,
        name: name.to_string(),
        company,
    };
    let zero = zero_balance_journal(ctx, &doc, &draft)?;
    let revaluation = revaluation_journal(ctx, &doc, &draft)?;
    Ok((revaluation, zero))
}

/// Jurnal tersubmit yang merujuk revaluasi ini, dipisah antara asli dan pembalik.
fn linked_journals(ctx: &mut Ctx<'_>, name: &str) -> Result<(Vec<String>, Vec<String>)> {
    let (mut originals, mut reversals) = (Vec::new(), Vec::new());
    for line in ctx.store.find(
        "Journal Entry Account",
        &[
            ("reference_type", Value::from(REFERENCE)),
            ("reference_name", Value::from(name)),
        ],
    )? {
        let parent = text(&line, "parent").to_string();
        let entry = row_of(ctx, JournalEntry::DOCTYPE, &parent)?;
        if num(&entry, "docstatus") != 1.0 {
            continue;
        }
        let list = if text(&entry, "reversal_of").is_empty() {
            &mut originals
        } else {
            &mut reversals
        };
        if !list.contains(&parent) {
            list.push(parent);
        }
    }
    Ok((originals, reversals))
}

/// `check_journal_and_reversal`: (jurnal sudah diposting penuh, pembalik sudah ada).
pub fn check_journal_and_reversal(ctx: &mut Ctx<'_>, name: &str) -> Result<(bool, bool)> {
    let doc: ExchangeRateRevaluation = document::get(ctx, name)?;
    let account = gain_loss_account(ctx, s(&doc.company))?;
    let (originals, reversals) = linked_journals(ctx, name)?;
    let mut total = 0.0;
    for journal in &originals {
        for r in ctx.store.find(
            "GL Entry",
            &[
                ("voucher_type", Value::from(JournalEntry::DOCTYPE)),
                ("voucher_no", Value::from(journal.as_str())),
                ("account", Value::from(account.as_str())),
                ("is_cancelled", Value::from(0)),
            ],
        )? {
            total += num(&r, "credit") - num(&r, "debit");
        }
    }
    let money = Money::of(ctx);
    let posted = !originals.is_empty() && money.flt(total) == money.flt(float(doc.total_gain_loss));
    Ok((posted, !reversals.is_empty()))
}

/// `make_reverse_journal_entry`: salinan draft dengan debit dan kredit ditukar.
fn reverse_journal(ctx: &mut Ctx<'_>, journal: &str) -> Result<String> {
    let original: JournalEntry = document::get(ctx, journal)?;
    let mut doc = serde_json::to_value(&original)?;
    let identity = [
        "name",
        "docstatus",
        "creation",
        "modified",
        "owner",
        "modified_by",
        "amended_from",
    ];
    if let Some(map) = doc.as_object_mut() {
        for key in identity {
            map.remove(key);
        }
    }
    if let Some(lines) = doc.get_mut("accounts").and_then(Value::as_array_mut) {
        for line in lines.iter_mut().filter_map(Value::as_object_mut) {
            for key in identity.iter().chain(&["parent"]) {
                line.remove(*key);
            }
            for (debit, credit) in [
                ("debit", "credit"),
                ("debit_in_account_currency", "credit_in_account_currency"),
            ] {
                let (a, b) = (line.remove(debit), line.remove(credit));
                line.insert(debit.into(), b.unwrap_or(Value::from(0)));
                line.insert(credit.into(), a.unwrap_or(Value::from(0)));
            }
        }
    }
    doc["naming_series"] = Value::from("ACC-JV-.YYYY.-");
    doc["reversal_of"] = Value::from(journal);
    doc["posting_date"] = Value::from(ctx.now().date().to_string());
    let mut entry: JournalEntry = serde_json::from_value(doc)?;
    document::insert(ctx, &mut entry)?;
    Ok(entry.base.name)
}

/// `make_reverse_journal`: pembalik draft untuk tiap jurnal tersubmit yang belum dibalik.
pub fn make_reverse_journals(ctx: &mut Ctx<'_>, name: &str) -> Result<Vec<String>> {
    let (originals, _) = linked_journals(ctx, name)?;
    let mut drafts = Vec::new();
    for journal in &originals {
        for r in ctx.store.find(
            JournalEntry::DOCTYPE,
            &[
                ("reversal_of", Value::from(journal.as_str())),
                ("docstatus", Value::from(0)),
            ],
        )? {
            drafts.push(text(&r, "name").to_string());
        }
    }
    if !drafts.is_empty() {
        return throw(format!(
            "Reverse journal is already available in draft status: {}",
            drafts.join(", ")
        ));
    }
    originals
        .iter()
        .map(|journal| reverse_journal(ctx, journal))
        .collect()
}

/// `get_account_details`: saldo dan revaluasi satu akun.
pub fn get_account_details(
    ctx: &mut Ctx<'_>,
    company: &str,
    posting_date: NaiveDate,
    account: &str,
    party: Option<(&str, &str)>,
    rounding_loss_allowance: f64,
) -> Result<Value> {
    let row = row_of(ctx, "Account", account)?;
    let kind = text(&row, "account_type");
    if matches!(kind, "Receivable" | "Payable") && party.is_none() {
        return throw(format!("Party Type and Party is mandatory for {kind} account"));
    }
    let currency = text(&row, "account_currency").to_string();
    let balances = account_balances(
        ctx,
        company,
        posting_date,
        Some(account),
        party,
        rounding_loss_allowance,
    )?;
    let mut out = json!({"account_currency": currency});
    let first = balances
        .first()
        .filter(|b| b.balance != 0.0 || b.balance_in_account_currency != 0.0);
    if first.is_some() {
        if let Some(found) = revalued_accounts(ctx, company, posting_date, &balances[..1])?.first() {
            for (key, value) in [
                ("balance_in_base_currency", found.balance_in_base_currency),
                ("balance_in_account_currency", found.balance_in_account_currency),
                ("current_exchange_rate", found.current_exchange_rate),
                ("new_exchange_rate", found.new_exchange_rate),
                ("new_balance_in_base_currency", found.new_balance_in_base_currency),
                (
                    "new_balance_in_account_currency",
                    found.new_balance_in_account_currency,
                ),
                ("gain_loss", found.gain_loss),
            ] {
                out[key] = number(float(value));
            }
            out["zero_balance"] = Value::from(found.zero_balance);
        }
    }
    Ok(out)
}

const PATH: &str = "erpnext.accounts.doctype.exchange_rate_revaluation.exchange_rate_revaluation";

fn doc_name(args: &Row) -> Result<String> {
    Ok(text(&doc_arg(args)?, "name").to_string())
}

/// Endpoint Exchange Rate Revaluation. Metode dokumen menerima dokumennya (`docs` atau `doc`).
pub fn register(reg: &mut Registry) {
    reg.whitelist(
        &format!("{PATH}.get_accounts_data"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, ExchangeRateRevaluation::DOCTYPE, Perm::Read, "")?;
            let doc: ExchangeRateRevaluation =
                serde_json::from_value(Value::Object(doc_arg(&args)?.into_iter().collect()))?;
            require(ctx, "Company", Perm::Read, s(&doc.company))?;
            Ok(serde_json::to_value(get_accounts_data(ctx, &doc)?)?)
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{PATH}.check_journal_and_reversal"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let name = doc_name(&args)?;
            require(ctx, ExchangeRateRevaluation::DOCTYPE, Perm::Read, &name)?;
            let (journals_posted, reversals_posted) = check_journal_and_reversal(ctx, &name)?;
            Ok(json!({"journals_posted": journals_posted, "reversals_posted": reversals_posted}))
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{PATH}.make_jv_entries"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, JournalEntry::DOCTYPE, Perm::Write, "")?;
            let name = doc_name(&args)?;
            require(ctx, ExchangeRateRevaluation::DOCTYPE, Perm::Read, &name)?;
            let (revaluation, zero) = make_jv_entries(ctx, &name)?;
            Ok(json!({"revaluation_jv": revaluation, "zero_balance_jv": zero}))
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{PATH}.make_reverse_journal"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            require(ctx, JournalEntry::DOCTYPE, Perm::Write, "")?;
            let name = doc_name(&args)?;
            require(ctx, ExchangeRateRevaluation::DOCTYPE, Perm::Read, &name)?;
            make_reverse_journals(ctx, &name)
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{PATH}.get_account_details"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let account = text(&args, "account");
            require(ctx, "Account", Perm::Read, account)?;
            let (company, Some(date)) = (text(&args, "company"), date_of(&args, "posting_date")) else {
                return throw("Company and Posting Date is mandatory");
            };
            if company.is_empty() {
                return throw("Company and Posting Date is mandatory");
            }
            let party = Some((text(&args, "party_type"), text(&args, "party")))
                .filter(|(t, p)| !t.is_empty() && !p.is_empty());
            let allowance = num(&args, "rounding_loss_allowance");
            get_account_details(ctx, company, date, account, party, allowance)
        }),
    );
}
