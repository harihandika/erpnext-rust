//! Opening Invoice Creation Tool (ACC-03-008): buat Sales/Purchase Invoice saldo awal dari daftar.
//!
//! Beda dari Python: semua baris dibuat dalam satu transaksi (gagal satu, batal semua) dan selalu sinkron,
//! juga untuk 50 baris ke atas. Dimensi akuntansi tambahan belum disalin.

use frappe_core::document;
use frappe_core::meta::serde_json::{self, Value, json};
use frappe_core::method::Method;
use frappe_core::rename::{RenameOptions, rename};
use frappe_core::store::Row;
use frappe_core::{Ctx, Perm, Registry, Result, single};

use crate::common::{doc_arg, float, require, row_of, text, throw};
use crate::{PurchaseInvoice, SalesInvoice};

const TOOL: &str = "Opening Invoice Creation Tool";

fn num(row: &Row, key: &str) -> f64 {
    row.get(key).map_or(0.0, |v| float(frappe_core::num::flt(v)))
}

/// `get_temporary_opening_account`.
pub fn temporary_opening_account(ctx: &mut Ctx<'_>, company: &str) -> Result<String> {
    let accounts = ctx.store.find(
        "Account",
        &[
            ("company", Value::from(company)),
            ("account_type", Value::from("Temporary")),
        ],
    )?;
    match accounts.first() {
        Some(row) => Ok(text(row, "name").to_string()),
        None => throw("Please add a Temporary Opening account in Chart of Accounts"),
    }
}

/// `add_party`: pakai pihak dengan nama yang sama, atau buat baru.
fn add_party(ctx: &mut Ctx<'_>, party_type: &str, party: &str) -> Result<String> {
    let field = if party_type == "Customer" {
        "customer_name"
    } else {
        "supplier_name"
    };
    let found = ctx.store.find(party_type, &[(field, Value::from(party))])?;
    if found.len() > 1 {
        return throw(format!(
            "Multiple {party_type} records match {party}. Please select the Party ID."
        ));
    }
    if let Some(row) = found.first() {
        return Ok(text(row, "name").to_string());
    }
    let group = if party_type == "Supplier" {
        let group = single::get_value(ctx, "Buying Settings", "supplier_group")?;
        match group.as_str().filter(|g| !g.is_empty()) {
            Some(g) => Some(g.to_string()),
            None => return throw("Please Set Supplier Group in Buying Settings."),
        }
    } else {
        None
    };
    let saved = ctx.flags.ignore_mandatory;
    ctx.flags.ignore_mandatory = true;
    let name = if party_type == "Customer" {
        let mut doc: erp_party::Customer = serde_json::from_value(json!({"customer_name": party}))?;
        document::insert(ctx, &mut doc).map(|()| doc.base.name.clone())
    } else {
        let mut doc: erp_party::Supplier =
            serde_json::from_value(json!({"supplier_name": party, "supplier_group": group}))?;
        document::insert(ctx, &mut doc).map(|()| doc.base.name.clone())
    };
    ctx.flags.ignore_mandatory = saved;
    name
}

struct Plan {
    invoice: Value,
    number: String,
}

fn plan(ctx: &mut Ctx<'_>, tool: &Row, line: &Row, idx: usize) -> Result<Plan> {
    let company = text(tool, "company");
    let sales = text(tool, "invoice_type") == "Sales";
    let party_type = if sales { "Customer" } else { "Supplier" };
    let company_row = row_of(ctx, "Company", company)?;
    let today = ctx.now().date().format("%Y-%m-%d").to_string();
    let or = |key: &str, fallback: &str| match text(line, key) {
        "" => fallback.to_string(),
        value => value.to_string(),
    };

    let qty = match line.get("qty") {
        Some(Value::Null) | None => 1.0,
        Some(Value::String(s)) if s.is_empty() => 1.0,
        _ => num(line, "qty"),
    };
    if !qty.is_finite() || qty <= 0.0 {
        return throw(format!("Row #{idx}: Quantity must be a positive number"));
    }
    let temporary = match text(line, "temporary_opening_account") {
        "" => temporary_opening_account(ctx, company)?,
        account => account.to_string(),
    };

    let mut party = text(line, "party").to_string();
    let create = num(tool, "create_missing_party") != 0.0;
    if create {
        let party_name = text(line, "party_name");
        if party.is_empty() && party_name.is_empty() {
            return throw(format!("Row #{idx}: Either Party ID or Party Name is required"));
        }
        if party.is_empty() {
            party = add_party(ctx, party_type, party_name)?;
        }
        if row_of(ctx, party_type, &party)?.is_empty() {
            party = add_party(ctx, party_type, &party)?;
        }
    } else {
        if party.is_empty() {
            return throw(format!("Row #{idx}: Party ID is required"));
        }
        if row_of(ctx, party_type, &party)?.is_empty() {
            return throw(format!("Row #{idx}: {party_type} {party} does not exist."));
        }
    }

    let outstanding = num(line, "outstanding_amount");
    if outstanding == 0.0 {
        return throw(format!(
            "Row #{idx}: Outstanding Amount is required to create the Opening {} Invoices",
            text(tool, "invoice_type")
        ));
    }
    let account_type = text(&row_of(ctx, "Account", &temporary)?, "account_type").to_string();
    if account_type != "Temporary" {
        return throw(format!(
            "Row #{idx}: {temporary} account is not of type Temporary"
        ));
    }

    let cost_center = match text(line, "cost_center") {
        "" => text(&company_row, "cost_center").to_string(),
        value => value.to_string(),
    };
    if cost_center.is_empty() {
        return throw(format!(
            "Please set the Default Cost Center in {company} company."
        ));
    }
    let mut uom = String::new();
    if ctx.registry.has("Stock Settings") {
        uom = single::get_value(ctx, "Stock Settings", "stock_uom")?
            .as_str()
            .unwrap_or("")
            .to_string();
    }
    if uom.is_empty() {
        uom = "Nos".into();
    }
    let item_name = or("item_name", "Opening Invoice Item");
    let precision = crate::common::Money::of(ctx);
    let amount = precision.flt(outstanding);
    let mut rate = precision.flt(amount / qty);
    let mut quantity = qty;
    let mut description = item_name.clone();
    if precision.flt(rate * qty) != amount {
        description.push_str(&format!("<br>Original Quantity: {qty}"));
        (quantity, rate) = (1.0, amount);
    }
    let project = match text(line, "project") {
        "" => text(tool, "project").to_string(),
        value => value.to_string(),
    };
    let account_field = if sales {
        "income_account"
    } else {
        "expense_account"
    };
    let mut item = json!({"item_name": item_name, "description": description, "uom": uom,
        "conversion_factor": 1, "qty": quantity, "rate": rate, "cost_center": cost_center,
        "project": project});
    item[account_field] = Value::from(temporary);

    let currency = or("currency", text(&company_row, "default_currency"));
    let mut invoice = json!({"company": company, "is_opening": "Yes", "set_posting_time": 1,
        "posting_date": or("posting_date", &today), "due_date": or("due_date", &today),
        "currency": currency, "letter_head": company_row.get("default_letter_head"),
        "cost_center": tool.get("cost_center"), "disable_rounded_total": 1,
        "naming_series": if sales { "ACC-SINV-.YYYY.-" } else { "ACC-PINV-.YYYY.-" },
        "items": [item]});
    invoice[if sales { "customer" } else { "supplier" }] = Value::from(party);
    if !sales {
        for (to, from) in [
            ("bill_no", "supplier_invoice_no"),
            ("bill_date", "supplier_invoice_date"),
        ] {
            if !text(line, from).is_empty() {
                invoice[to] = Value::from(text(line, from));
            }
        }
    }
    Ok(Plan {
        invoice,
        number: text(line, "invoice_number").to_string(),
    })
}

/// `make_invoices`: buat dan submit seluruh invoice; mengembalikan namanya.
pub fn make_invoices(ctx: &mut Ctx<'_>, tool: &Row) -> Result<Vec<String>> {
    require(ctx, TOOL, Perm::Write, "")?;
    if text(tool, "company").is_empty() {
        return throw("Please select the Company");
    }
    let lines: Vec<Row> = match tool.get("invoices") {
        Some(value) => serde_json::from_value(value.clone())?,
        None => Vec::new(),
    };
    let sales = text(tool, "invoice_type") == "Sales";
    ctx.transaction(|ctx| {
        let mut names = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            let plan = plan(ctx, tool, line, i + 1)?;
            let saved = ctx.flags.ignore_mandatory;
            ctx.flags.ignore_mandatory = true;
            let name = if sales {
                create::<SalesInvoice>(ctx, plan)
            } else {
                create::<PurchaseInvoice>(ctx, plan)
            };
            ctx.flags.ignore_mandatory = saved;
            names.push(name?);
        }
        Ok(names)
    })
}

/// Sisipkan, ganti nama ke nomor invoice bila diminta, lalu submit.
fn create<T: frappe_core::document::Controller>(ctx: &mut Ctx<'_>, plan: Plan) -> Result<String> {
    let mut doc: T = serde_json::from_value(plan.invoice)?;
    document::insert(ctx, &mut doc)?;
    let mut name = doc.base().name.clone();
    if !plan.number.is_empty() {
        name = rename::<T>(
            ctx,
            &name,
            &plan.number,
            RenameOptions {
                force: true,
                merge: false,
            },
        )?;
    }
    let mut doc: T = document::get(ctx, &name)?;
    document::submit(ctx, &mut doc)?;
    Ok(name)
}

pub fn register(reg: &mut Registry) {
    const PATH: &str = "erpnext.accounts.doctype.opening_invoice_creation_tool.opening_invoice_creation_tool";
    reg.whitelist(
        &format!("{PATH}.make_invoices"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let tool = doc_arg(&args)?;
            Ok(json!(make_invoices(ctx, &tool)?))
        })
        .methods(&["POST"]),
    );
    reg.whitelist(
        &format!("{PATH}.get_temporary_opening_account"),
        Method::new(|ctx: &mut Ctx<'_>, args: Row| {
            let company = text(&args, "company").to_string();
            if company.is_empty() {
                return Ok(Value::Null);
            }
            require(ctx, "Company", Perm::Read, &company)?;
            Ok(Value::from(temporary_opening_account(ctx, &company)?))
        })
        .methods(&["GET", "POST"]),
    );
}
