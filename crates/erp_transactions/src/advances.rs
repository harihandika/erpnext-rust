//! Uang muka (`erpnext/accounts/services/advances.py`, bagian `set_advances` dan `get_advance_entries`,
//! TRX-09-001): Journal Entry dan Payment Entry terbuka milik pihak yang bisa dialokasikan ke invoice.
//!
//! Belum: rekonsiliasi dan jurnal selisih kurs uang muka (milik GL Accounts), dimensi akuntansi.

use std::collections::BTreeSet;

use frappe_core::meta::serde_json::{Map, Value};
use frappe_core::permissions::{self, Perm};
use frappe_core::query::{Filter, ListQuery, get_all};
use frappe_core::{Ctx, Error, Result};

use crate::party::{find_party_account, party_account_from_settings};
use crate::value::{append, flag, float, int, put, record, rows, set, text, throw, truthy};

/// Voucher uang muka terbuka.
#[derive(Debug, Clone, Default)]
pub struct AdvanceEntry {
    /// `Journal Entry` atau `Payment Entry`.
    pub reference_type: String,
    /// Nama voucher.
    pub reference_name: String,
    /// Baris rujukan (baris jurnal atau Payment Entry Reference).
    pub reference_row: Option<String>,
    /// Catatan voucher.
    pub remarks: Option<String>,
    /// Jumlah terbuka.
    pub amount: f64,
    /// Order yang dirujuk.
    pub against_order: Option<String>,
    /// Kurs voucher.
    pub exchange_rate: f64,
    /// `paid_from`/`paid_to` Payment Entry.
    pub account: Option<String>,
    /// Tanggal voucher.
    pub posting_date: String,
}

struct Side {
    party_type: &'static str,
    party_field: &'static str,
    amount_field: &'static str,
    order_field: &'static str,
    order_doctype: &'static str,
    account_field: &'static str,
}

fn side(doctype: &str) -> Side {
    if matches!(doctype, "Sales Invoice" | "POS Invoice") {
        Side {
            party_type: "Customer",
            party_field: "customer",
            amount_field: "credit_in_account_currency",
            order_field: "sales_order",
            order_doctype: "Sales Order",
            account_field: "debit_to",
        }
    } else {
        Side {
            party_type: "Supplier",
            party_field: "supplier",
            amount_field: "debit_in_account_currency",
            order_field: "purchase_order",
            order_doctype: "Purchase Order",
            account_field: "credit_to",
        }
    }
}

fn strings(values: &[String]) -> Value {
    Value::Array(values.iter().map(|v| Value::from(v.as_str())).collect())
}

/// `get_party_advance_account`: akun uang muka pihak, grupnya, lalu bawaan Company.
pub fn get_party_advance_account(
    ctx: &mut Ctx<'_>,
    party_type: &str,
    party: &str,
    company: &str,
) -> Result<Option<String>> {
    let mut account = party_account_from_settings(ctx, party_type, party, company, "advance_account")?;
    if account.is_none() {
        let (group_doctype, group_field) = if party_type == "Customer" {
            ("Customer Group", "customer_group")
        } else {
            ("Supplier Group", "supplier_group")
        };
        let group = record(ctx, party_type, party)?.map(|p| text(&p, group_field).to_string());
        if let Some(group) = group.filter(|g| !g.is_empty()) {
            account = party_account_from_settings(ctx, group_doctype, &group, company, "advance_account")?;
        }
    }
    if account.is_none() {
        let field = if party_type == "Customer" {
            "default_advance_received_account"
        } else {
            "default_advance_paid_account"
        };
        account = record(ctx, "Company", company)?.and_then(|c| set(&c, field).map(str::to_string));
    }
    Ok(account)
}

/// `validate_party_account_company`: uang muka dicari lewat akun ini, jadi harus milik company dokumen.
fn validate_party_account_company(ctx: &mut Ctx<'_>, doc: &Value, field: &str) -> Result<()> {
    let account = text(doc, field);
    if account.is_empty() {
        return Ok(());
    }
    let company = text(doc, "company");
    if record(ctx, "Account", account)?.is_some_and(|a| text(&a, "company") == company) {
        return Ok(());
    }
    throw(format!(
        "{field} account {account} does not belong to company {company}"
    ))
}

fn orders(doc: &Value, field: &str) -> Vec<String> {
    let found: BTreeSet<String> = rows(doc, "items")
        .iter()
        .filter_map(|d| set(d, field).map(str::to_string))
        .collect();
    found.into_iter().collect()
}

struct Lookup<'a> {
    side: &'a Side,
    party: &'a str,
    accounts: &'a [String],
    orders: &'a [String],
    include_unallocated: bool,
}

/// `get_advance_journal_entries`.
fn journal_entries(ctx: &mut Ctx<'_>, lookup: &Lookup<'_>) -> Result<Vec<AdvanceEntry>> {
    if lookup.accounts.is_empty() || !ctx.registry.has("Journal Entry Account") {
        return Ok(Vec::new());
    }
    let query = ListQuery::filtered(vec![
        Filter::new("account", "in", strings(lookup.accounts)),
        Filter::eq("party_type", lookup.side.party_type),
        Filter::eq("party", lookup.party),
        Filter::eq("is_advance", "Yes"),
        Filter::eq("docstatus", 1),
        Filter::new(lookup.side.amount_field, ">", 0),
    ])
    .fields(&[
        "name",
        "parent",
        lookup.side.amount_field,
        "reference_type",
        "reference_name",
        "exchange_rate",
    ]);
    let mut found = Vec::new();
    for row in get_all(ctx, "Journal Entry Account", &query)? {
        let row = Value::Object(row);
        let reference = text(&row, "reference_name");
        let wanted = (lookup.include_unallocated && reference.is_empty())
            || (text(&row, "reference_type") == lookup.side.order_doctype
                && lookup.orders.iter().any(|o| o == reference));
        // Tanpa syarat rujukan sama sekali, semua baris ikut.
        if !wanted && (lookup.include_unallocated || !lookup.orders.is_empty()) {
            continue;
        }
        let Some(parent) = record(ctx, "Journal Entry", text(&row, "parent"))? else {
            continue;
        };
        if int(&parent, "docstatus") != 1 {
            continue;
        }
        found.push(AdvanceEntry {
            reference_type: "Journal Entry".into(),
            reference_name: text(&row, "parent").to_string(),
            reference_row: set(&row, "name").map(str::to_string),
            remarks: set(&parent, "remark").map(str::to_string),
            amount: float(&row, lookup.side.amount_field),
            against_order: set(&row, "reference_name").map(str::to_string),
            exchange_rate: float(&row, "exchange_rate"),
            account: None,
            posting_date: text(&parent, "posting_date").to_string(),
        });
    }
    found.sort_by(|a, b| a.posting_date.cmp(&b.posting_date));
    Ok(found)
}

struct PaymentSide {
    payment_type: &'static str,
    account_field: &'static str,
    rate_field: &'static str,
    default_advance: Option<String>,
}

/// `get_common_query`: Payment Entry `name` bila cocok dengan pihak dan akunnya.
fn matching_payment(
    ctx: &mut Ctx<'_>,
    name: &str,
    lookup: &Lookup<'_>,
    payment: &PaymentSide,
) -> Result<Option<AdvanceEntry>> {
    let Some(entry) = record(ctx, "Payment Entry", name)? else {
        return Ok(None);
    };
    let account = text(&entry, payment.account_field);
    let in_party_account = lookup.accounts.iter().any(|a| a == account);
    let in_advance_account = payment.default_advance.as_deref() == Some(account)
        && flag(&entry, "book_advance_payments_in_separate_party_account");
    let matches = int(&entry, "docstatus") == 1
        && text(&entry, "payment_type") == payment.payment_type
        && text(&entry, "party_type") == lookup.side.party_type
        && text(&entry, "party") == lookup.party
        && (in_party_account || in_advance_account);
    Ok(matches.then(|| AdvanceEntry {
        reference_type: "Payment Entry".into(),
        reference_name: name.to_string(),
        reference_row: None,
        remarks: set(&entry, "remarks").map(str::to_string),
        amount: 0.0,
        against_order: None,
        exchange_rate: float(&entry, payment.rate_field),
        account: Some(account.to_string()),
        posting_date: text(&entry, "posting_date").to_string(),
    }))
}

/// `get_advance_payment_entries`: alokasi ke order, lalu sisa yang belum dialokasikan.
fn payment_entries(
    ctx: &mut Ctx<'_>,
    lookup: &Lookup<'_>,
    default_advance: Option<String>,
) -> Result<Vec<AdvanceEntry>> {
    if !ctx.registry.has("Payment Entry") {
        return Ok(Vec::new());
    }
    let receivable = record(ctx, "Party Type", lookup.side.party_type)?
        .is_some_and(|t| text(&t, "account_type") == "Receivable");
    let payment = if receivable {
        PaymentSide {
            payment_type: "Receive",
            account_field: "paid_from",
            rate_field: "source_exchange_rate",
            default_advance,
        }
    } else {
        PaymentSide {
            payment_type: "Pay",
            account_field: "paid_to",
            rate_field: "target_exchange_rate",
            default_advance,
        }
    };
    let mut found = Vec::new();
    if !lookup.orders.is_empty() && ctx.registry.has("Payment Entry Reference") {
        let query = ListQuery::filtered(vec![
            Filter::eq("reference_doctype", lookup.side.order_doctype),
            Filter::new("reference_name", "in", strings(lookup.orders)),
            Filter::eq("docstatus", 1),
        ])
        .fields(&["name", "parent", "reference_name", "allocated_amount"]);
        for row in get_all(ctx, "Payment Entry Reference", &query)? {
            let row = Value::Object(row);
            if let Some(mut entry) = matching_payment(ctx, text(&row, "parent"), lookup, &payment)? {
                entry.amount = float(&row, "allocated_amount");
                entry.reference_row = set(&row, "name").map(str::to_string);
                entry.against_order = set(&row, "reference_name").map(str::to_string);
                found.push(entry);
            }
        }
    }
    if lookup.include_unallocated {
        let query = ListQuery::filtered(vec![
            Filter::eq("docstatus", 1),
            Filter::eq("party_type", lookup.side.party_type),
            Filter::eq("party", lookup.party),
            Filter::new("unallocated_amount", ">", 0),
        ])
        .fields(&["name", "unallocated_amount"])
        .order_by("posting_date asc");
        for row in get_all(ctx, "Payment Entry", &query)? {
            let row = Value::Object(row);
            if let Some(mut entry) = matching_payment(ctx, text(&row, "name"), lookup, &payment)? {
                entry.amount = float(&row, "unallocated_amount");
                found.push(entry);
            }
        }
    }
    Ok(found)
}

/// `get_advance_entries`: jurnal lalu Payment Entry terbuka untuk `doc` (invoice).
pub fn get_advance_entries(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    include_unallocated: bool,
) -> Result<Vec<AdvanceEntry>> {
    let side = side(doctype);
    let party = text(doc, side.party_field);
    let company = text(doc, "company");
    validate_party_account_company(ctx, doc, side.account_field)?;
    let mut accounts: Vec<String> = set(doc, side.account_field)
        .map(str::to_string)
        .into_iter()
        .collect();
    let mut default_advance = None;
    if !party.is_empty() {
        accounts.extend(find_party_account(ctx, side.party_type, party, company)?);
        default_advance = get_party_advance_account(ctx, side.party_type, party, company)?;
    }
    let orders = orders(doc, side.order_field);
    let lookup = Lookup {
        side: &side,
        party,
        accounts: &accounts,
        orders: &orders,
        include_unallocated,
    };
    let mut found = journal_entries(ctx, &lookup)?;
    found.extend(payment_entries(ctx, &lookup, default_advance)?);
    Ok(found)
}

/// `get_amount_to_allocate`: write-off sudah melunasi sebagian invoice.
fn amount_to_allocate(ctx: &mut Ctx<'_>, doc: &Value) -> Result<f64> {
    let company_currency = record(ctx, "Company", text(doc, "company"))?
        .map(|c| text(&c, "default_currency").to_string())
        .unwrap_or_default();
    let base = text(doc, "party_account_currency") == company_currency;
    let (rounded, grand, write_off) = if base {
        ("base_rounded_total", "base_grand_total", "base_write_off_amount")
    } else {
        ("rounded_total", "grand_total", "write_off_amount")
    };
    let total = if truthy(doc.get(rounded)) {
        float(doc, rounded)
    } else {
        float(doc, grand)
    };
    Ok(total - float(doc, write_off))
}

/// `set_advances`: isi ulang tabel `advances` invoice dari voucher uang muka terbuka.
pub fn set_advances(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value) -> Result<()> {
    if !ctx.flags.ignore_permissions
        && !(permissions::has_permission(ctx, "Payment Entry", Perm::Read, None)?
            && permissions::has_permission(ctx, "Journal Entry", Perm::Read, None)?)
    {
        return Err(Error::PermissionDenied(
            "You need read permission on Payment Entry and Journal Entry to get advances.".into(),
        ));
    }
    put(doc, "advances", Value::Array(Vec::new()));
    if flag(doc, "is_return") {
        return Ok(());
    }
    let only_allocated = flag(doc, "only_include_allocated_payments");
    let entries = get_advance_entries(ctx, doctype, doc, !only_allocated)?;
    let amount = amount_to_allocate(ctx, doc)?;
    let posting_date = doc.get("posting_date").cloned().unwrap_or(Value::Null);
    let mut allocated = 0.0;
    for entry in entries {
        let part = (amount - allocated).min(entry.amount);
        allocated += part;
        let mut row = Map::new();
        row.insert("doctype".into(), Value::from(format!("{doctype} Advance")));
        row.insert("reference_type".into(), Value::from(entry.reference_type));
        row.insert("reference_name".into(), Value::from(entry.reference_name));
        row.insert("reference_row".into(), Value::from(entry.reference_row));
        row.insert("remarks".into(), Value::from(entry.remarks));
        row.insert("advance_amount".into(), Value::from(entry.amount));
        row.insert("allocated_amount".into(), Value::from(part));
        row.insert("ref_exchange_rate".into(), Value::from(entry.exchange_rate));
        row.insert("difference_posting_date".into(), posting_date.clone());
        if let Some(account) = entry.account {
            row.insert("account".into(), Value::from(account));
        }
        append(doc, "advances", row);
    }
    Ok(())
}
