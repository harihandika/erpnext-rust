//! Pratinjau GL, Payment Ledger, dan Stock Ledger (`erpnext/controllers/ledger_preview.py`, TRX-04-016): posting
//! dijalankan sebagai uji coba, hasilnya dibaca dan diformat untuk tabel, lalu seluruh transaksi dibatalkan.
//!
//! Posting dan kolom laporan milik crate modul: `post` menjalankan `make_gl_entries` atau `update_stock_ledger`
//! dokumen (dengan `docstatus` 1), `columns` adalah kolom laporan General Ledger, Payment Ledger, atau Stock
//! Ledger. Endpoint `show_*_ledger_preview` didaftarkan crate modul yang punya posting-nya. Karena dibatalkan
//! lewat [`Ctx::rollback_only`], panggil fungsi ini hanya pada permintaan pratinjau.
//!
//! Belum: field GL yang disamarkan (`get_masked_fields`), Frappe Rust belum punya masking.

use frappe_core::meta::serde_json::{Value, json};
use frappe_core::query::{Filter, ListQuery, get_all};
use frappe_core::{Ctx, Result};

use crate::value::{flag, float, text, truthy};

/// DocType yang selalu punya pratinjau Stock Ledger; lainnya hanya bila `update_stock`.
const STOCK_LEDGER_PREVIEW_DOCTYPES: [&str; 4] = [
    "Delivery Note",
    "Purchase Receipt",
    "Stock Entry",
    "Subcontracting Receipt",
];

const GL_FIELDS: [&str; 10] = [
    "posting_date",
    "account",
    "debit",
    "credit",
    "against",
    "party_type",
    "party",
    "cost_center",
    "against_voucher_type",
    "against_voucher",
];

const PL_FIELDS: [&str; 7] = [
    "posting_date",
    "account",
    "party_type",
    "party",
    "against_voucher_type",
    "against_voucher_no",
    "amount",
];

const SL_FIELDS: [&str; 9] = [
    "item_code",
    "stock_uom",
    "actual_qty",
    "qty_after_transaction",
    "warehouse",
    "incoming_rate",
    "valuation_rate",
    "stock_value",
    "stock_value_difference",
];

const SL_COLUMNS: [&str; 10] = [
    "item_code",
    "stock_uom",
    "in_qty",
    "out_qty",
    "qty_after_transaction",
    "warehouse",
    "incoming_rate",
    "in_out_rate",
    "stock_value",
    "stock_value_difference",
];

/// Field angka: dibaca sebagai float (store bisa mengembalikannya sebagai teks).
const NUMERIC_FIELDS: [&str; 11] = [
    "debit",
    "credit",
    "amount",
    "in_qty",
    "out_qty",
    "qty_after_transaction",
    "incoming_rate",
    "in_out_rate",
    "valuation_rate",
    "stock_value",
    "stock_value_difference",
];

/// Tabel pratinjau.
#[derive(Debug, Clone, Default)]
pub struct Preview {
    /// `{name, editable, width, fieldtype, options?}`.
    pub columns: Vec<Value>,
    /// Satu baris per entri, sejajar dengan `columns`.
    pub data: Vec<Vec<Value>>,
}

/// Voucher yang dipratinjau.
#[derive(Debug, Clone, Copy)]
pub struct Voucher<'a> {
    /// `voucher_type`.
    pub doctype: &'a str,
    /// `voucher_no`.
    pub name: &'a str,
    /// Mata uang company filter.
    pub company_currency: &'a str,
}

/// `get_columns`: kolom laporan yang ada di `fields`.
fn columns(report: &[Value], fields: &[&str], currency: &str) -> Vec<Value> {
    report
        .iter()
        .filter(|c| !flag(c, "hidden") && fields.contains(&text(c, "fieldname")))
        .map(|c| {
            let fieldtype = c.get("fieldtype").cloned().unwrap_or(Value::Null);
            let mut column =
                json!({"name": c.get("label"), "editable": false, "width": 110, "fieldtype": fieldtype});
            if fieldtype == "Currency" {
                column["options"] = Value::from(currency);
            }
            column
        })
        .collect()
}

/// `get_data`: nilai kosong (termasuk 0) menjadi teks kosong.
fn data(fields: &[&str], rows: &[Value]) -> Vec<Vec<Value>> {
    rows.iter()
        .map(|row| fields.iter().map(|field| cell(row, field)).collect())
        .collect()
}

fn cell(row: &Value, field: &str) -> Value {
    let value = row.get(field);
    if NUMERIC_FIELDS.contains(&field) {
        let number = float(row, field);
        if number != 0.0 {
            return Value::from(number);
        }
    } else if let Some(value) = value.filter(|v| truthy(Some(v))) {
        return value.clone();
    }
    Value::from("")
}

/// Posting uji coba lalu membaca entri `table` voucher.
fn dry_run(
    ctx: &mut Ctx<'_>,
    voucher: Voucher<'_>,
    table: &str,
    fields: &[&str],
    order_by: Option<&str>,
    post: impl FnOnce(&mut Ctx<'_>) -> Result<()>,
) -> Result<Vec<Value>> {
    ctx.transaction(|ctx| {
        ctx.rollback_only();
        post(ctx)?;
        let mut query = ListQuery::filtered(vec![
            Filter::eq("voucher_type", voucher.doctype),
            Filter::eq("voucher_no", voucher.name),
        ])
        .fields(fields);
        query.order_by = order_by.map(str::to_string);
        Ok(get_all(ctx, table, &query)?
            .into_iter()
            .map(Value::Object)
            .collect())
    })
}

/// `get_accounting_ledger_preview`.
pub fn accounting_ledger_preview(
    ctx: &mut Ctx<'_>,
    voucher: Voucher<'_>,
    report_columns: &[Value],
    post: impl FnOnce(&mut Ctx<'_>) -> Result<()>,
) -> Result<Preview> {
    let entries = dry_run(ctx, voucher, "GL Entry", &GL_FIELDS, None, post)?;
    Ok(Preview {
        columns: columns(report_columns, &GL_FIELDS, voucher.company_currency),
        data: data(&GL_FIELDS, &entries),
    })
}

/// `get_payment_ledger_preview`: Payment Ledger Entry ditulis dari GL map, jadi `post` sama dengan GL.
pub fn payment_ledger_preview(
    ctx: &mut Ctx<'_>,
    voucher: Voucher<'_>,
    report_columns: &[Value],
    post: impl FnOnce(&mut Ctx<'_>) -> Result<()>,
) -> Result<Preview> {
    let entries = dry_run(
        ctx,
        voucher,
        "Payment Ledger Entry",
        &PL_FIELDS,
        Some("creation"),
        post,
    )?;
    Ok(Preview {
        columns: columns(report_columns, &PL_FIELDS, voucher.company_currency),
        data: data(&PL_FIELDS, &entries),
    })
}

/// `get_sl_entries_for_preview`: qty masuk/keluar dan rate keluar.
fn split_quantities(entry: &mut Value) {
    let actual = float(entry, "actual_qty");
    let difference = float(entry, "stock_value_difference");
    if actual > 0.0 {
        entry["in_qty"] = entry["actual_qty"].clone();
        entry["out_qty"] = Value::from(0);
    } else {
        entry["out_qty"] = Value::from(actual.abs());
        entry["in_qty"] = Value::from(0);
    }
    if actual < 0.0 {
        entry["in_out_rate"] = Value::from(difference / actual);
    }
}

/// `get_stock_ledger_preview`: kosong untuk dokumen yang tidak menggerakkan stok.
pub fn stock_ledger_preview(
    ctx: &mut Ctx<'_>,
    voucher: Voucher<'_>,
    update_stock: bool,
    report_columns: &[Value],
    post: impl FnOnce(&mut Ctx<'_>) -> Result<()>,
) -> Result<Preview> {
    if !(update_stock || STOCK_LEDGER_PREVIEW_DOCTYPES.contains(&voucher.doctype)) {
        return Ok(Preview::default());
    }
    let mut entries = dry_run(ctx, voucher, "Stock Ledger Entry", &SL_FIELDS, None, post)?;
    entries.iter_mut().for_each(split_quantities);
    Ok(Preview {
        columns: columns(report_columns, &SL_COLUMNS, voucher.company_currency),
        data: data(&SL_COLUMNS, &entries),
    })
}
