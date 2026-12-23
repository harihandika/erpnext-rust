//! Loyalty Program (`loyalty_program.py` dan `sales_invoice/services/loyalty.py`): tier, perolehan dan
//! penukaran poin lewat Sales Invoice.
//!
//! Beda dengan Python: poin yang sudah ditukar mengurangi sisa lot (Python menambahkannya lagi karena
//! `get_redemption_details` menjumlahkan poin negatif).
//! Belum: retur, POS, Sales Order, `auto_opt_in` (`get_loyalty_programs`).

use std::collections::BTreeMap;

use erp_accounts_core::LoyaltyPointEntry;
use frappe_core::document;
use frappe_core::meta::DocTypeInfo;
use frappe_core::meta::chrono::{Days, NaiveDate};
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::store::{self, Row};
use frappe_core::{Ctx, Perm, Registry, Result};

use crate::SalesInvoice;
use crate::common::{float, require, row_of, set, text, throw};
use crate::payment_mapper::child_rows;

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

fn int(row: &Row, key: &str) -> i64 {
    row.get(key).map_or(0, |v| frappe_core::num::cint(v, 0))
}

fn date(row: &Row, key: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text(row, key), "%Y-%m-%d").ok()
}

/// Entri poin seorang pelanggan pada satu program.
fn entries(ctx: &mut Ctx<'_>, customer: &str, program: &str, company: &str) -> Result<Vec<Row>> {
    let mut filters = vec![
        ("customer", Value::from(customer)),
        ("loyalty_program", Value::from(program)),
    ];
    if !company.is_empty() {
        filters.push(("company", Value::from(company)));
    }
    ctx.store.find(LoyaltyPointEntry::DOCTYPE, &filters)
}

/// `get_loyalty_details`: saldo poin dan total belanja sampai `on`.
fn balance(
    ctx: &mut Ctx<'_>,
    customer: &str,
    program: &str,
    company: &str,
    on: NaiveDate,
    include_expired: bool,
) -> Result<(i64, f64)> {
    let (mut points, mut spent) = (0, 0.0);
    for row in entries(ctx, customer, program, company)? {
        if date(&row, "posting_date").is_none_or(|d| d > on) {
            continue;
        }
        if !include_expired && date(&row, "expiry_date").is_none_or(|d| d < on) {
            continue;
        }
        points += int(&row, "loyalty_points");
        spent += num(&row, "purchase_amount");
    }
    Ok((points, spent))
}

/// Tier untuk total belanja `spent`: nama dan `collection_factor`.
fn tier(ctx: &mut Ctx<'_>, program: &str, spent: f64) -> Result<(String, f64)> {
    let mut rules = child_rows(ctx, "Loyalty Program Collection", program, "collection_rules")?;
    rules.sort_by(|a, b| num(a, "min_spent").total_cmp(&num(b, "min_spent")));
    let mut found = (String::new(), 0.0);
    for (i, rule) in rules.iter().enumerate() {
        if i == 0 || spent >= num(rule, "min_spent") {
            found = (
                text(rule, "tier_name").to_string(),
                num(rule, "collection_factor"),
            );
        } else {
            break;
        }
    }
    Ok(found)
}

fn program_row(ctx: &mut Ctx<'_>, program: &str) -> Result<Row> {
    let row = row_of(ctx, "Loyalty Program", program)?;
    if row.is_empty() {
        return throw(format!("Loyalty Program {program} not found"));
    }
    Ok(row)
}

fn customer_program(ctx: &mut Ctx<'_>, customer: &str) -> Result<String> {
    if !ctx.registry.has("Customer") || customer.is_empty() {
        return Ok(String::new());
    }
    Ok(text(&row_of(ctx, "Customer", customer)?, "loyalty_program").to_string())
}

/// `validate_loyalty_points` untuk Sales Invoice yang menukar poin; mengisi program, akun, dan cost center.
pub(crate) fn set_redemption(ctx: &mut Ctx<'_>, invoice: &mut SalesInvoice) -> Result<()> {
    if !invoice.redeem_loyalty_points || invoice.loyalty_points == 0 {
        return Ok(());
    }
    let customer = set(&invoice.customer).unwrap_or("").to_string();
    let program = match set(&invoice.loyalty_program) {
        Some(p) => p.to_string(),
        None => customer_program(ctx, &customer)?,
    };
    if program.is_empty() {
        return Ok(());
    }
    let row = program_row(ctx, &program)?;
    if text(&row, "company") != set(&invoice.company).unwrap_or("") {
        return throw("The Loyalty Program isn't valid for the selected company");
    }
    if invoice.loyalty_points < 0 {
        return throw("Loyalty Points to redeem must be greater than 0.");
    }
    let on = invoice.posting_date.unwrap_or_else(|| ctx.now().date());
    let company = set(&invoice.company).unwrap_or("").to_string();
    let (points, _) = balance(ctx, &customer, &program, &company, on, false)?;
    if invoice.loyalty_points > points {
        return throw("You don't have enough Loyalty Points to redeem");
    }
    let amount = invoice.loyalty_points as f64 * num(&row, "conversion_factor");
    invoice.loyalty_amount = crate::common::decimal(amount);
    invoice.loyalty_program = Some(program);
    if set(&invoice.loyalty_redemption_account).is_none() {
        invoice.loyalty_redemption_account = Some(text(&row, "expense_account").to_string());
    }
    if set(&invoice.loyalty_redemption_cost_center).is_none() {
        invoice.loyalty_redemption_cost_center = Some(text(&row, "cost_center").to_string());
    }
    Ok(())
}

/// Penukaran tidak boleh melebihi total invoice (dicek setelah total dihitung).
pub(crate) fn check_redemption_total(invoice: &SalesInvoice) -> Result<()> {
    if !invoice.redeem_loyalty_points || invoice.loyalty_amount.is_zero() {
        return Ok(());
    }
    let total = if invoice.disable_rounded_total || invoice.rounded_total.is_zero() {
        invoice.grand_total
    } else {
        invoice.rounded_total
    };
    if invoice.loyalty_amount > total {
        return throw("You can't redeem Loyalty Points having more value than the Total Amount.");
    }
    Ok(())
}

/// `_set_loyalty_program_tier`.
fn set_customer_tier(ctx: &mut Ctx<'_>, customer: &str, program: &str, company: &str) -> Result<()> {
    if !ctx.registry.has("Customer") || row_of(ctx, "Customer", customer)?.is_empty() {
        return Ok(());
    }
    let today = ctx.now().date();
    let (_, spent) = balance(ctx, customer, program, company, today, true)?;
    let (name, _) = tier(ctx, program, spent)?;
    let values = [("loyalty_program_tier", Value::from(name))];
    store::set_value(ctx.store, "Customer", customer, &values)
}

fn insert_entry(ctx: &mut Ctx<'_>, entry: Value) -> Result<()> {
    let mut entry: LoyaltyPointEntry = serde_json::from_value(entry)?;
    let kept = ctx.flags.ignore_permissions;
    ctx.flags.ignore_permissions = true;
    let inserted = document::insert(ctx, &mut entry);
    ctx.flags.ignore_permissions = kept;
    inserted
}

/// `make_loyalty_point_entry`: poin yang diperoleh dari sebuah invoice.
fn earn(ctx: &mut Ctx<'_>, invoice: &SalesInvoice, program: &str) -> Result<()> {
    let customer = set(&invoice.customer).unwrap_or("");
    let company = set(&invoice.company).unwrap_or("");
    let posting = invoice.posting_date.unwrap_or_else(|| ctx.now().date());
    let eligible = float(invoice.grand_total) - float(invoice.loyalty_amount).trunc();
    let row = program_row(ctx, program)?;
    let started = date(&row, "from_date").is_some_and(|from| from <= posting);
    if !started || date(&row, "to_date").is_some_and(|to| to < posting) {
        return Ok(());
    }
    let (_, spent) = balance(ctx, customer, program, company, posting, true)?;
    let (name, factor) = tier(ctx, program, spent + eligible)?;
    let factor = if factor == 0.0 { 1.0 } else { factor };
    let points = (eligible / factor).trunc() as i64;
    let duration = u64::try_from(int(&row, "expiry_duration")).unwrap_or(0);
    let expiry = match duration {
        0 => None,
        days => posting.checked_add_days(Days::new(days)),
    };
    let expiry = expiry.map_or_else(|| "9999-12-31".to_string(), |d| d.to_string());
    let entry = json!({
        "company": company, "loyalty_program": program, "loyalty_program_tier": name, "customer": customer,
        "invoice_type": "Sales Invoice", "invoice": invoice.base.name, "loyalty_points": points,
        "purchase_amount": crate::common::json(eligible), "expiry_date": expiry,
        "posting_date": posting.to_string(),
    });
    insert_entry(ctx, entry)?;
    set_customer_tier(ctx, customer, program, company)
}

/// `apply_loyalty_points`: kurangi lot yang paling cepat kedaluwarsa lebih dulu.
fn redeem(ctx: &mut Ctx<'_>, invoice: &SalesInvoice, program: &str) -> Result<()> {
    let customer = set(&invoice.customer).unwrap_or("");
    let company = set(&invoice.company).unwrap_or("");
    let posting = invoice.posting_date.unwrap_or_else(|| ctx.now().date());
    let all = entries(ctx, customer, program, company)?;
    let mut used: BTreeMap<&str, i64> = BTreeMap::new();
    for row in all.iter().filter(|r| int(r, "loyalty_points") < 0) {
        *used.entry(text(row, "redeem_against")).or_default() -= int(row, "loyalty_points");
    }
    let mut lots: Vec<&Row> = all
        .iter()
        .filter(|r| int(r, "loyalty_points") > 0)
        .filter(|r| date(r, "expiry_date").is_some_and(|d| d >= posting))
        .filter(|r| text(r, "invoice") != invoice.base.name)
        .collect();
    lots.sort_by_key(|r| (date(r, "expiry_date"), text(r, "name").to_string()));
    let mut left = invoice.loyalty_points;
    for lot in lots {
        let available = int(lot, "loyalty_points") - used.get(text(lot, "name")).copied().unwrap_or(0);
        let taken = available.min(left);
        if taken <= 0 {
            continue;
        }
        let entry = json!({
            "company": company, "loyalty_program": program,
            "loyalty_program_tier": lot.get("loyalty_program_tier"), "customer": customer,
            "invoice_type": "Sales Invoice", "invoice": invoice.base.name, "redeem_against": text(lot, "name"),
            "loyalty_points": -taken, "purchase_amount": crate::common::json(float(invoice.grand_total)),
            "expiry_date": lot.get("expiry_date"), "posting_date": posting.to_string(),
        });
        insert_entry(ctx, entry)?;
        left -= taken;
        if left < 1 {
            break;
        }
    }
    Ok(())
}

/// Entri poin saat invoice disubmit.
pub(crate) fn on_invoice_submit(ctx: &mut Ctx<'_>, invoice: &SalesInvoice) -> Result<()> {
    let Some(program) = set(&invoice.loyalty_program) else {
        return Ok(());
    };
    if !ctx.registry.has("Loyalty Program") {
        return Ok(());
    }
    if !invoice.dont_create_loyalty_points {
        earn(ctx, invoice, program)?;
    }
    if invoice.redeem_loyalty_points && invoice.loyalty_points != 0 {
        redeem(ctx, invoice, program)?;
    }
    Ok(())
}

/// `delete_loyalty_point_entry`: invoice yang poinnya sudah ditukar tidak bisa dibatalkan.
pub(crate) fn on_invoice_cancel(ctx: &mut Ctx<'_>, invoice: &SalesInvoice) -> Result<()> {
    let Some(program) = set(&invoice.loyalty_program) else {
        return Ok(());
    };
    if !ctx.registry.has(LoyaltyPointEntry::DOCTYPE) {
        return Ok(());
    }
    let filters = [("invoice", Value::from(invoice.base.name.as_str()))];
    let own = ctx.store.find(LoyaltyPointEntry::DOCTYPE, &filters)?;
    let Some(earned) = own.iter().find(|r| int(r, "loyalty_points") > 0) else {
        return Ok(());
    };
    let against = [("redeem_against", Value::from(text(earned, "name")))];
    let spent: Vec<String> = ctx
        .store
        .find(LoyaltyPointEntry::DOCTYPE, &against)?
        .iter()
        .map(|r| text(r, "invoice").to_string())
        .collect();
    if !spent.is_empty() {
        return throw(format!(
            "Sales Invoice cannot be cancelled since the Loyalty Points earned has been redeemed. First cancel the Sales Invoice No {}",
            spent.join(", ")
        ));
    }
    ctx.store.delete(LoyaltyPointEntry::DOCTYPE, &filters)?;
    let customer = set(&invoice.customer).unwrap_or("");
    let company = set(&invoice.company).unwrap_or("");
    set_customer_tier(ctx, customer, program, company)
}

/// `get_loyalty_program_details`: isi program pelanggan, tanpa saldo poin.
fn program_details(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let arg = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let customer = arg("customer");
    require(ctx, "Customer", Perm::Read, &customer)?;
    let mut program = arg("loyalty_program");
    if program.is_empty() {
        program = customer_program(ctx, &customer)?;
    }
    if program.is_empty() {
        if args
            .get("silent")
            .is_some_and(|v| frappe_core::num::cint(v, 0) != 0)
        {
            return Ok(json!({"loyalty_programs": null}));
        }
        return throw("Customer isn't enrolled in any Loyalty Program");
    }
    let mut out = serde_json::to_value(program_row(ctx, &program)?)?;
    out["loyalty_program"] = Value::from(program);
    Ok(out)
}

/// `get_loyalty_program_details_with_points`.
fn details(ctx: &mut Ctx<'_>, args: &Row) -> Result<Value> {
    let arg = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let customer = arg("customer");
    require(ctx, "Customer", Perm::Read, &customer)?;
    let silent = args
        .get("silent")
        .is_some_and(|v| frappe_core::num::cint(v, 0) != 0);
    let mut program = arg("loyalty_program");
    if program.is_empty() {
        program = customer_program(ctx, &customer)?;
    }
    if program.is_empty() {
        if silent {
            return Ok(json!({"loyalty_programs": null}));
        }
        return throw("Customer isn't enrolled in any Loyalty Program");
    }
    let company = arg("company");
    let on = NaiveDate::parse_from_str(&arg("expiry_date"), "%Y-%m-%d").unwrap_or_else(|_| ctx.now().date());
    let include_expired = args
        .get("include_expired_entry")
        .is_some_and(|v| frappe_core::num::cint(v, 0) != 0);
    let row = program_row(ctx, &program)?;
    let (points, spent) = balance(ctx, &customer, &program, &company, on, include_expired)?;
    let current = num(args, "current_transaction_amount");
    let (name, factor) = tier(ctx, &program, spent + current)?;
    let mut out = serde_json::to_value(&row)?;
    out["loyalty_program"] = Value::from(program);
    out["loyalty_points"] = Value::from(points);
    out["total_spent"] = crate::common::json(spent);
    out["tier_name"] = Value::from(name);
    out["collection_factor"] = crate::common::json(factor);
    Ok(out)
}

pub fn register(reg: &mut Registry) {
    const PATH: &str = "erpnext.accounts.doctype.loyalty_program.loyalty_program";
    reg.whitelist(
        &format!("{PATH}.get_loyalty_program_details_with_points"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| details(ctx, &args)),
    );
    reg.whitelist(
        &format!("{PATH}.get_loyalty_program_details"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| program_details(ctx, &args)),
    );
    reg.whitelist(
        &format!("{PATH}.get_redeemption_factor"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let arg = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").to_string();
            let customer = arg("customer");
            require(ctx, SalesInvoice::DOCTYPE, Perm::Read, "")?;
            if !customer.is_empty() {
                require(ctx, "Customer", Perm::Read, &customer)?;
            }
            let mut program = arg("loyalty_program");
            if program.is_empty() {
                program = customer_program(ctx, &customer)?;
            }
            if program.is_empty() {
                return throw("Customer isn't enrolled in any Loyalty Program");
            }
            Ok(crate::common::json(num(
                &program_row(ctx, &program)?,
                "conversion_factor",
            )))
        }),
    );
    reg.whitelist(
        "erpnext.accounts.doctype.sales_invoice.services.loyalty.set_loyalty_program",
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let arg = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").to_string();
            let customer = arg("customer");
            require(ctx, "Customer", Perm::Write, &customer)?;
            let values = [("loyalty_program", Value::from(arg("loyalty_program")))];
            store::set_value(ctx.store, "Customer", &customer, &values)?;
            Ok(Value::Null)
        })
        .methods(&["POST"]),
    );
}
