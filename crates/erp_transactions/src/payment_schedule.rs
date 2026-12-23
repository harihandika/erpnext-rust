//! Jadwal pembayaran dan termin (port `erpnext/accounts/services/payment_schedule.py` dan
//! `validate_due_date`/`get_due_date_from_template` dari `erpnext/accounts/party.py`).
//!
//! Dokumen dalam bentuk JSON ([`crate::value`]); baris `payment_schedule` mengikuti field DocType Payment Schedule.
//! Angka memakai `f64` dengan pembulatan Python (ADR-004).
//!
//! Belum: `validate_advance_entries` (uang muka belum didukung invoice Rust), `frappe.flags.in_import`.

use frappe_core::dates::{add_days, add_months, formatdate, get_last_day};
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::serde_json::{Map, Value};
use frappe_core::query::{Filter, ListQuery, get_all};
use frappe_core::{Ctx, Error, Result};

use crate::party::{get_party, party_account_currency};
use crate::value::{
    append, date, date_value, flag, float, int, precision, put, record, round, rows, rows_mut, set, setting,
    setting_int, text, throw, to_float,
};

const SCHEDULE: &str = "Payment Schedule";

/// Tanggal berdasarkan aturan termin (`Day(s) after invoice date`, `Day(s) after the end of the invoice month`,
/// `Month(s) after the end of the invoice month`).
fn date_by_rule(rule: &str, date: NaiveDate, days: i64, months: i64) -> Option<NaiveDate> {
    match rule {
        "Day(s) after invoice date" => Some(add_days(date, days)),
        "Day(s) after the end of the invoice month" => Some(add_days(get_last_day(date), days)),
        "Month(s) after the end of the invoice month" => Some(get_last_day(add_months(date, months))),
        _ => None,
    }
}

/// `get_due_date(term, posting_date)`: jatuh tempo satu termin.
pub fn get_due_date(term: &Value, date: NaiveDate) -> Option<NaiveDate> {
    date_by_rule(
        text(term, "due_date_based_on"),
        date,
        int(term, "credit_days"),
        int(term, "credit_months"),
    )
}

/// `get_discount_date(term, posting_date)`: batas diskon satu termin.
pub fn get_discount_date(term: &Value, date: NaiveDate) -> Option<NaiveDate> {
    let validity = int(term, "discount_validity");
    date_by_rule(text(term, "discount_validity_based_on"), date, validity, validity)
}

const TERM_FIELDS: &[&str] = &[
    "description",
    "invoice_portion",
    "discount_type",
    "discount",
    "mode_of_payment",
    "due_date_based_on",
    "credit_days",
    "credit_months",
    "discount_validity_based_on",
    "discount_validity",
];

/// `get_payment_term_details(term, posting_date, grand_total, base_grand_total, bill_date)`: satu baris jadwal
/// dari baris template (`Payment Terms Template Detail`) atau `Payment Term`. `today` dipakai seperti
/// `getdate(None)` Python bila aturan jatuh tempo kosong.
pub fn get_payment_term_details(
    term: &Value,
    posting_date: Option<NaiveDate>,
    grand_total: f64,
    base_grand_total: f64,
    bill_date: Option<NaiveDate>,
    today: NaiveDate,
) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(name) = term.get("payment_term").filter(|v| !v.is_null()) {
        out.insert("payment_term".into(), name.clone());
    }
    for field in TERM_FIELDS {
        if let Some(v) = term.get(*field).filter(|v| !v.is_null()) {
            // kolom Float/Percent dari PostgreSQL datang sebagai teks desimal; Python memegang float
            let v = if matches!(*field, "invoice_portion" | "discount") {
                Value::from(to_float(v))
            } else {
                v.clone()
            };
            out.insert((*field).to_string(), v);
        }
    }
    let portion = float(term, "invoice_portion");
    let amount = portion * grand_total / 100.0;
    let base_amount = portion * base_grand_total / 100.0;
    out.insert("payment_amount".into(), Value::from(amount));
    out.insert("base_payment_amount".into(), Value::from(base_amount));
    out.insert("outstanding".into(), Value::from(amount));
    out.insert("base_outstanding".into(), Value::from(base_amount));
    if let Some(date) = bill_date.or(posting_date) {
        let mut due = get_due_date(term, date);
        let discount = (float(term, "discount") != 0.0)
            .then(|| get_discount_date(term, date))
            .flatten();
        // `getdate(None)` Python = hari ini
        if due.unwrap_or(today) < date {
            due = Some(date);
        }
        out.insert("due_date".into(), date_value(due));
        out.insert("discount_date".into(), date_value(discount));
    }
    out
}

fn template_terms(ctx: &mut Ctx<'_>, template: &str) -> Result<Vec<Value>> {
    if record(ctx, "Payment Terms Template", template)?.is_none() {
        return Err(Error::not_found("Payment Terms Template", template));
    }
    let mut terms: Vec<Value> = ctx
        .store
        .find(
            "Payment Terms Template Detail",
            &[
                ("parenttype", Value::from("Payment Terms Template")),
                ("parent", Value::from(template)),
            ],
        )?
        .into_iter()
        .map(Value::Object)
        .collect();
    terms.sort_by_key(|t| int(t, "idx"));
    Ok(terms)
}

/// `get_payment_terms(template, posting_date, grand_total, base_grand_total, bill_date)`: jadwal dari template.
pub fn get_payment_terms(
    ctx: &mut Ctx<'_>,
    template: &str,
    posting_date: Option<NaiveDate>,
    grand_total: f64,
    base_grand_total: f64,
    bill_date: Option<NaiveDate>,
) -> Result<Vec<Map<String, Value>>> {
    if template.is_empty() {
        return Ok(Vec::new());
    }
    let today = ctx.now().date();
    Ok(template_terms(ctx, template)?
        .iter()
        .map(|t| get_payment_term_details(t, posting_date, grand_total, base_grand_total, bill_date, today))
        .collect())
}

/// `get_due_date_from_template`: jatuh tempo terjauh dari semua termin template.
pub fn get_due_date_from_template(
    ctx: &mut Ctx<'_>,
    template: &str,
    posting_date: NaiveDate,
    bill_date: Option<NaiveDate>,
) -> Result<NaiveDate> {
    let mut due = bill_date.unwrap_or(posting_date);
    for term in template_terms(ctx, template)? {
        let days = int(&term, "credit_days");
        let next = match text(&term, "due_date_based_on") {
            "Day(s) after invoice date" => add_days(due, days),
            "Day(s) after the end of the invoice month" => add_days(get_last_day(due), days),
            _ => get_last_day(add_months(due, int(&term, "credit_months"))),
        };
        due = due.max(next);
    }
    Ok(due)
}

fn company_currency(ctx: &mut Ctx<'_>, doc: &Value) -> Result<String> {
    Ok(record(ctx, "Company", text(doc, "company"))?
        .map(|c| text(&c, "default_currency").to_string())
        .unwrap_or_default())
}

/// `party_account_currency` dokumen, atau dari akun pihaknya.
fn doc_party_account_currency(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<Option<String>> {
    if let Some(currency) = set(doc, "party_account_currency") {
        return Ok(Some(currency.to_string()));
    }
    let Some((party_type, party)) = get_party(ctx, doctype, doc).filter(|(_, p)| !p.is_empty()) else {
        return Ok(None);
    };
    let party = party.to_string();
    party_account_currency(ctx, party_type, &party, text(doc, "company"))
}

/// Total yang harus dibayar menurut jadwal: grand/rounded total dikurangi write off (invoice) dan uang muka.
fn payable_totals(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    minus_write_off: bool,
) -> Result<(f64, f64)> {
    let party_currency = doc_party_account_currency(ctx, doctype, doc)?;
    let pick = |rounded: &str, grand: &str| {
        let value = float(doc, rounded);
        if value == 0.0 { float(doc, grand) } else { value }
    };
    let mut base_grand_total = pick("base_rounded_total", "base_grand_total");
    let mut grand_total = pick("rounded_total", "grand_total");
    if minus_write_off {
        base_grand_total -= float(doc, "base_write_off_amount");
        grand_total -= float(doc, "write_off_amount");
    }
    let advance = float(doc, "total_advance");
    if advance != 0.0 {
        let conversion = float(doc, "conversion_rate");
        if party_currency.as_deref() == Some(company_currency(ctx, doc)?.as_str()) {
            base_grand_total -= advance;
            grand_total = round(
                ctx,
                base_grand_total / conversion,
                precision(ctx, doctype, "grand_total"),
            );
        } else {
            grand_total -= advance;
            base_grand_total = round(
                ctx,
                grand_total * conversion,
                precision(ctx, doctype, "base_grand_total"),
            );
        }
    }
    Ok((grand_total, base_grand_total))
}

/// `(nama order, DocType order, field rujukan di baris)` untuk jadwal yang bisa diambil dari order.
fn order_details(doctype: &str, doc: &Value) -> Option<(String, &'static str, &'static str)> {
    let first = rows(doc, "items").first()?;
    let (order_doctype, field) = match doctype {
        "Sales Invoice" => ("Sales Order", "sales_order"),
        "Purchase Invoice" => ("Purchase Order", "purchase_order"),
        _ => ("Quotation", "prevdoc_docname"),
    };
    Some((text(first, field).to_string(), order_doctype, field))
}

fn linked_order_has_payment_terms(
    ctx: &mut Ctx<'_>,
    doc: &Value,
    order: Option<&(String, &'static str, &'static str)>,
) -> Result<bool> {
    let Some((name, order_doctype, field)) = order else {
        return Ok(false);
    };
    if name.is_empty() || !rows(doc, "items").iter().all(|i| text(i, field) == name) {
        return Ok(false);
    }
    if record(ctx, order_doctype, name)?.is_some_and(|o| set(&o, "payment_terms_template").is_some()) {
        return Ok(true);
    }
    Ok(ctx.registry.has(SCHEDULE)
        && !ctx
            .store
            .find(SCHEDULE, &[("parent", Value::from(name.as_str()))])?
            .is_empty())
}

/// `fetch_payment_terms_from_order`: jadwal invoice disalin dari order, nominal dihitung ulang dari total invoice.
fn fetch_payment_terms_from_order(
    ctx: &mut Ctx<'_>,
    doc: &mut Value,
    order: &(String, &'static str, &'static str),
    totals: (f64, f64),
    automatically_fetch: bool,
) -> Result<()> {
    let (name, order_doctype, _) = order;
    let order_doc =
        record(ctx, order_doctype, name)?.ok_or_else(|| Error::not_found(*order_doctype, name))?;
    let mut schedule: Vec<Value> = if ctx.registry.has(SCHEDULE) {
        ctx.store
            .find(
                SCHEDULE,
                &[
                    ("parenttype", Value::from(*order_doctype)),
                    ("parent", Value::from(name.as_str())),
                ],
            )?
            .into_iter()
            .map(Value::Object)
            .collect()
    } else {
        Vec::new()
    };
    schedule.sort_by_key(|s| int(s, "idx"));
    put(doc, "payment_schedule", Value::Array(Vec::new()));
    put(
        doc,
        "payment_terms_template",
        order_doc
            .get("payment_terms_template")
            .cloned()
            .unwrap_or(Value::Null),
    );
    let posting = date(doc, "bill_date")
        .or_else(|| date(doc, "posting_date"))
        .or_else(|| date(doc, "transaction_date"));
    let conversion = float(doc, "conversion_rate");
    let (grand_total, base_grand_total) = totals;
    let amount_precision = precision(ctx, SCHEDULE, "payment_amount");
    let base_precision = precision(ctx, SCHEDULE, "base_payment_amount");
    for s in &schedule {
        let mut row = Map::new();
        for field in [
            "payment_term",
            "due_date",
            "invoice_portion",
            "mode_of_payment",
            "description",
            "discount_type",
            "discount",
            "discount_date",
        ] {
            row.insert(field.into(), s.get(field).cloned().unwrap_or(Value::Null));
        }
        let portion = float(s, "invoice_portion");
        if automatically_fetch {
            if let (Some(rule), Some(posting)) = (set(s, "due_date_based_on"), posting) {
                row.insert("due_date".into(), date_value(get_due_date(s, posting)));
                row.insert("due_date_based_on".into(), Value::from(rule));
                row.insert("credit_days".into(), Value::from(int(s, "credit_days")));
                row.insert("credit_months".into(), Value::from(int(s, "credit_months")));
            }
            if let (Some(rule), true, Some(posting)) = (
                set(s, "discount_validity_based_on"),
                float(s, "discount") != 0.0,
                posting,
            ) {
                row.insert("discount_date".into(), date_value(get_discount_date(s, posting)));
                row.insert("discount_validity_based_on".into(), Value::from(rule));
                row.insert(
                    "discount_validity".into(),
                    Value::from(int(s, "discount_validity")),
                );
            }
            let amount = round(ctx, grand_total * portion / 100.0, amount_precision);
            row.insert("payment_amount".into(), Value::from(amount));
            row.insert(
                "base_payment_amount".into(),
                Value::from(round(ctx, base_grand_total * portion / 100.0, base_precision)),
            );
            row.insert("outstanding".into(), Value::from(amount));
            if text(s, "discount_type") == "Amount" && portion != 0.0 {
                let source_amount = float(s, "payment_amount");
                let discount = if source_amount != 0.0 {
                    round(
                        ctx,
                        float(s, "discount") * amount / source_amount,
                        amount_precision,
                    )
                } else {
                    0.0
                };
                row.insert("discount".into(), Value::from(discount));
            }
        } else {
            row.insert(
                "base_payment_amount".into(),
                Value::from(round(
                    ctx,
                    float(s, "base_payment_amount") * conversion,
                    base_precision,
                )),
            );
        }
        if portion == 0.0 {
            let amount = float(s, "payment_amount");
            row.insert("payment_amount".into(), Value::from(amount));
            row.insert(
                "base_payment_amount".into(),
                Value::from(round(ctx, amount * conversion, base_precision)),
            );
            row.insert("outstanding".into(), Value::from(amount));
        }
        let base = row.get("base_payment_amount").cloned().unwrap_or(Value::Null);
        row.insert("base_outstanding".into(), base);
        append(doc, "payment_schedule", row);
    }
    Ok(())
}

/// `set_term_outstanding`: sisa termin; `keep_settled` mempertahankan bagian yang sudah dibayar/didiskon
/// (perubahan setelah submit).
fn set_term_outstanding(ctx: &Ctx<'_>, term: &mut Value, conversion: f64, keep_settled: bool) {
    let (settled, base_settled) = if keep_settled {
        (
            float(term, "paid_amount") + float(term, "discounted_amount"),
            float(term, "base_paid_amount") + float(term, "discounted_amount") * conversion,
        )
    } else {
        (0.0, 0.0)
    };
    let outstanding = round(
        ctx,
        float(term, "payment_amount") - settled,
        precision(ctx, SCHEDULE, "outstanding"),
    );
    let base_outstanding = round(
        ctx,
        float(term, "base_payment_amount") - base_settled,
        precision(ctx, SCHEDULE, "base_outstanding"),
    );
    put(term, "outstanding", outstanding);
    put(term, "base_outstanding", base_outstanding);
}

/// `PaymentScheduleService.set_payment_schedule`: isi jadwal (dari order, template, atau satu baris penuh) lalu
/// hitung ulang nominal tiap baris dari total dokumen.
pub fn set_payment_schedule(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &mut Value,
    keep_settled: bool,
) -> Result<()> {
    if (doctype == "Sales Invoice" && flag(doc, "is_pos")) || text(doc, "is_opening") == "Yes" {
        put(doc, "payment_terms_template", "");
        return Ok(());
    }
    let posting = date(doc, "bill_date")
        .or_else(|| date(doc, "posting_date"))
        .or_else(|| date(doc, "transaction_date"));
    let due_date = date(doc, "due_date").or(posting);
    let tracked = matches!(doctype, "Sales Invoice" | "Purchase Invoice" | "Sales Order");
    let (order, automatically_fetch) = if tracked {
        (
            order_details(doctype, doc),
            setting_int(ctx, "Accounts Settings", "automatically_fetch_payment_terms")? != 0,
        )
    } else {
        (None, false)
    };
    let totals = payable_totals(ctx, doctype, doc, tracked && doctype != "Sales Order")?;
    let (grand_total, base_grand_total) = totals;

    if rows(doc, "payment_schedule").is_empty() {
        let template = text(doc, "payment_terms_template").to_string();
        if tracked && automatically_fetch && linked_order_has_payment_terms(ctx, doc, order.as_ref())? {
            if let Some(order) = &order {
                fetch_payment_terms_from_order(ctx, doc, order, totals, true)?;
            }
            if set(doc, "payment_terms_template").is_some() {
                put(doc, "ignore_default_payment_terms_template", 1);
            }
        } else if !template.is_empty() {
            for row in get_payment_terms(ctx, &template, posting, grand_total, base_grand_total, None)? {
                append(doc, "payment_schedule", row);
            }
        } else if doctype != "Purchase Receipt" {
            let mut row = Map::new();
            row.insert("due_date".into(), date_value(due_date));
            row.insert("invoice_portion".into(), Value::from(100));
            row.insert("payment_amount".into(), Value::from(grand_total));
            row.insert("base_payment_amount".into(), Value::from(base_grand_total));
            append(doc, "payment_schedule", row);
        }
    }

    let template = text(doc, "payment_terms_template").to_string();
    let allocate = !template.is_empty()
        && record(ctx, "Payment Terms Template", &template)?
            .is_some_and(|t| flag(&t, "allocate_payment_based_on_payment_terms"));
    if automatically_fetch && allocate && linked_order_has_payment_terms(ctx, doc, order.as_ref())? {
        if let Some(order) = &order {
            fetch_payment_terms_from_order(ctx, doc, order, totals, true)?;
        }
        put(doc, "ignore_default_payment_terms_template", 1);
        return Ok(());
    }
    let conversion = float(doc, "conversion_rate");
    let amount_precision = precision(ctx, SCHEDULE, "payment_amount");
    let base_precision = precision(ctx, SCHEDULE, "base_payment_amount");
    if let Some(schedule) = rows_mut(doc, "payment_schedule") {
        for d in schedule.iter_mut() {
            let portion = float(d, "invoice_portion");
            if portion != 0.0 {
                put(
                    d,
                    "payment_amount",
                    round(ctx, grand_total * portion / 100.0, amount_precision),
                );
                put(
                    d,
                    "base_payment_amount",
                    round(ctx, base_grand_total * portion / 100.0, base_precision),
                );
            } else {
                let base = round(ctx, float(d, "payment_amount") * conversion, base_precision);
                put(d, "base_payment_amount", base);
            }
            set_term_outstanding(ctx, d, conversion, keep_settled);
        }
    }
    Ok(())
}

/// `set_due_date`: jatuh tempo dokumen = jatuh tempo terjauh di jadwal.
pub fn set_due_date(doc: &mut Value) {
    if let Some(latest) = rows(doc, "payment_schedule")
        .iter()
        .filter_map(|d| date(d, "due_date"))
        .max()
    {
        put(doc, "due_date", date_value(Some(latest)));
    }
}

/// `validate_payment_schedule_dates`: tanggal diskon tidak melewati jatuh tempo, jatuh tempo order tidak sebelum
/// tanggal transaksi, dan tidak ada jatuh tempo ganda.
pub fn validate_payment_schedule_dates(doctype: &str, doc: &mut Value) -> Result<()> {
    if doctype == "Sales Invoice" && flag(doc, "is_pos") {
        return Ok(());
    }
    let transaction_date = date(doc, "transaction_date");
    let mut dates: Vec<Option<NaiveDate>> = Vec::new();
    let mut duplicates = Vec::new();
    if let Some(schedule) = rows_mut(doc, "payment_schedule") {
        for d in schedule.iter_mut() {
            if float(d, "discount") == 0.0 {
                put(d, "discount_date", Value::Null);
            }
            if let (Some(from), Some(to)) = (date(d, "discount_date"), date(d, "due_date")) {
                if to < from {
                    return Err(Error::validation_kind(
                        "InvalidDates",
                        "Due Date must be after Discount Date",
                    ));
                }
            }
            let due = date(d, "due_date");
            if matches!(doctype, "Sales Order" | "Quotation")
                && due.is_some()
                && transaction_date.is_some()
                && due < transaction_date
            {
                return throw(format!(
                    "Row {}: Due Date in the Payment Terms table cannot be before Posting Date",
                    int(d, "idx")
                ));
            } else if dates.contains(&due) {
                let shown = due.map(frappe_core::dates::iso).unwrap_or_else(|| "None".into());
                duplicates.push(format!("{shown} in row {}", int(d, "idx")));
            }
            dates.push(due);
        }
    }
    if !duplicates.is_empty() {
        return throw(format!(
            "Rows with duplicate due dates in other rows were found: <br>{}",
            duplicates.join("<br>")
        ));
    }
    Ok(())
}

/// `validate_payment_schedule_amount`: jumlah jadwal harus sama dengan total yang harus dibayar (selisih maks. 0.1).
pub fn validate_payment_schedule_amount(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<()> {
    if (doctype == "Sales Invoice" && flag(doc, "is_pos")) || text(doc, "is_opening") == "Yes" {
        return Ok(());
    }
    let schedule = rows(doc, "payment_schedule");
    if schedule.is_empty() {
        return Ok(());
    }
    let amount_precision = precision(ctx, SCHEDULE, "payment_amount");
    let base_precision = precision(ctx, SCHEDULE, "base_payment_amount");
    let mut total = 0.0;
    let mut base_total = 0.0;
    for d in schedule {
        total += round(ctx, float(d, "payment_amount"), amount_precision);
        base_total += round(ctx, float(d, "base_payment_amount"), base_precision);
    }
    let invoice = matches!(doctype, "Sales Invoice" | "Purchase Invoice");
    let (grand_total, base_grand_total) = payable_totals(ctx, doctype, doc, invoice)?;
    let p = precision(ctx, doctype, "grand_total");
    let bp = precision(ctx, doctype, "base_grand_total");
    if (round(ctx, total, p) - round(ctx, grand_total, p)).abs() > 0.1
        || (round(ctx, base_total, bp) - round(ctx, base_grand_total, bp)).abs() > 0.1
    {
        return throw("Total Payment Amount in Payment Schedule must be equal to Grand / Rounded Total");
    }
    Ok(())
}

/// `validate_due_date` (AccountsController dan `accounts/party.py`): jatuh tempo invoice tidak sebelum tanggal
/// posting/tagihan dan tidak melewati batas template, kecuali pengguna punya role `credit_controller`.
pub fn validate_due_date(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<()> {
    if flag(doc, "is_pos") || !matches!(doctype, "Sales Invoice" | "Purchase Invoice") {
        return Ok(());
    }
    let posting = if doctype == "Sales Invoice" {
        date(doc, "posting_date")
    } else {
        date(doc, "bill_date").or_else(|| date(doc, "posting_date"))
    };
    let bill_date = if doctype == "Purchase Invoice" {
        date(doc, "bill_date")
    } else {
        None
    };
    let (Some(posting), Some(due)) = (posting, date(doc, "due_date")) else {
        return Ok(());
    };
    if due < posting {
        let label = if doctype == "Purchase Invoice" {
            "Supplier Invoice Date"
        } else {
            "Posting Date"
        };
        return throw(format!("Due Date cannot be before {label}"));
    }
    let template = text(doc, "payment_terms_template").to_string();
    if template.is_empty() {
        return Ok(());
    }
    let default_due = get_due_date_from_template(ctx, &template, posting, bill_date)?;
    if due > default_due {
        let controller = setting(ctx, "Accounts Settings", "credit_controller")?;
        let role = controller.as_str().unwrap_or("").to_string();
        let user = ctx.user.clone();
        let allowed = !role.is_empty() && frappe_core::permissions::roles(ctx, &user)?.contains(&role);
        if !allowed {
            return throw(format!("Due Date cannot be after {}", formatdate(default_due)));
        }
    }
    Ok(())
}

/// `validate_all_documents_schedule`: dipanggil `AccountsController.validate` untuk invoice, Quotation, dan
/// order.
pub fn validate_all_documents_schedule(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value) -> Result<()> {
    match doctype {
        "Sales Invoice" | "Purchase Invoice" => {
            let no_schedule = flag(doc, "is_return")
                || (doctype == "Purchase Invoice" && flag(doc, "is_paid"))
                || (doctype == "Sales Invoice" && flag(doc, "is_pos"))
                || text(doc, "is_opening") == "Yes";
            if no_schedule {
                put(doc, "payment_terms_template", "");
                put(doc, "payment_schedule", Value::Array(Vec::new()));
            }
            if flag(doc, "is_return") {
                return Ok(());
            }
            validate_payment_schedule_dates(doctype, doc)?;
            set_due_date(doc);
            set_payment_schedule(ctx, doctype, doc, false)?;
            if !flag(doc, "ignore_default_payment_terms_template") {
                validate_payment_schedule_amount(ctx, doctype, doc)?;
                validate_due_date(ctx, doctype, doc)?;
            }
            Ok(())
        }
        "Quotation" | "Purchase Order" | "Sales Order" => {
            set_payment_schedule(ctx, doctype, doc, false)?;
            validate_payment_schedule_dates(doctype, doc)?;
            validate_payment_schedule_amount(ctx, doctype, doc)
        }
        _ => Ok(()),
    }
}

/// `SUM(payment_amount)` (atau `base_payment_amount`) termin invoice yang jatuh tempo sebelum `today`; `None`
/// bila tidak ada (SQL `NULL`). Untuk [`crate::accounts_controller::update_invoice_status`].
pub(crate) fn overdue_amounts(
    ctx: &mut Ctx<'_>,
    invoice: &str,
    today: NaiveDate,
    base: bool,
) -> Result<Option<Decimal>> {
    if !ctx.registry.has(SCHEDULE) {
        return Ok(None);
    }
    let field = if base {
        "base_payment_amount"
    } else {
        "payment_amount"
    };
    let query = ListQuery::filtered(vec![
        Filter::eq("parent", invoice),
        Filter::new("due_date", "<", frappe_core::dates::iso(today)),
    ])
    .fields(&[field]);
    let rows = get_all(ctx, SCHEDULE, &query)?;
    Ok((!rows.is_empty()).then(|| {
        rows.iter()
            .map(|r| r.get(field).map_or(Decimal::ZERO, frappe_core::num::flt))
            .sum()
    }))
}
