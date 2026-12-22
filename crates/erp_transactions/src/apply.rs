//! Menjalankan [`crate::taxes_and_totals`] atas dokumen mana pun dalam bentuk JSON (field `items`, `taxes`, dan
//! total memakai nama yang sama di semua DocType transaksi).

use frappe_core::meta::serde_json::{self, Value};
use frappe_core::num::{cint, flt};
use frappe_core::{Ctx, Error, Result, single, store};

use crate::taxes_and_totals::{Document, Settings, calculate};

const ITEM_FIELDS: &[&str] = &[
    "qty",
    "conversion_factor",
    "price_list_rate",
    "discount_percentage",
    "discount_amount",
    "margin_rate_or_amount",
    "rate_with_margin",
    "rate",
    "amount",
    "net_rate",
    "net_amount",
    "base_price_list_rate",
    "base_rate_with_margin",
    "base_rate",
    "base_net_rate",
    "base_amount",
    "base_net_amount",
    "distributed_discount_amount",
    "total_weight",
];
const TAX_FIELDS: &[&str] = &[
    "tax_amount",
    "tax_amount_after_discount_amount",
    "net_amount",
    "total",
    "base_tax_amount",
    "base_tax_amount_after_discount_amount",
    "base_net_amount",
    "base_total",
];
const TOTAL_FIELDS: &[&str] = &[
    "total_qty",
    "total",
    "base_total",
    "net_total",
    "base_net_total",
    "total_taxes_and_charges",
    "base_total_taxes_and_charges",
    "taxes_and_charges_added",
    "taxes_and_charges_deducted",
    "base_taxes_and_charges_added",
    "base_taxes_and_charges_deducted",
    "grand_total",
    "base_grand_total",
    "rounded_total",
    "base_rounded_total",
    "rounding_adjustment",
    "base_rounding_adjustment",
    "total_net_weight",
    "discount_amount",
    "base_discount_amount",
];

fn text<'v>(v: &'v Value, key: &str) -> &'v str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn number(v: &Value, key: &str) -> f64 {
    v.get(key)
        .map_or(0.0, |n| flt(n).to_string().parse().unwrap_or(0.0))
}

fn flag(v: &Value, key: &str) -> bool {
    v.get(key).is_some_and(|n| cint(n, 0) != 0)
}

fn rows<'v>(doc: &'v Value, key: &str) -> &'v [Value] {
    doc.get(key).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// Hitung pajak dan total `doc` (bentuk JSON dokumen `doctype`) dan tulis hasilnya kembali ke `doc`.
pub fn calculate_value(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    company_currency: &str,
    doc: &mut Value,
) -> Result<()> {
    let mut settings = Settings {
        company_currency: company_currency.to_string(),
        rounding: ctx.numbers.rounding,
        currency_precision: ctx
            .numbers
            .currency_precision
            .unwrap_or(ctx.numbers.number_format_precision),
        float_precision: ctx.numbers.float_precision.filter(|p| *p > 0).unwrap_or(3),
        saving: true,
        ..Settings::default()
    };
    if ctx.registry.has("Accounts Settings") {
        let row_wise = single::get_value(ctx, "Accounts Settings", "round_row_wise_tax")?;
        settings.round_row_wise_tax = cint(&row_wise, 0) != 0;
    }
    let currency = text(doc, "currency").to_string();
    if ctx.registry.has("Currency") {
        if let Some(row) = store::get(ctx.store, "Currency", &currency)? {
            settings.smallest_currency_fraction_value = row
                .get("smallest_currency_fraction_value")
                .map_or(0.0, |v| flt(v).to_string().parse().unwrap_or(0.0));
        }
    }
    let mut items = Vec::new();
    for item in rows(doc, "items") {
        let mut out: serde_json::Map<String, Value> = ITEM_FIELDS
            .iter()
            .map(|f| ((*f).to_string(), Value::from(number(item, f))))
            .collect();
        out.insert("margin_type".into(), Value::from(text(item, "margin_type")));
        let tax_rates = text(item, "item_tax_rate");
        if !tax_rates.is_empty() {
            out.insert("item_tax_rate".into(), serde_json::from_str(tax_rates)?);
        } else if !text(item, "item_tax_template").is_empty() {
            return Err(Error::validation(
                "Item Tax Template without item_tax_rate is not supported yet",
            ));
        }
        items.push(Value::Object(out));
    }
    let taxes: Vec<Value> = rows(doc, "taxes")
        .iter()
        .map(|tax| {
            let charge = text(tax, "charge_type");
            let row_id = tax.get("row_id").map_or(0, |v| cint(v, 0));
            serde_json::json!({
                "charge_type": if charge.is_empty() { "Actual" } else { charge },
                "row_id": (row_id > 0).then_some(row_id),
                "account_head": text(tax, "account_head"),
                "rate": number(tax, "rate"),
                "tax_amount": number(tax, "tax_amount"),
                "category": text(tax, "category"),
                "add_deduct_tax": text(tax, "add_deduct_tax"),
                "included_in_print_rate": flag(tax, "included_in_print_rate"),
                "dont_recompute_tax": flag(tax, "dont_recompute_tax"),
            })
        })
        .collect();
    let mut document: Document = serde_json::from_value(serde_json::json!({
        "doctype": doctype,
        "currency": currency,
        "party_account_currency": currency,
        "conversion_rate": number(doc, "conversion_rate"),
        "items": items,
        "taxes": taxes,
        "apply_discount_on": text(doc, "apply_discount_on"),
        "additional_discount_percentage": number(doc, "additional_discount_percentage"),
        "discount_amount": number(doc, "discount_amount"),
        "disable_rounded_total": flag(doc, "disable_rounded_total"),
    }))?;
    calculate(&mut document, &settings)?;
    let result = serde_json::to_value(&document)?;
    let copy = |target: &mut Value, source: &Value, fields: &[&str]| {
        if let Some(target) = target.as_object_mut() {
            for field in fields {
                if let Some(value) = source.get(*field) {
                    target.insert((*field).to_string(), value.clone());
                }
            }
        }
    };
    for (key, fields) in [("items", ITEM_FIELDS), ("taxes", TAX_FIELDS)] {
        if let Some(target) = doc.get_mut(key).and_then(Value::as_array_mut) {
            for (row, out) in target.iter_mut().zip(rows(&result, key)) {
                copy(row, out, fields);
            }
        }
    }
    copy(doc, &result, TOTAL_FIELDS);
    Ok(())
}
