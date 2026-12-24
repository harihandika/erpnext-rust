//! Endpoint `journal_entry.py` (ACC-09-029) dan `journal_entry/mapper.py` (ACC-09-030): akun kas/bank bawaan,
//! akun pihak, kurs baris, outstanding rujukan, penyeimbang, write off, dan jurnal pembayaran order/faktur.
//!
//! Belum: `get_balance_for_periodic_accounting` (perlu saldo stok) dan jurnal antar perusahaan.

use erp_transactions::exchange::{Side, get_exchange_rate as currency_rate};
use erp_transactions::party::find_party_account;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Registry, Result};

use crate::JournalEntry;
use crate::common::{
    Money, decimal, doc_arg, flag, float, json as number, object_arg, require, row_of, s, text, throw,
};

fn arg(args: &Row, key: &str) -> String {
    args.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

fn parse_date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.get(..10).unwrap_or(value), "%Y-%m-%d").ok()
}

fn company_currency(ctx: &mut Ctx<'_>, company: &str) -> Result<String> {
    Ok(text(&row_of(ctx, "Company", company)?, "default_currency").to_string())
}

fn account_currency(ctx: &mut Ctx<'_>, account: &str) -> Result<String> {
    let row = row_of(ctx, "Account", account)?;
    let currency = text(&row, "account_currency");
    if currency.is_empty() {
        return company_currency(ctx, text(&row, "company"));
    }
    Ok(currency.to_string())
}

/// `get_default_bank_cash_account`: akun dari Mode of Payment, bawaan Company, atau satu-satunya akun tipe itu.
pub fn default_bank_cash_account(
    ctx: &mut Ctx<'_>,
    company: &str,
    account_type: &str,
    mode_of_payment: &str,
    account: &str,
) -> Result<Option<(String, String, String)>> {
    let mut account = account.to_string();
    if !mode_of_payment.is_empty() {
        account =
            crate::payment_mapper::child_rows(ctx, "Mode of Payment Account", mode_of_payment, "accounts")?
                .iter()
                .find(|r| text(r, "company") == company)
                .map(|r| text(r, "default_account").to_string())
                .unwrap_or_default();
        if account.is_empty() {
            return throw(format!(
                "Please set default Cash or Bank account in Mode of Payment {mode_of_payment}"
            ));
        }
    }
    if account.is_empty() && matches!(account_type, "Bank" | "Cash") {
        let field = if account_type == "Bank" {
            "default_bank_account"
        } else {
            "default_cash_account"
        };
        account = text(&row_of(ctx, "Company", company)?, field).to_string();
        if account.is_empty() {
            let filters = [
                ("company", Value::from(company)),
                ("account_type", Value::from(account_type)),
            ];
            let found: Vec<Row> = ctx
                .store
                .find("Account", &filters)?
                .into_iter()
                .filter(|r| !flag(r, "is_group"))
                .collect();
            if let [only] = found.as_slice() {
                account = text(only, "name").to_string();
            }
        }
    }
    if account.is_empty() {
        return Ok(None);
    }
    require(ctx, "Account", Perm::Read, &account)?;
    let kind = text(&row_of(ctx, "Account", &account)?, "account_type").to_string();
    let currency = account_currency(ctx, &account)?;
    Ok(Some((account, currency, kind)))
}

/// `get_exchange_rate` versi baris jurnal.
fn row_exchange_rate(ctx: &mut Ctx<'_>, args: &Row) -> Result<f64> {
    let account = arg(args, "account");
    let row = row_of(ctx, "Account", &account)?;
    if row.is_empty() {
        return throw("Please select correct account");
    }
    let company = match arg(args, "company") {
        c if c.is_empty() => text(&row, "company").to_string(),
        c => c,
    };
    let currency = match arg(args, "account_currency") {
        c if c.is_empty() => account_currency(ctx, &account)?,
        c => c,
    };
    let base = company_currency(ctx, &company)?;
    if currency == base {
        return Ok(1.0);
    }
    let mut rate = num(args, "exchange_rate");
    let (kind, name) = (arg(args, "reference_type"), arg(args, "reference_name"));
    if matches!(kind.as_str(), "Sales Invoice" | "Purchase Invoice") && !name.is_empty() {
        rate = num(&row_of(ctx, &kind, &name)?, "conversion_rate");
    } else if let Some(date) = parse_date(&arg(args, "posting_date")) {
        if rate == 0.0 || rate == 1.0 {
            rate = currency_rate(ctx, &currency, &base, date, Side::Any)?;
        } else if let Some(previous) = parse_date(&arg(args, "previous_posting_date")) {
            let before = currency_rate(ctx, &currency, &base, previous, Side::Any)?;
            if (rate - before).abs() < 1e-9 {
                let now = currency_rate(ctx, &currency, &base, date, Side::Any)?;
                if now != 0.0 {
                    rate = now;
                }
            }
        }
    }
    Ok(if rate == 0.0 { 1.0 } else { rate })
}

/// `get_outstanding`: sisi dan jumlah yang diisikan saat merujuk Journal Entry atau faktur.
fn outstanding(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let legacy = object_arg(args, "args")?;
    let args = if legacy.is_empty() { args } else { &legacy };
    let (doctype, name) = (arg(args, "doctype"), arg(args, "docname"));
    if !matches!(
        doctype.as_str(),
        "Journal Entry" | "Sales Invoice" | "Purchase Invoice"
    ) {
        return Ok(Value::Null);
    }
    require(ctx, &doctype, Perm::Read, &name)?;
    if doctype == "Journal Entry" {
        let (account, party) = (arg(args, "account"), arg(args, "party"));
        let balance: f64 =
            crate::payment_mapper::child_rows(ctx, "Journal Entry Account", &name, "accounts")?
                .iter()
                .filter(|r| text(r, "account") == account && text(r, "reference_type").is_empty())
                .filter(|r| party.is_empty() || text(r, "party") == party)
                .map(|r| num(r, "debit_in_account_currency") - num(r, "credit_in_account_currency"))
                .sum();
        let field = if balance > 0.0 {
            "credit_in_account_currency"
        } else {
            "debit_in_account_currency"
        };
        return Ok(json!({field: number(balance.abs())}));
    }
    let sales = doctype == "Sales Invoice";
    let (party_type, party_field) = if sales {
        ("Customer", "customer")
    } else {
        ("Supplier", "supplier")
    };
    let invoice = row_of(ctx, &doctype, &name)?;
    let base = company_currency(ctx, &arg(args, "company"))?;
    let rate = if arg(args, "account_currency") != base {
        num(&invoice, "conversion_rate")
    } else {
        1.0
    };
    let amount = num(&invoice, "outstanding_amount");
    let field = if (amount > 0.0) == sales {
        "credit_in_account_currency"
    } else {
        "debit_in_account_currency"
    };
    Ok(json!({
        field: number(amount.abs()), "exchange_rate": number(rate), "party_type": party_type,
        "party": invoice.get(party_field), "reference_due_date": invoice.get("due_date"),
    }))
}

impl JournalEntry {
    /// `get_balance`: selisih ditaruh di baris kosong terakhir atau baris baru.
    pub fn balance_entry(&mut self, ctx: &mut Ctx<'_>, difference_account: &str) -> Result<()> {
        if self.accounts.is_empty() {
            return throw("'Entries' cannot be empty");
        }
        self.set_totals(ctx)?;
        let difference = float(self.difference);
        if difference != 0.0 {
            let blank = self.accounts.iter().rposition(|r| {
                r.debit_in_account_currency.is_zero() && r.credit_in_account_currency.is_zero()
            });
            let index = match blank {
                Some(i) => i,
                None => {
                    let center = text(&row_of(ctx, "Company", s(&self.company))?, "cost_center").to_string();
                    let line = json!({"account": difference_account, "cost_center": center});
                    self.accounts.push(serde_json::from_value(line)?);
                    self.accounts.len() - 1
                }
            };
            if let Some(row) = self.accounts.get_mut(index) {
                row.exchange_rate = Decimal::ONE;
                let amount = decimal(difference.abs());
                if difference > 0.0 {
                    row.credit_in_account_currency = amount;
                    row.credit = amount;
                } else {
                    row.debit_in_account_currency = amount;
                    row.debit = amount;
                }
            }
        }
        self.set_totals(ctx)?;
        let gain_loss = s(&self.voucher_type) == "Exchange Gain Or Loss" && self.multi_currency;
        if !gain_loss && !self.difference.is_zero() {
            return throw(format!(
                "Total Debit must be equal to Total Credit. The difference is {}",
                self.difference.normalize()
            ));
        }
        Ok(())
    }

    /// `get_outstanding_invoices`: satu baris write off per faktur terutang, plus baris penyeimbang.
    pub fn write_off_rows(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let (doctype, account_field, party_type, party_field) = match s(&self.write_off_based_on) {
            "Accounts Receivable" => ("Sales Invoice", "debit_to", "Customer", "customer"),
            "Accounts Payable" => ("Purchase Invoice", "credit_to", "Supplier", "supplier"),
            _ => {
                self.accounts.clear();
                return Ok(());
            }
        };
        require(ctx, doctype, Perm::Read, "")?;
        let limit = float(self.write_off_amount);
        let money = Money::of(ctx);
        let filters = [
            ("docstatus", Value::from(1)),
            ("company", Value::from(s(&self.company))),
        ];
        let mut lines = Vec::new();
        let mut total = 0.0;
        let receivable = doctype == "Sales Invoice";
        let side = if receivable {
            "credit_in_account_currency"
        } else {
            "debit_in_account_currency"
        };
        for invoice in ctx.store.find(doctype, &filters)? {
            let amount = money.flt(num(&invoice, "outstanding_amount"));
            if amount <= 0.0 || (limit > 0.0 && amount > limit) {
                continue;
            }
            total += amount;
            let mut line = json!({"account": invoice.get(account_field), "party_type": party_type,
                "party": invoice.get(party_field), "reference_type": doctype,
                "reference_name": invoice.get("name")});
            line[side] = number(amount);
            lines.push(serde_json::from_value(line)?);
        }
        let other = if receivable {
            "debit_in_account_currency"
        } else {
            "credit_in_account_currency"
        };
        let mut balancing = json!({});
        balancing[other] = number(money.flt(total));
        lines.push(serde_json::from_value(balancing)?);
        self.accounts = lines;
        Ok(())
    }
}

/// Kurs tanggal pembayaran, atau tanggal dokumen rujukan bila tidak ada.
fn payment_date_rate(
    ctx: &mut Ctx<'_>,
    source: &Row,
    (account, currency): (&str, &str),
    reference: Option<(&str, &str)>,
) -> Result<f64> {
    let company = text(source, "company").to_string();
    let today = ctx.now().date().to_string();
    let mut args = Row::new();
    for (key, value) in [
        ("account", account),
        ("account_currency", currency),
        ("company", company.as_str()),
        ("posting_date", today.as_str()),
        ("reference_type", reference.map_or("", |r| r.0)),
        ("reference_name", reference.map_or("", |r| r.1)),
    ] {
        args.insert(key.into(), Value::from(value));
    }
    let rate = row_exchange_rate(ctx, &args)?;
    let base = company_currency(ctx, &company)?;
    if rate != 1.0 || currency == base {
        return Ok(rate);
    }
    if currency_rate(ctx, currency, &base, ctx.now().date(), Side::Any)? != 0.0 {
        return Ok(rate);
    }
    let date = match text(source, "posting_date") {
        "" => text(source, "transaction_date"),
        d => d,
    };
    args.insert("posting_date".into(), Value::from(date));
    row_exchange_rate(ctx, &args)
}

struct PaymentAgainst<'a> {
    doctype: &'a str,
    name: &'a str,
    party_type: &'a str,
    party_account: String,
    party_field: &'a str,
    bank_field: &'a str,
    amount: f64,
    remark: String,
    is_advance: &'a str,
}

/// `get_payment_entry` di mapper Journal Entry: Bank Entry dengan baris pihak dan baris bank.
fn payment_journal(
    ctx: &mut Ctx<'_>,
    source: &Row,
    against: PaymentAgainst<'_>,
    args: &Row,
) -> Result<Value> {
    require(ctx, JournalEntry::DOCTYPE, Perm::Create, "")?;
    let company = text(source, "company").to_string();
    let cost_center = match text(source, "cost_center") {
        "" => text(&row_of(ctx, "Company", &company)?, "cost_center").to_string(),
        c => c.to_string(),
    };
    let currency = account_currency(ctx, &against.party_account)?;
    let base = company_currency(ctx, &company)?;
    let reference = Some((against.doctype, against.name));
    let rate = payment_date_rate(ctx, source, (&against.party_account, &currency), reference)?;
    let party_key = against.party_type.to_lowercase();
    let account_type = text(&row_of(ctx, "Account", &against.party_account)?, "account_type").to_string();
    let mut party = json!({
        "account": against.party_account, "party_type": against.party_type,
        "party": source.get(&party_key), "cost_center": cost_center, "account_type": account_type,
        "account_currency": currency, "exchange_rate": number(rate), "is_advance": against.is_advance,
        "reference_type": against.doctype, "reference_name": against.name,
    });
    party[against.party_field] = number(against.amount);

    let mut bank = json!({"cost_center": cost_center});
    let mut bank_currency = String::new();
    let mut bank_rate = 0.0;
    if let Some((account, currency, kind)) =
        default_bank_cash_account(ctx, &company, "Bank", "", &arg(args, "bank_account"))?
    {
        bank_rate = payment_date_rate(ctx, source, (&account, &currency), None)?;
        bank["account"] = Value::from(account);
        bank["account_type"] = Value::from(kind);
        bank["account_currency"] = Value::from(currency.clone());
        bank["exchange_rate"] = number(bank_rate);
        bank_currency = currency;
    }
    let override_amount = num(args, "debit_in_account_currency");
    let mut amount = if override_amount != 0.0 {
        override_amount
    } else {
        against.amount
    };
    let same_currency = bank_currency == currency_of(&party);
    if !same_currency {
        amount *= rate;
    }
    bank[against.bank_field] = number(amount);
    let multi = currency != base || (!bank_currency.is_empty() && bank_currency != base);

    let mut entry: JournalEntry = serde_json::from_value(json!({
        "voucher_type": "Bank Entry", "company": company, "posting_date": ctx.now().date().to_string(),
        "remark": against.remark, "multi_currency": i32::from(multi), "accounts": [party, bank],
    }))?;
    entry.set_amounts(ctx)?;
    entry.set_totals(ctx)?;
    // _set_exchange_gain_loss
    if !entry.difference.is_zero()
        && override_amount == 0.0
        && same_currency
        && bank_rate != 0.0
        && bank_rate != 1.0
    {
        let account = text(&row_of(ctx, "Company", &company)?, "exchange_gain_loss_account").to_string();
        if !account.is_empty() {
            entry.balance_entry(ctx, &account)?;
            let currency = account_currency(ctx, &account)?;
            if let Some(last) = entry.accounts.last_mut() {
                last.cost_center = Some(cost_center);
                last.account_currency = Some(currency);
            }
        }
    }
    Ok(serde_json::to_value(entry)?)
}

fn currency_of(line: &Value) -> String {
    line.get("account_currency")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn against_order(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let (doctype, name) = (arg(args, "dt"), arg(args, "dn"));
    let sales = match doctype.as_str() {
        "Sales Order" => true,
        "Purchase Order" => false,
        _ => return throw("Invalid document type"),
    };
    require(ctx, &doctype, Perm::Read, &name)?;
    let order = row_of(ctx, &doctype, &name)?;
    if Money::of(ctx).flt(num(&order, "per_billed")) > 0.0 {
        return throw(format!("Can only make payment against unbilled {doctype}"));
    }
    let party_type = if sales { "Customer" } else { "Supplier" };
    let company = text(&order, "company").to_string();
    let party = text(&order, &party_type.to_lowercase()).to_string();
    let account = find_party_account(ctx, party_type, &party, &company)?.unwrap_or_default();
    let mut amount = num(args, "amount");
    if amount == 0.0 {
        let own = account_currency(ctx, &account)? == company_currency(ctx, &company)?;
        let total = if own { "base_grand_total" } else { "grand_total" };
        amount = num(&order, total) - num(&order, "advance_paid");
    }
    let (party_field, bank_field) = sides(sales);
    let against = PaymentAgainst {
        doctype: &doctype,
        name: &name,
        party_type,
        party_account: account,
        party_field,
        bank_field,
        amount,
        remark: format!("Advance Payment received against {doctype} {name}"),
        is_advance: "Yes",
    };
    payment_journal(ctx, &order, against, args)
}

/// (field baris pihak, field baris bank); `credit_party` bila pihak di kredit.
fn sides(credit_party: bool) -> (&'static str, &'static str) {
    if credit_party {
        ("credit_in_account_currency", "debit_in_account_currency")
    } else {
        ("debit_in_account_currency", "credit_in_account_currency")
    }
}

fn against_invoice(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let (doctype, name) = (arg(args, "dt"), arg(args, "dn"));
    let sales = match doctype.as_str() {
        "Sales Invoice" => true,
        "Purchase Invoice" => false,
        _ => return throw("Invalid document type"),
    };
    require(ctx, &doctype, Perm::Read, &name)?;
    let invoice = row_of(ctx, &doctype, &name)?;
    let outstanding = num(&invoice, "outstanding_amount");
    let (party_type, account_field) = if sales {
        ("Customer", "debit_to")
    } else {
        ("Supplier", "credit_to")
    };
    let (party_field, bank_field) = sides((sales && outstanding > 0.0) || (!sales && outstanding < 0.0));
    let amount = match num(args, "amount") {
        a if a != 0.0 => a,
        _ => outstanding.abs(),
    };
    let against = PaymentAgainst {
        doctype: &doctype,
        name: &name,
        party_type,
        party_account: text(&invoice, account_field).to_string(),
        party_field,
        bank_field,
        amount,
        remark: format!(
            "Payment received against {doctype} {name}. {}",
            text(&invoice, "remarks")
        ),
        is_advance: "No",
    };
    payment_journal(ctx, &invoice, against, args)
}

/// `get_against_jv`: Journal Entry tersubmit dengan baris belum berujukan pada akun (dan pihak) itu.
fn against_journals(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    require(ctx, JournalEntry::DOCTYPE, Perm::Read, "")?;
    let filters = object_arg(args, "filters")?;
    for key in ["account", "party"] {
        if filters.get(key).is_some_and(|v| !v.is_string() && !v.is_null()) {
            return throw("Invalid filter");
        }
    }
    let (account, party) = (arg(&filters, "account"), arg(&filters, "party"));
    let txt = arg(args, "txt").to_lowercase();
    let search = match arg(args, "searchfield") {
        f if f.is_empty() => "name".to_string(),
        f => f,
    };
    let matching: Vec<String> = ctx
        .store
        .find("Journal Entry Account", &[("account", Value::from(account))])?
        .iter()
        .filter(|r| text(r, "reference_type").is_empty() && text(r, "party") == party)
        .map(|r| text(r, "parent").to_string())
        .collect();
    let mut found: Vec<Row> = ctx
        .store
        .find(JournalEntry::DOCTYPE, &[("docstatus", Value::from(1))])?
        .into_iter()
        .filter(|r| matching.iter().any(|m| m == text(r, "name")))
        .filter(|r| txt.is_empty() || text(r, &search).to_lowercase().contains(&txt))
        .collect();
    found.sort_by(|a, b| text(b, "name").cmp(text(a, "name")));
    let start = usize::try_from(num(args, "start") as i64).unwrap_or(0);
    let length = match usize::try_from(num(args, "page_len") as i64) {
        Ok(0) | Err(_) => 20,
        Ok(n) => n,
    };
    Ok(Value::Array(
        found
            .iter()
            .skip(start)
            .take(length)
            .map(|r| json!([text(r, "name"), r.get("posting_date"), r.get("remark")]))
            .collect(),
    ))
}

/// Metode dokumen: baca dokumen dari `docs`, jalankan, kembalikan dokumennya.
fn on_document(
    ctx: &mut Ctx<'_>,
    args: &Row,
    action: impl FnOnce(&mut Ctx<'_>, &mut JournalEntry) -> Result<()>,
) -> Result<Value> {
    require(ctx, JournalEntry::DOCTYPE, Perm::Write, "")?;
    let doc = doc_arg(args)?;
    let mut entry: JournalEntry = serde_json::from_value(Value::Object(doc.into_iter().collect()))?;
    action(ctx, &mut entry)?;
    Ok(serde_json::to_value(entry)?)
}

type Handler = fn(&mut Ctx<'_>, Row) -> Result<Value>;

pub(super) fn register(reg: &mut Registry) {
    const PATH: &str = "erpnext.accounts.doctype.journal_entry.journal_entry";
    const MAPPER: &str = "erpnext.accounts.doctype.journal_entry.mapper";
    let endpoints: [(&str, &str, Handler); 11] = [
        (PATH, "get_default_bank_cash_account", |ctx, args| {
            let company = arg(&args, "company");
            require(ctx, "Company", Perm::Read, &company)?;
            let found = default_bank_cash_account(
                ctx,
                &company,
                &arg(&args, "account_type"),
                &arg(&args, "mode_of_payment"),
                &arg(&args, "account"),
            )?;
            let Some((account, currency, kind)) = found else {
                return Ok(json!({}));
            };
            let mut out = json!({"account": account, "account_currency": currency, "account_type": kind});
            if args
                .get("fetch_balance")
                .is_none_or(|v| frappe_core::num::cint(v, 1) != 0)
            {
                let end = NaiveDate::MAX;
                out["balance"] = number(crate::bank_reconciliation::balance_on(ctx, &account, end, None)?);
            }
            Ok(out)
        }),
        (PATH, "get_party_account_and_currency", |ctx, args| {
            require(ctx, "Account", Perm::Read, "")?;
            let (company, party_type) = (arg(&args, "company"), arg(&args, "party_type"));
            let account = find_party_account(ctx, &party_type, &arg(&args, "party"), &company)?;
            let currency = match &account {
                Some(a) => Value::from(account_currency(ctx, a)?),
                None => Value::Null,
            };
            Ok(json!({"account": account, "account_currency": currency}))
        }),
        (PATH, "get_account_details_and_party_type", |ctx, args| {
            let (account, company) = (arg(&args, "account"), arg(&args, "company"));
            require(ctx, "Account", Perm::Read, &account)?;
            let row = row_of(ctx, "Account", &account)?;
            if row.is_empty() {
                return Ok(Value::Null);
            }
            let kind = text(&row, "account_type").to_string();
            let party_type = match kind.as_str() {
                "Receivable" => "Customer",
                "Payable" => "Supplier",
                _ => "",
            };
            let currency = match text(&row, "account_currency") {
                "" => company_currency(ctx, &company)?,
                c => c.to_string(),
            };
            let bank_account = if ctx.registry.has("Bank Account") {
                let filters = [
                    ("account", Value::from(account.as_str())),
                    ("company", Value::from(company.as_str())),
                ];
                ctx.store
                    .find("Bank Account", &filters)?
                    .first()
                    .and_then(|r| r.get("name").cloned())
            } else {
                None
            };
            let mut rate_args = args.clone();
            rate_args.insert("account_currency".into(), Value::from(currency.as_str()));
            rate_args.insert("posting_date".into(), Value::from(arg(&args, "date")));
            let rate = row_exchange_rate(ctx, &rate_args)?;
            let mut out = json!({"party_type": party_type, "account_type": kind,
                "account_currency": currency, "bank_account": bank_account, "exchange_rate": number(rate)});
            if party_type.is_empty() {
                out["party"] = Value::from("");
            }
            Ok(out)
        }),
        (PATH, "get_exchange_rate", |ctx, args| {
            require(ctx, "Account", Perm::Read, &arg(&args, "account"))?;
            Ok(number(row_exchange_rate(ctx, &args)?))
        }),
        (PATH, "get_outstanding", |ctx, args| {
            require(ctx, "Account", Perm::Read, "")?;
            outstanding(ctx, &args)
        }),
        (PATH, "get_against_jv", |ctx, args| against_journals(ctx, &args)),
        (PATH, "get_balance", |ctx, args| {
            let account = arg(&args, "difference_account");
            on_document(ctx, &args, |ctx, entry| entry.balance_entry(ctx, &account))
        }),
        (PATH, "get_outstanding_invoices", |ctx, args| {
            on_document(ctx, &args, |ctx, entry| entry.write_off_rows(ctx))
        }),
        (MAPPER, "get_payment_entry_against_order", |ctx, args| {
            against_order(ctx, &args)
        }),
        (MAPPER, "get_payment_entry_against_invoice", |ctx, args| {
            against_invoice(ctx, &args)
        }),
        (PATH, "get_balance_for_periodic_accounting", |_ctx, _args| {
            throw("Periodic accounting entries are not supported yet")
        }),
    ];
    for (path, name, handler) in endpoints {
        reg.whitelist(&format!("{path}.{name}"), Method::new(handler));
    }
}
