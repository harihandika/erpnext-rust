//! Bantuan bersama dokumen akuntansi.

use erp_accounts_core::GlEntry;
use erp_accounts_core::controllers::get_fiscal_year;
use frappe_core::float::rounded;
use frappe_core::meta::chrono::NaiveDate;
use frappe_core::meta::rust_decimal::Decimal;
use frappe_core::meta::rust_decimal::prelude::{FromPrimitive, ToPrimitive};
use frappe_core::meta::serde_json::{self, Number, Value};
use frappe_core::num::{Rounding, cint};
use frappe_core::store::{self, Row};
use frappe_core::{Controller, Ctx, Error, Perm, Result, permissions};

/// Field item yang dibaca dan ditulis mesin perhitungan.
macro_rules! item_fields {
    ($apply:ident) => {
        $apply!(
            qty,
            conversion_factor,
            price_list_rate,
            discount_percentage,
            discount_amount,
            margin_rate_or_amount,
            rate_with_margin,
            rate,
            amount,
            net_rate,
            net_amount,
            base_price_list_rate,
            base_rate_with_margin,
            base_rate,
            base_net_rate,
            base_amount,
            base_net_amount,
            distributed_discount_amount,
            total_weight
        )
    };
}

/// Field total dokumen yang ditulis mesin perhitungan.
macro_rules! total_fields {
    ($apply:ident) => {
        $apply!(
            total_qty,
            total,
            base_total,
            net_total,
            base_net_total,
            total_taxes_and_charges,
            base_total_taxes_and_charges,
            grand_total,
            base_grand_total,
            rounded_total,
            base_rounded_total,
            rounding_adjustment,
            base_rounding_adjustment,
            total_net_weight,
            discount_amount,
            base_discount_amount,
            outstanding_amount
        )
    };
}

pub(crate) fn set(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

pub(crate) fn s(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

pub(crate) fn throw<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::validation(message))
}

pub(crate) fn text<'r>(row: &'r Row, key: &str) -> &'r str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn flag(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(|v| cint(v, 0) != 0)
}

pub(crate) fn float(value: Decimal) -> f64 {
    value.to_f64().unwrap_or(0.0)
}

pub(crate) fn decimal(value: f64) -> Decimal {
    Decimal::from_f64(value).map_or(Decimal::ZERO, |d| d.round_dp(9).normalize())
}

pub(crate) fn json(value: f64) -> Value {
    Number::from_f64(value).map_or(Value::from(0), Value::Number)
}

pub(crate) fn row_of(ctx: &mut Ctx<'_>, doctype: &str, name: &str) -> Result<Row> {
    Ok(store::get(ctx.store, doctype, name)?.unwrap_or_default())
}

/// Presisi mata uang dengan metode pembulatan sistem.
#[derive(Clone, Copy)]
pub(crate) struct Money {
    pub precision: u32,
    pub rounding: Rounding,
}

impl Money {
    pub(crate) fn of(ctx: &Ctx<'_>) -> Money {
        Money {
            precision: ctx
                .numbers
                .currency_precision
                .unwrap_or(ctx.numbers.number_format_precision),
            rounding: ctx.numbers.rounding,
        }
    }

    pub(crate) fn flt(self, value: f64) -> f64 {
        rounded(value, self.precision, self.rounding)
    }
}

/// Voucher yang diposting ke GL.
pub(crate) struct Voucher<'a> {
    pub doctype: &'a str,
    pub name: &'a str,
    pub company: &'a str,
    pub posting_date: NaiveDate,
    pub remarks: &'a str,
    pub is_opening: &'a str,
}

/// Satu baris GL: nilai positif = debit, negatif = kredit.
pub(crate) struct Side<'a> {
    pub account: &'a str,
    pub against: &'a str,
    pub account_currency: &'a str,
    /// Nilai dalam mata uang company.
    pub base: f64,
    /// Nilai dalam mata uang akun.
    pub in_account: f64,
    /// Nilai dalam mata uang transaksi.
    pub in_transaction: f64,
}

impl Voucher<'_> {
    pub(crate) fn entry(
        &self,
        ctx: &mut Ctx<'_>,
        side: &Side<'_>,
        transaction: (&str, f64),
    ) -> Result<GlEntry> {
        let fiscal_year = get_fiscal_year(ctx, self.posting_date, Some(self.company))?.0;
        let split = |v: f64| {
            if v >= 0.0 {
                (decimal(v), Decimal::ZERO)
            } else {
                (Decimal::ZERO, decimal(-v))
            }
        };
        let (debit, credit) = split(side.base);
        let (debit_account, credit_account) = split(side.in_account);
        let (debit_transaction, credit_transaction) = split(side.in_transaction);
        Ok(GlEntry {
            company: Some(self.company.into()),
            posting_date: Some(self.posting_date),
            fiscal_year: Some(fiscal_year),
            voucher_type: Some(self.doctype.into()),
            voucher_no: Some(self.name.into()),
            account: Some(side.account.into()),
            against: Some(side.against.into()),
            account_currency: Some(side.account_currency.into()),
            remarks: Some(self.remarks.into()),
            is_opening: Some(self.is_opening.into()),
            debit,
            credit,
            debit_in_account_currency: debit_account,
            credit_in_account_currency: credit_account,
            transaction_currency: Some(transaction.0.into()),
            transaction_exchange_rate: decimal(transaction.1),
            debit_in_transaction_currency: debit_transaction,
            credit_in_transaction_currency: credit_transaction,
            ..GlEntry::default()
        })
    }
}

/// Kurs terbaru dari Currency Exchange pada atau sebelum `date`.
pub(crate) fn exchange_rate(
    ctx: &mut Ctx<'_>,
    from: &str,
    to: &str,
    date: Option<NaiveDate>,
) -> Result<Option<Decimal>> {
    if !ctx.registry.has("Currency Exchange") {
        return Ok(None);
    }
    let date = date
        .unwrap_or_else(|| ctx.now().date())
        .format("%Y-%m-%d")
        .to_string();
    let filters = [
        ("from_currency", Value::from(from)),
        ("to_currency", Value::from(to)),
    ];
    Ok(ctx
        .store
        .find("Currency Exchange", &filters)?
        .into_iter()
        .filter(|r| text(r, "date") <= date.as_str())
        .max_by(|a, b| text(a, "date").cmp(text(b, "date")))
        .and_then(|r| r.get("exchange_rate").map(frappe_core::num::flt)))
}

/// `frappe.has_permission(doctype, ptype, doc=name, throw=True)`; tanpa `name` di tingkat DocType. Dipakai
/// endpoint yang membaca atau menulis lewat store langsung.
pub(crate) fn require(ctx: &mut Ctx<'_>, doctype: &str, ptype: Perm, name: &str) -> Result<()> {
    if ctx.flags.ignore_permissions {
        return Ok(());
    }
    if name.is_empty() {
        return permissions::check(ctx, doctype, ptype, None);
    }
    let row = row_of(ctx, doctype, name)?;
    permissions::check(ctx, doctype, ptype, Some(&row))
}

/// Seperti [`require`] tetapi mengembalikan `false` bila tidak boleh (penyaringan daftar).
pub(crate) fn permitted(ctx: &mut Ctx<'_>, doctype: &str, ptype: Perm, name: &str) -> Result<bool> {
    match require(ctx, doctype, ptype, name) {
        Ok(()) => Ok(true),
        Err(Error::PermissionDenied(_)) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Argumen dokumen atau dict: objek JSON atau teks JSON.
pub(crate) fn object_arg(args: &Row, key: &str) -> Result<Row> {
    Ok(match args.get(key) {
        Some(Value::Object(map)) => map.clone().into_iter().collect(),
        Some(Value::String(s)) if !s.is_empty() => frappe_core::meta::serde_json::from_str(s)?,
        _ => Row::new(),
    })
}

/// Dokumen yang dikirim ke metode dokumen (`docs` seperti `run_doc_method`, atau `doc`).
pub(crate) fn doc_arg(args: &Row) -> Result<Row> {
    let docs = object_arg(args, "docs")?;
    if docs.is_empty() {
        object_arg(args, "doc")
    } else {
        Ok(docs)
    }
}

/// Jalankan logika transaksi bersama (`erp_transactions`, berbasis JSON) pada dokumen bertipe. Nilai NULL yang
/// ditinggalkan logika itu dibuang, sama seperti saat dokumen dibaca dari database.
pub(crate) fn through_json<T: Controller, R>(
    doc: &mut T,
    f: impl FnOnce(&mut Value) -> Result<R>,
) -> Result<R> {
    let mut value = serde_json::to_value(&*doc)?;
    let out = f(&mut value)?;
    if let Some(map) = value.as_object_mut() {
        map.retain(|_, v| !v.is_null());
        for children in map.values_mut().filter_map(Value::as_array_mut) {
            for child in children.iter_mut().filter_map(Value::as_object_mut) {
                child.retain(|_, v| !v.is_null());
            }
        }
    }
    *doc = serde_json::from_value(value)?;
    Ok(out)
}

/// `price_list_rate` nol pada dokumen bertipe berarti belum diisi (di Python masih `None`), supaya
/// `get_item_details` mengisinya dari Item Price.
pub(crate) fn clear_unset_prices(doc: &mut Value) {
    let Some(items) = doc.get_mut("items").and_then(Value::as_array_mut) else {
        return;
    };
    for item in items.iter_mut().filter_map(Value::as_object_mut) {
        let zero = item
            .get("price_list_rate")
            .is_some_and(|v| frappe_core::num::flt(v).is_zero());
        if zero {
            item.insert("price_list_rate".into(), Value::Null);
        }
    }
}

/// `set_total_advance_paid`: uang muka order = jumlah alokasi Payment Entry dan baris Journal Entry tersubmit
/// yang merujuknya (pengganti Advance Payment Ledger yang belum ada).
pub(crate) fn set_advance_paid(ctx: &mut Ctx<'_>, order_doctype: &str, order: &str) -> Result<()> {
    let je_amount = if order_doctype == "Sales Order" {
        "credit_in_account_currency"
    } else {
        "debit_in_account_currency"
    };
    let mut total = 0.0;
    for (child, parent_doctype, amount) in [
        ("Payment Entry Reference", "Payment Entry", "allocated_amount"),
        ("Journal Entry Account", "Journal Entry", je_amount),
    ] {
        if !ctx.registry.has(child) {
            continue;
        }
        let (type_field, name_field) = if child == "Payment Entry Reference" {
            ("reference_doctype", "reference_name")
        } else {
            ("reference_type", "reference_name")
        };
        let filters = [
            (type_field, Value::from(order_doctype)),
            (name_field, Value::from(order)),
        ];
        for row in ctx.store.find(child, &filters)? {
            let submitted = store::get(ctx.store, parent_doctype, text(&row, "parent"))?
                .is_some_and(|p| p.get("docstatus").map_or(0, |v| cint(v, 0)) == 1);
            if submitted {
                total += row.get(amount).map_or(0.0, |v| float(frappe_core::num::flt(v)));
            }
        }
    }
    let total = json(Money::of(ctx).flt(total));
    store::set_value(ctx.store, order_doctype, order, &[("advance_paid", total)])
}
