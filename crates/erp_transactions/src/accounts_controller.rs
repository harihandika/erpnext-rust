//! Bagian dasar `AccountsController` (`erpnext/controllers/accounts_controller.py`) untuk semua dokumen
//! transaksi: mata uang dan kurs price list, price list aktif, supplier ditahan, tahun buku, qty nol, total
//! negatif, jadwal pembayaran ([`crate::payment_schedule`]), validasi pihak ([`crate::party`]), dan job harian
//! `update_invoice_status`.
//!
//! Dokumen dalam bentuk JSON ([`crate::value`]). Crate modul memanggil [`validate`] dari hook `validate`
//! controllernya, atau memanggil bagian-bagiannya satu per satu.
//!
//! Belum: uang muka (`set_advances`, gain/loss), deferred accounting, transfer internal, Shipping Rule, accounting dimension,
//! `validate_against_voucher_outstanding`, regional/e-invoice, dan diskon hasil mapping.

use erp_accounts_core::controllers::get_fiscal_year;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::Value;
use frappe_core::num::flt;
use frappe_core::query::{Filter, ListQuery, get_all};
use frappe_core::scheduler::Frequency;
use frappe_core::{Ctx, Error, Registry, Result, store};

use crate::exchange::{Side, get_exchange_rate};
use crate::value::{date, flag, float, int, put, record, rows, set, setting_flag, text, throw};

/// Method Python yang digantikan [`update_invoice_status`] (kunci `Scheduled Job Type`).
pub const UPDATE_INVOICE_STATUS_JOB: &str = "erpnext.controllers.accounts_controller.update_invoice_status";

/// Mendaftarkan fungsi whitelist ([`crate::api`]) dan job terjadwal mesin transaksi (`scheduler_events` di
/// `hooks.py`). Panggil setelah DocType modul didaftarkan: job Rust menggantikan job Python (tidak diteruskan lagi ke bench), jadi baru didaftarkan bila
/// Sales Invoice dan Purchase Invoice keduanya dilayani Rust.
pub fn register(reg: &mut Registry) -> &mut Registry {
    if reg.has("Sales Invoice") && reg.has("Purchase Invoice") {
        reg.scheduler_event(
            Frequency::DailyMaintenance,
            UPDATE_INVOICE_STATUS_JOB,
            update_invoice_status,
        );
    }
    crate::linked_company_permission::register(reg);
    crate::item_close::register(reg);
    crate::item_variant::register(reg);
    crate::transaction_base::register(reg);
    crate::accounts_endpoints::register(reg);
    crate::subcontracting_controller::register(reg);
    crate::subcontracting_inward_controller::register(reg);
    crate::promotional_scheme::register(reg);
    crate::api::register(reg)
}

/// `validate_enabled_taxes_and_charges`: template pajak yang dipakai tidak boleh dinonaktifkan.
pub fn validate_enabled_taxes_and_charges(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<()> {
    let master = ctx
        .doctype(doctype)
        .ok()
        .and_then(|m| m.field("taxes_and_charges"))
        .and_then(|f| f.options.clone());
    let (Some(master), Some(template)) = (master, set(doc, "taxes_and_charges")) else {
        return Ok(());
    };
    if record(ctx, &master, template)?.is_some_and(|t| flag(&t, "disabled")) {
        return throw(format!("{master} '{template}' is disabled"));
    }
    Ok(())
}

/// `validate_tax_account_company`: akun baris pajak bukan akun piutang/hutang dan milik company dokumen.
pub fn validate_tax_account_company(ctx: &mut Ctx<'_>, doc: &Value) -> Result<()> {
    let company = text(doc, "company");
    for row in rows(doc, "taxes") {
        let Some(name) = set(row, "account_head") else {
            continue;
        };
        let account = record(ctx, "Account", name)?.unwrap_or(Value::Null);
        let idx = int(row, "idx");
        let account_type = text(&account, "account_type");
        if account_type == "Receivable" || account_type == "Payable" {
            return throw(format!(
                "Row {idx}: <strong>{name}</strong> is a {account_type} account and cannot be used as \
                 Taxes and Charges Account. Please select a different account."
            ));
        }
        if text(&account, "company") != company {
            return throw(format!(
                "Row #{idx}: Account {name} does not belong to company {company}"
            ));
        }
    }
    Ok(())
}

/// `company_currency`: mata uang bawaan Company.
pub fn company_currency(ctx: &mut Ctx<'_>, company: &str) -> Result<String> {
    let row = record(ctx, "Company", company)?.ok_or_else(|| Error::not_found("Company", company))?;
    Ok(text(&row, "default_currency").to_string())
}

fn has_field(ctx: &Ctx<'_>, doctype: &str, field: &str) -> bool {
    ctx.doctype(doctype).is_ok_and(|m| m.field(field).is_some())
}

fn label(ctx: &Ctx<'_>, doctype: &str, field: &str) -> String {
    ctx.doctype(doctype)
        .ok()
        .and_then(|m| m.field(field))
        .and_then(|f| f.label.clone())
        .unwrap_or_else(|| field.to_string())
}

/// `is_stock_receipt`: dokumen penerimaan barang (baris ditolak boleh qty nol).
pub fn is_stock_receipt(doctype: &str, doc: &Value) -> bool {
    doctype == "Purchase Receipt" || (doctype == "Purchase Invoice" && flag(doc, "update_stock"))
}

/// `validate_qty_is_not_zero`: baris dengan qty 0 ditolak (`InvalidQtyError`), kecuali `allow_zero_qty`.
pub fn validate_qty_is_not_zero(doctype: &str, doc: &Value, allow_zero_qty: bool) -> Result<()> {
    if allow_zero_qty || flag(doc, "is_return") || flag(doc, "is_debit_note") {
        return Ok(());
    }
    for item in rows(doc, "items") {
        if is_stock_receipt(doctype, doc) && float(item, "rejected_qty") != 0.0 {
            continue;
        }
        if float(item, "qty") == 0.0 {
            return Err(Error::validation_kind(
                "InvalidQtyError",
                format!(
                    "Row #{}: Quantity for Item {} cannot be zero.",
                    int(item, "idx"),
                    text(item, "item_code")
                ),
            ));
        }
    }
    Ok(())
}

/// `validate_price_list`: price list harus aktif dan untuk sisi transaksi yang benar (kecuali transfer internal,
/// atau retur yang memakai price list dokumen asalnya).
pub fn validate_price_list(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    internal_transfer: bool,
) -> Result<()> {
    let (field, side) = if set(doc, "selling_price_list").is_some() {
        ("selling_price_list", "selling")
    } else {
        ("buying_price_list", "buying")
    };
    let Some(price_list) = set(doc, field) else {
        return Ok(());
    };
    let details = record(ctx, "Price List", price_list)?.unwrap_or(Value::Null);
    if flag(&details, "enabled") && (flag(&details, side) || internal_transfer) {
        return Ok(());
    }
    if flag(doc, "is_return") {
        if let Some(against) = set(doc, "return_against") {
            let original = record(ctx, doctype, against)?;
            if original.is_some_and(|o| int(&o, "docstatus") == 1 && text(&o, field) == price_list) {
                return Ok(());
            }
        }
    }
    if !flag(&details, "enabled") {
        return throw(format!("Price List {price_list} is disabled"));
    }
    throw(format!(
        "Price List {price_list} cannot be used on a {side} transaction"
    ))
}

/// `ensure_supplier_is_not_blocked`: supplier yang sedang ditahan (`on_hold`) untuk jenis transaksi ini ditolak.
pub fn ensure_supplier_is_not_blocked(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<()> {
    if flag(doc, "is_return") {
        return Ok(());
    }
    let (hold_type, suppliers): (&str, Vec<&str>) = match doctype {
        "Purchase Order" | "Purchase Invoice" => ("Invoices", vec![text(doc, "supplier")]),
        "Purchase Receipt" | "Supplier Quotation" => ("All", vec![text(doc, "supplier")]),
        "Request for Quotation" => (
            "All",
            rows(doc, "suppliers")
                .iter()
                .map(|r| text(r, "supplier"))
                .collect(),
        ),
        "Payment Entry" if text(doc, "party_type") == "Supplier" => ("Payments", vec![text(doc, "party")]),
        _ => return Ok(()),
    };
    let today = ctx.now().date();
    let mut seen = Vec::new();
    for supplier in suppliers.into_iter().filter(|s| !s.is_empty()) {
        if seen.contains(&supplier) {
            continue;
        }
        seen.push(supplier);
        let Some(row) = record(ctx, "Supplier", supplier)? else {
            continue;
        };
        let row_hold = text(&row, "hold_type");
        let blocked = flag(&row, "on_hold") && (row_hold == "All" || row_hold == hold_type);
        let active = date(&row, "release_date").is_none_or(|release| today < release);
        if blocked && active {
            return throw(format!(
                "{supplier} is blocked so this transaction cannot proceed"
            ));
        }
    }
    Ok(())
}

/// `validate_date_with_fiscal_year`: tanggal posting/transaksi harus berada di tahun buku aktif company; field
/// `fiscal_year` (bila ada) diisi tahun itu.
pub fn validate_date_with_fiscal_year(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value) -> Result<()> {
    let field = if has_field(ctx, doctype, "posting_date") {
        "posting_date"
    } else if has_field(ctx, doctype, "transaction_date") {
        "transaction_date"
    } else {
        return Ok(());
    };
    let Some(day) = date(doc, field) else {
        return Ok(());
    };
    let company = set(doc, "company").map(str::to_string);
    let (name, _, _) = get_fiscal_year(ctx, day, company.as_deref()).map_err(|e| match e.kind() {
        "FiscalYearError" => Error::validation_kind(
            "FiscalYearError",
            e.to_string().replacen("Date", &label(ctx, doctype, field), 1),
        ),
        _ => e,
    })?;
    if has_field(ctx, doctype, "fiscal_year") && text(doc, "fiscal_year") != name {
        put(doc, "fiscal_year", name);
    }
    Ok(())
}

/// `set_price_list_currency(buying_or_selling)`: mata uang price list, kurs price list, dan kurs dokumen
/// terhadap mata uang company.
pub fn set_price_list_currency(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &mut Value,
    company_currency: &str,
    side: Side,
) -> Result<()> {
    if !has_field(ctx, doctype, "currency") {
        return Ok(());
    }
    let transaction_date = if has_field(ctx, doctype, "posting_date") {
        date(doc, "posting_date")
    } else {
        date(doc, "transaction_date")
    }
    .unwrap_or_else(|| ctx.now().date());
    let field = if side == Side::Selling {
        "selling_price_list"
    } else {
        "buying_price_list"
    };
    let currency = text(doc, "currency").to_string();
    if has_field(ctx, doctype, field) {
        if let Some(price_list) = set(doc, field).map(str::to_string) {
            let previous = text(doc, "price_list_currency").to_string();
            let list_currency = record(ctx, "Price List", &price_list)?
                .map(|r| text(&r, "currency").to_string())
                .unwrap_or_default();
            put(doc, "price_list_currency", list_currency.as_str());
            if list_currency == company_currency {
                put(doc, "plc_conversion_rate", 1.0);
            } else if list_currency != currency
                && (float(doc, "plc_conversion_rate") == 0.0
                    || (!previous.is_empty() && previous != list_currency))
            {
                let rate = get_exchange_rate(ctx, &list_currency, company_currency, transaction_date, side)?;
                put(doc, "plc_conversion_rate", rate);
            }
        }
    }
    if currency.is_empty() {
        let list_currency = doc.get("price_list_currency").cloned().unwrap_or(Value::Null);
        let rate = doc.get("plc_conversion_rate").cloned().unwrap_or(Value::Null);
        put(doc, "currency", list_currency);
        put(doc, "conversion_rate", rate);
    } else if currency == company_currency {
        put(doc, "conversion_rate", 1.0);
    } else if float(doc, "conversion_rate") == 0.0 {
        let rate = get_exchange_rate(ctx, &currency, company_currency, transaction_date, side)?;
        put(doc, "conversion_rate", rate);
    }
    if text(doc, "price_list_currency") == text(doc, "currency") {
        let rate = doc.get("conversion_rate").cloned().unwrap_or(Value::Null);
        put(doc, "plc_conversion_rate", rate);
    }
    Ok(())
}

/// `is_negative_grand_total_allowed`: order boleh bertotal negatif bila rate negatif diizinkan di setting.
pub fn is_negative_grand_total_allowed(ctx: &mut Ctx<'_>, doctype: &str) -> Result<bool> {
    match doctype {
        "Sales Order" => setting_flag(ctx, "Selling Settings", "allow_negative_rates_for_items"),
        "Purchase Order" => setting_flag(ctx, "Buying Settings", "allow_negative_rates_for_items"),
        _ => Ok(false),
    }
}

/// `validate_value("base_grand_total", ">=", 0)` untuk dokumen bukan retur.
pub fn validate_grand_total_not_negative(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<()> {
    if flag(doc, "is_return") || is_negative_grand_total_allowed(ctx, doctype)? {
        return Ok(());
    }
    if float(doc, "base_grand_total") < 0.0 {
        return throw(format!(
            "{} cannot be less than 0",
            label(ctx, doctype, "base_grand_total")
        ));
    }
    Ok(())
}

/// `init_internal_values`: `billed_amt` dan `delivered_qty` baris draft dikosongkan.
pub fn init_internal_values(doc: &mut Value) {
    if int(doc, "docstatus") != 0 {
        return;
    }
    if let Some(items) = crate::value::rows_mut(doc, "items") {
        for item in items.iter_mut() {
            for field in ["billed_amt", "delivered_qty"] {
                if item.get(field).is_some() {
                    put(item, field, 0);
                }
            }
        }
    }
}

/// `set_default_letter_head`: kop surat bawaan company.
pub fn set_default_letter_head(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value) -> Result<()> {
    if !has_field(ctx, doctype, "letter_head") || set(doc, "letter_head").is_some() {
        return Ok(());
    }
    if let Some(company) = record(ctx, "Company", text(doc, "company"))? {
        if let Some(head) = set(&company, "default_letter_head") {
            put(doc, "letter_head", head);
        }
    }
    Ok(())
}

/// Bagian `AccountsController.validate` yang sudah diport, dalam urutan Python, untuk dokumen yang pajak dan
/// totalnya sudah dihitung (`calculate_taxes_and_totals`, mis. [`crate::apply::calculate_value`]): qty nol, price
/// list, supplier ditahan, tahun buku, nilai internal, total negatif, jadwal pembayaran, pihak, dan Pricing Rule
/// tingkat transaksi.
pub fn validate(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value, company_currency: &str) -> Result<()> {
    validate_qty_is_not_zero(doctype, doc, false)?;
    validate_price_list(ctx, doctype, doc, false)?;
    ensure_supplier_is_not_blocked(ctx, doctype, doc)?;
    validate_date_with_fiscal_year(ctx, doctype, doc)?;
    init_internal_values(doc);
    if has_field(ctx, doctype, "taxes_and_charges") {
        validate_enabled_taxes_and_charges(ctx, doctype, doc)?;
        validate_tax_account_company(ctx, doc)?;
    }
    if has_field(ctx, doctype, "currency") {
        validate_grand_total_not_negative(ctx, doctype, doc)?;
    }
    crate::payment_schedule::validate_all_documents_schedule(ctx, doctype, doc)?;
    crate::party::validate_party(ctx, doctype, doc, company_currency)?;
    set_default_letter_head(ctx, doctype, doc)?;
    crate::returns::validate_return(ctx, doctype, doc)?;
    crate::pricing_transaction::validate_transaction_rules(ctx, doctype, company_currency, doc)
}

fn dec(row: &Value, key: &str) -> Decimal {
    row.get(key).map_or(Decimal::ZERO, flt)
}

/// `update_invoice_status` (job harian): Sales/Purchase Invoice yang belum lunas dan punya termin lewat jatuh
/// tempo menjadi `Overdue` (atau `Overdue and Discounted`). POS Sales Invoice memakai `due_date`.
pub fn update_invoice_status(ctx: &mut Ctx<'_>) -> Result<()> {
    let today = ctx.now().date();
    for doctype in ["Sales Invoice", "Purchase Invoice"] {
        if !ctx.registry.has(doctype) {
            continue;
        }
        let mut query = ListQuery::filtered(vec![
            Filter::eq("docstatus", 1),
            Filter::new("outstanding_amount", ">", 0),
        ])
        .fields(&["*"]);
        query.or_filters = vec![
            Filter::new("status", "like", "Unpaid%"),
            Filter::new("status", "like", "Partly Paid%"),
        ];
        for invoice in get_all(ctx, doctype, &query)? {
            let invoice = Value::Object(invoice);
            let name = text(&invoice, "name").to_string();
            let status = text(&invoice, "status");
            // `LIKE` PostgreSQL di Frappe tidak peka huruf besar-kecil
            let lower = status.to_ascii_lowercase();
            if !(lower.starts_with("unpaid") || lower.starts_with("partly paid")) {
                continue;
            }
            let party_currency = set(&invoice, "party_account_currency");
            let currency = set(&invoice, "currency");
            let base = party_currency.is_some() && currency.is_some() && party_currency != currency;
            let rounded = int(&invoice, "disable_rounded_total") != 1;
            let total = match (base, rounded) {
                (true, true) => dec(&invoice, "base_rounded_total"),
                (true, false) => dec(&invoice, "base_grand_total"),
                (false, true) => dec(&invoice, "rounded_total"),
                (false, false) => dec(&invoice, "grand_total"),
            };
            let payable = crate::payment_schedule::overdue_amounts(ctx, &name, today, base)?;
            let overdue = payable.is_some_and(|p| total - dec(&invoice, "outstanding_amount") < p);
            let pos_overdue = doctype == "Sales Invoice"
                && int(&invoice, "is_pos") == 1
                && date(&invoice, "due_date").is_some_and(|d| d < today);
            if !(overdue || pos_overdue) {
                continue;
            }
            let new_status = if lower.ends_with("discounted") {
                "Overdue and Discounted"
            } else {
                "Overdue"
            };
            store::set_value(ctx.store, doctype, &name, &[("status", Value::from(new_status))])?;
        }
    }
    Ok(())
}
