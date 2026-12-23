//! Pricing Rule tingkat transaksi (`apply_on = "Transaction"`): diskon dokumen dan barang gratis dari
//! `erpnext/accounts/doctype/pricing_rule/utils.py`, termasuk pemakaian kupon.
//!
//! Berbeda dari Python: peringatan (`msgprint`) dikembalikan ke pemanggil, dan nama Pricing Rule di dalamnya
//! tidak berupa tautan. Aturan ber-`condition` disaring seperti di [`crate::pricing_rule`].

use std::collections::{BTreeMap, BTreeSet};

use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Error, Result, store};

use crate::apply::calculate_value;
use crate::pricing_rule::{filter_by_condition, filter_for_qty_amount, other_conditions, product_discount};
use crate::value::{date, document, flag, float, int, put, record, round, rows, rows_mut, set, text, throw};

const RULE: &str = "Pricing Rule";
const COUPON: &str = "Coupon Code";

fn object() -> Value {
    Value::Object(Default::default())
}

/// Dokumen dengan `doctype` terisi, seperti `doc` Python saat dipakai sebagai argumen aturan.
fn with_doctype(doctype: &str, doc: &Value) -> Value {
    let mut out = doc.clone();
    put(&mut out, "doctype", doctype);
    out
}

/// Aturan tingkat transaksi aktif yang syarat pihak, grup, dan tanggalnya cocok dengan `doc`.
fn transaction_rules(ctx: &mut Ctx<'_>, doc: &Value) -> Result<Vec<Value>> {
    let filters = [
        ("apply_on", Value::from("Transaction")),
        ("disable", Value::from(0)),
    ];
    let found = ctx.store.find(RULE, &filters)?;
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let conditions = other_conditions(ctx, doc)?;
    Ok(found
        .into_iter()
        .map(Value::Object)
        .filter(|rule| conditions.matches(rule))
        .collect())
}

fn is_coupon_of_rule(ctx: &mut Ctx<'_>, doc: &Value, rule: &str) -> Result<bool> {
    let code = text(doc, "coupon_code").to_string();
    Ok(record(ctx, COUPON, &code)?.is_some_and(|c| text(&c, "pricing_rule") == rule))
}

/// Presisi field diskon dokumen (`doc.precision(field)`).
fn discount_precision(ctx: &Ctx<'_>, field: &str) -> u32 {
    if field == "additional_discount_percentage" {
        ctx.numbers.float_precision.filter(|p| *p > 0).unwrap_or(3)
    } else {
        ctx.numbers
            .currency_precision
            .unwrap_or(ctx.numbers.number_format_precision)
    }
}

/// `get_transaction_pricing_rules(doc)`: aturan transaksi yang tercatat di tabel `pricing_rules` dokumen ini atau
/// versi tersimpannya (baris tanpa item).
pub fn get_transaction_pricing_rules(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &Value,
    previous: Option<&Value>,
) -> Result<BTreeSet<String>> {
    let mut found: BTreeSet<String> = rows(doc, "pricing_rules")
        .iter()
        .chain(previous.map_or(&[][..], |p| rows(p, "pricing_rules")))
        .filter(|d| set(d, "item_code").is_none() && set(d, "child_docname").is_none())
        .filter_map(|d| set(d, "pricing_rule").map(str::to_string))
        .collect();
    let Some(previous) = previous else {
        return Ok(found);
    };
    let Some(code) = set(previous, "coupon_code") else {
        return Ok(found);
    };
    if !found.is_empty()
        || code == text(doc, "coupon_code")
        || flag(previous, "ignore_pricing_rule")
        || !ctx.registry.has(RULE)
    {
        return Ok(found);
    }

    // dokumen lama tidak mencatat aturan transaksi: periksa kupon tersimpan sebelum diskonnya dibuang
    let coupon_rule = record(ctx, COUPON, code)?
        .and_then(|c| set(&c, "pricing_rule").map(str::to_string))
        .unwrap_or_default();
    let previous = with_doctype(doctype, previous);
    let candidates: Vec<Value> = transaction_rules(ctx, &previous)?
        .into_iter()
        .filter(|r| {
            text(r, "name") == coupon_rule
                && text(r, "price_or_product_discount") == "Price"
                && flag(r, "coupon_code_based")
        })
        .collect();
    let candidates = filter_for_qty_amount(
        ctx,
        float(&previous, "total_qty"),
        float(&previous, "total"),
        candidates,
        None,
    )?;
    for rule in filter_by_condition(ctx, candidates, Some(&previous))? {
        let percentage = float(&rule, "discount_percentage");
        let (field, discount) = if percentage != 0.0 {
            ("additional_discount_percentage", percentage)
        } else {
            ("discount_amount", float(&rule, "discount_amount"))
        };
        if discount != 0.0
            && text(&previous, "apply_discount_on") == text(&rule, "apply_discount_on")
            && float(&previous, field) == round(ctx, discount, discount_precision(ctx, field))
        {
            found.insert(text(&rule, "name").to_string());
        }
    }
    Ok(found)
}

/// `is_transaction_discount_changed(doc)`: pengguna mengubah diskon dokumen pada penyimpanan ini.
pub fn is_transaction_discount_changed(doc: &Value, previous: Option<&Value>) -> bool {
    let Some(previous) = previous else {
        return false;
    };
    let percentage = float(doc, "additional_discount_percentage");
    percentage != float(previous, "additional_discount_percentage")
        || (percentage == 0.0 && float(doc, "discount_amount") != float(previous, "discount_amount"))
}

/// `remove_free_item(doc, matched_rules)`: buang barang gratis dari aturan transaksi yang tidak lagi cocok.
pub fn remove_free_item(ctx: &mut Ctx<'_>, doc: &mut Value, matched: &BTreeSet<String>) -> Result<()> {
    let applied: BTreeSet<String> = rows(doc, "items")
        .iter()
        .filter(|d| flag(d, "is_free_item"))
        .filter_map(|d| set(d, "pricing_rules").map(str::to_string))
        .collect();
    let mut stale = BTreeSet::new();
    for name in applied.difference(matched) {
        if record(ctx, RULE, name)?.is_some_and(|r| text(&r, "apply_on") == "Transaction") {
            stale.insert(name.clone());
        }
    }
    if stale.is_empty() {
        return Ok(());
    }
    if let Some(items) = rows_mut(doc, "items") {
        items.retain(|d| !(flag(d, "is_free_item") && stale.contains(text(d, "pricing_rules"))));
        for (index, item) in items.iter_mut().enumerate() {
            put(item, "idx", i64::try_from(index + 1).unwrap_or(i64::MAX));
        }
    }
    Ok(())
}

/// `apply_pricing_rule_for_free_items(doc, pricing_rule_args)`: perbarui baris barang gratis yang sudah ada dan
/// tambahkan yang belum ada. `is_new`: dokumen belum pernah disimpan.
pub fn apply_pricing_rule_for_free_items(
    ctx: &mut Ctx<'_>,
    doc: &mut Value,
    free_items: &[Value],
    is_new: bool,
) -> Result<()> {
    if free_items.is_empty() {
        return Ok(());
    }
    let key = |v: &Value| {
        (
            text(v, "item_code").to_string(),
            text(v, "pricing_rules").to_string(),
        )
    };
    // urutan pertama kali muncul, nilai terakhir menang (dict Python)
    let mut order: Vec<(String, String)> = Vec::new();
    let mut pending: BTreeMap<(String, String), Value> = BTreeMap::new();
    for free in free_items {
        if pending.insert(key(free), free.clone()).is_none() {
            order.push(key(free));
        }
    }
    if let Some(items) = rows_mut(doc, "items") {
        for item in items.iter_mut().filter(|d| flag(d, "is_free_item")) {
            let Some(free) = pending.remove(&key(item)) else {
                continue;
            };
            if let (Some(target), Some(free)) = (item.as_object_mut(), free.as_object()) {
                for (field, value) in free {
                    if field != "item_name" && field != "description" {
                        target.insert(field.clone(), value.clone());
                    }
                }
            }
        }
    }
    for entry in order {
        let Some(mut free) = pending.remove(&entry) else {
            continue;
        };
        let keep_qty = record(ctx, RULE, &entry.1)?.is_some_and(|r| flag(&r, "dont_enforce_free_item_qty"));
        if !is_new && keep_qty {
            continue;
        }
        if let Some(items) = rows_mut(doc, "items") {
            put(
                &mut free,
                "idx",
                i64::try_from(items.len() + 1).unwrap_or(i64::MAX),
            );
            items.push(free);
        }
    }
    Ok(())
}

/// `remove_transaction_discount(doc, pricing_rules)`. Mengembalikan peringatan bila ada diskon yang dibuang.
fn remove_transaction_discount(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    company_currency: &str,
    doc: &mut Value,
    rules: &BTreeSet<String>,
) -> Result<Option<String>> {
    if float(doc, "additional_discount_percentage") == 0.0 && float(doc, "discount_amount") == 0.0 {
        return Ok(None);
    }
    put(doc, "additional_discount_percentage", 0.0);
    put(doc, "discount_amount", 0.0);
    calculate_value(ctx, doctype, company_currency, doc)?;
    let names: Vec<&str> = rules.iter().map(String::as_str).collect();
    Ok(Some(format!(
        "Additional Discount has been removed as Pricing Rule {} is no longer applicable",
        names.join(", ")
    )))
}

/// `set_transaction_pricing_rules(doc, applied_rules)`.
fn set_transaction_pricing_rules(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &mut Value,
    applied: &[String],
) -> Result<()> {
    if ctx.doctype(doctype)?.field("pricing_rules").is_none() {
        return Ok(());
    }
    let Some(table) = rows_mut(doc, "pricing_rules") else {
        return Ok(());
    };
    table.retain(|d| set(d, "item_code").is_some() || set(d, "child_docname").is_some());
    let mut seen = BTreeSet::new();
    for rule in applied {
        if seen.insert(rule) {
            let mut row = object();
            put(&mut row, "pricing_rule", rule.as_str());
            put(&mut row, "rule_applied", 1);
            table.push(row);
        }
    }
    for (index, row) in table.iter_mut().enumerate() {
        put(row, "idx", i64::try_from(index + 1).unwrap_or(i64::MAX));
    }
    Ok(())
}

/// `apply_pricing_rule_on_transaction(doc)` untuk dokumen yang totalnya sudah dihitung. `previous`: dokumen
/// tersimpan sebelum perubahan (`get_doc_before_save`). Jadwal pembayaran dihitung ulang bila grand total berubah.
/// Mengembalikan peringatan.
pub fn apply_pricing_rule_on_transaction(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    company_currency: &str,
    doc: &mut Value,
    previous: Option<&Value>,
) -> Result<Vec<String>> {
    let mut messages = Vec::new();
    if !ctx.registry.has(RULE) {
        return Ok(messages);
    }
    let args = with_doctype(doctype, doc);
    let price_list = set(doc, "selling_price_list")
        .or_else(|| set(doc, "buying_price_list"))
        .unwrap_or("")
        .to_string();
    let rules: Vec<Value> = transaction_rules(ctx, &args)?
        .into_iter()
        .filter(|r| set(r, "for_price_list").is_none_or(|own| own == price_list))
        .collect();

    let grand_total = float(doc, "grand_total");
    let applied_before = get_transaction_pricing_rules(ctx, doctype, doc, previous)?;
    let has_rule_discount = !applied_before.is_empty() && !is_transaction_discount_changed(doc, previous);
    let rules = filter_for_qty_amount(ctx, float(doc, "total_qty"), float(doc, "total"), rules, None)?;
    let rules = filter_by_condition(ctx, rules, Some(&args))?;
    let matched: BTreeSet<String> = rules.iter().map(|r| text(r, "name").to_string()).collect();
    remove_free_item(ctx, doc, &matched)?;

    let is_new = previous.is_none() || flag(doc, "__islocal");
    let mut applied: Vec<String> = Vec::new();
    for rule in &rules {
        let name = text(rule, "name").to_string();
        match text(rule, "price_or_product_discount") {
            "Price" => {
                let coupon_based = flag(rule, "coupon_code_based");
                if coupon_based && !is_coupon_of_rule(ctx, doc, &name)? {
                    continue;
                }
                let mut coupon_applied = false;
                let mut fields_set: BTreeSet<&str> = BTreeSet::new();
                for (field, rule_field) in [
                    ("additional_discount_percentage", "discount_percentage"),
                    ("discount_amount", "discount_amount"),
                ] {
                    let value = float(rule, rule_field);
                    if value == 0.0 {
                        continue;
                    }
                    let lower = doc.get(field).is_some_and(|v| !v.is_null()) && float(doc, field) < value;
                    if flag(rule, "validate_applied_rule") && lower {
                        messages.push(format!(
                            "User has not applied rule on the invoice {}",
                            text(doc, "name")
                        ));
                        continue;
                    }
                    if let Some(on) = set(rule, "apply_discount_on") {
                        put(doc, "apply_discount_on", on);
                    }
                    put(doc, field, value);
                    fields_set.insert(field);
                    applied.push(name.clone());
                    if coupon_based {
                        coupon_applied = true;
                        break;
                    }
                }
                if has_rule_discount && !fields_set.is_empty() {
                    // diskon aturan sebelumnya yang tidak diisi aturan ini dikosongkan
                    for field in ["additional_discount_percentage", "discount_amount"] {
                        if !fields_set.contains(field) {
                            put(doc, field, 0.0);
                        }
                    }
                }
                calculate_value(ctx, doctype, company_currency, doc)?;
                if coupon_applied {
                    break;
                }
            }
            "Product" => {
                let mut details = object();
                put(&mut details, "parenttype", doctype);
                put(&mut details, "free_item_data", Value::Array(Vec::new()));
                let snapshot = with_doctype(doctype, doc);
                product_discount(ctx, rule, &mut details, None, Some(&snapshot))?;
                apply_pricing_rule_for_free_items(ctx, doc, rows(&details, "free_item_data"), is_new)?;
                messages.extend(crate::set_missing::set_missing_values(ctx, doctype, doc, false)?);
                calculate_value(ctx, doctype, company_currency, doc)?;
            }
            _ => {}
        }
    }

    if has_rule_discount && applied.is_empty() {
        messages.extend(remove_transaction_discount(
            ctx,
            doctype,
            company_currency,
            doc,
            &applied_before,
        )?);
    }
    set_transaction_pricing_rules(ctx, doctype, doc, &applied)?;
    if float(doc, "grand_total") != grand_total {
        // jadwal pembayaran divalidasi sebelum aturan diterapkan, jadi disusun ulang sesuai total baru
        crate::payment_schedule::validate_all_documents_schedule(ctx, doctype, doc)?;
    }
    Ok(messages)
}

/// Bagian `AccountsController.validate`: terapkan aturan transaksi kecuali `ignore_pricing_rule`. Peringatannya
/// tidak diteruskan karena `validate` tidak punya saluran `msgprint`.
pub(crate) fn validate_transaction_rules(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    company_currency: &str,
    doc: &mut Value,
) -> Result<()> {
    if doctype == "Material Request"
        || flag(doc, "ignore_pricing_rule")
        || rows(doc, "items").is_empty()
        || !ctx.registry.has(RULE)
    {
        return Ok(());
    }
    // tanpa aturan transaksi sama sekali dan tanpa catatan aturan lama, dokumen tidak perlu dibaca ulang
    let tracked = rows(doc, "pricing_rules")
        .iter()
        .any(|d| set(d, "item_code").is_none() && set(d, "child_docname").is_none());
    let kind = [("apply_on", Value::from("Transaction"))];
    if !tracked && ctx.store.find(RULE, &kind)?.is_empty() {
        return Ok(());
    }
    let name = text(doc, "name").to_string();
    let previous = document(ctx, doctype, &name)?;
    apply_pricing_rule_on_transaction(ctx, doctype, company_currency, doc, previous.as_ref())?;
    Ok(())
}

/// `validate_coupon_code(coupon_name, customer)`: kupon hadiah milik pelanggan lain, belum berlaku, kedaluwarsa,
/// atau habis dipakai ditolak.
pub fn validate_coupon_code(ctx: &mut Ctx<'_>, coupon: &str, customer: Option<&str>) -> Result<()> {
    let Some(row) = record(ctx, COUPON, coupon)? else {
        return Err(Error::not_found(COUPON, coupon));
    };
    if text(&row, "coupon_type") == "Gift Card" && set(&row, "customer") != customer {
        return throw("This Gift Card cannot be used by this customer");
    }
    let today = ctx.now().date();
    if date(&row, "valid_from").is_some_and(|from| from > today) {
        return throw("Sorry, this coupon code's validity has not started");
    }
    if date(&row, "valid_upto").is_some_and(|upto| upto < today) {
        return throw("Sorry, this coupon code's validity has expired");
    }
    let maximum = int(&row, "maximum_use");
    if maximum != 0 && int(&row, "used") >= maximum {
        return throw("Sorry, this coupon code is no longer valid");
    }
    Ok(())
}

/// `update_coupon_code_count(coupon_name, transaction_type)`: `"used"` saat submit, `"cancelled"` saat batal.
pub fn update_coupon_code_count(ctx: &mut Ctx<'_>, coupon: &str, transaction_type: &str) -> Result<()> {
    let Some(row) = record(ctx, COUPON, coupon)? else {
        return Err(Error::not_found(COUPON, coupon));
    };
    let (used, maximum) = (int(&row, "used"), int(&row, "maximum_use"));
    let next = match transaction_type {
        "used" => {
            if maximum != 0 && used >= maximum {
                return throw(format!(
                    "{} Coupon used are {used}. Allowed quantity is exhausted",
                    text(&row, "coupon_code")
                ));
            }
            used + 1
        }
        "cancelled" if used > 0 => used - 1,
        _ => return Ok(()),
    };
    store::set_value(ctx.store, COUPON, coupon, &[("used", Value::from(next))])
}
