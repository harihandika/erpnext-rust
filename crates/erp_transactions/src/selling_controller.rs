//! Bagian dasar `SellingController` (`erpnext/controllers/selling_controller.py`): komisi sales partner, pembagian
//! kontribusi tim sales, batas diskon item, harga jual di bawah harga beli/valuasi, qty satuan stok, item ganda,
//! gudang customer, customer diblokir, dan item yang tidak ditandai untuk dijual.
//!
//! Dokumen dalam bentuk JSON ([`crate::value`]). Crate modul memanggil [`validate`] dari hook `validate`, serta
//! [`calculate_commission`] dan [`calculate_contribution`] setelah total dihitung. `previous` adalah dokumen
//! tersimpan sebelum perubahan (`get_doc_before_save`).
//!
//! Belum: packed item/Product Bundle, set_missing_values (alamat, price list, detail item), terbilang, gross profit,
//! akun pendapatan default item, `incoming_rate` dan stok ledger, reservasi stok, pick list, serial/batch, PO No,
//! negara price list, syarat dan ketentuan, `validate_item_uoms`. `get_link_to_form` diganti nama DocType.

use std::collections::{BTreeSet, HashMap};

use frappe_core::float::{py_repr, py_sum};
use frappe_core::meta::serde_json::Value;
use frappe_core::{Ctx, Error, Result};

use crate::value::{
    date, flag, float, put, record, round, round_floats_in, rows, rows_mut, set, setting_flag, text, throw,
    to_float, truthy,
};

const SELLING_SETTINGS: &str = "Selling Settings";

fn bold(text: &str) -> String {
    format!("<strong>{text}</strong>")
}

fn has_field(ctx: &Ctx<'_>, doctype: &str, field: &str) -> bool {
    ctx.registry.has(doctype) && ctx.doctype(doctype).is_ok_and(|m| m.field(field).is_some())
}

fn label(ctx: &Ctx<'_>, doctype: &str, field: &str) -> String {
    ctx.doctype(doctype)
        .ok()
        .and_then(|m| m.field(field))
        .and_then(|f| f.label.clone())
        .unwrap_or_else(|| field.to_string())
}

fn precision(ctx: &Ctx<'_>, doctype: &str, field: &str) -> u32 {
    crate::value::precision(ctx, doctype, field)
}

fn number(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// `calculate_commission`: komisi sales partner atas `base_net_amount` item yang berhak.
pub fn calculate_commission(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &mut Value,
    previous: Option<&Value>,
) -> Result<()> {
    if !has_field(ctx, doctype, "commission_rate") {
        return Ok(());
    }
    if let Some(partner) = set(doc, "sales_partner").map(str::to_string) {
        // `None != 0.0` di Python: tarif tersimpan yang kosong terhitung berubah
        let rate_of = |v: &Value| v.get("commission_rate").filter(|r| !r.is_null()).map(to_float);
        let changed =
            previous.is_some_and(|p| text(p, "sales_partner") != partner && rate_of(p) == rate_of(doc));
        if doc.get("commission_rate").is_none_or(Value::is_null) || changed {
            let rate = record(ctx, "Sales Partner", &partner)?.map_or(0.0, |r| float(&r, "commission_rate"));
            put(doc, "commission_rate", rate);
        }
    } else {
        put(doc, "commission_rate", 0);
    }
    for field in ["amount_eligible_for_commission", "commission_rate"] {
        let value = round(ctx, float(doc, field), precision(ctx, doctype, field));
        put(doc, field, value);
    }
    let rate = float(doc, "commission_rate");
    if !(0.0..=100.0).contains(&rate) {
        return throw(format!(
            "{} must be between 0 and 100",
            label(ctx, doctype, "commission_rate")
        ));
    }
    let eligible = py_sum(
        rows(doc, "items")
            .iter()
            .filter(|i| flag(i, "grant_commission"))
            .map(|i| float(i, "base_net_amount")),
    );
    put(doc, "amount_eligible_for_commission", eligible);
    let total = round(
        ctx,
        eligible * rate / 100.0,
        precision(ctx, doctype, "total_commission"),
    );
    put(doc, "total_commission", total);
    Ok(())
}

/// `get_sales_team_sources` + `get_inherited_sales_persons`: sales person di dokumen sumber (retur, amend,
/// Delivery Note), yang boleh ikut walau sudah nonaktif.
fn inherited_sales_persons(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<BTreeSet<String>> {
    let mut sources: BTreeSet<(&str, &str)> = BTreeSet::new();
    if flag(doc, "is_return") || flag(doc, "is_debit_note") {
        sources.extend(set(doc, "return_against").map(|name| (doctype, name)));
    }
    sources.extend(set(doc, "amended_from").map(|name| (doctype, name)));
    if doctype == "Sales Invoice" {
        let notes = rows(doc, "items")
            .iter()
            .filter_map(|item| set(item, "delivery_note"));
        sources.extend(notes.map(|name| ("Delivery Note", name)));
    }
    let mut out = BTreeSet::new();
    if !ctx.registry.has("Sales Team") {
        return Ok(out);
    }
    for (parenttype, name) in sources {
        let filters = [
            ("parenttype", Value::from(parenttype)),
            ("parent", Value::from(name)),
        ];
        for row in ctx.store.find("Sales Team", &filters)? {
            let row = Value::Object(row);
            out.insert(text(&row, "sales_person").to_string());
        }
    }
    Ok(out)
}

/// `validate_sales_team`: sales person aktif, tidak berulang, persentase 0-100, dan tarif komisi dari baris
/// tersimpan, dokumen asal retur, atau master.
pub fn validate_sales_team(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &mut Value,
    previous: Option<&Value>,
) -> Result<()> {
    let persons: Vec<String> = rows(doc, "sales_team")
        .iter()
        .filter_map(|r| set(r, "sales_person").map(str::to_string))
        .collect();
    if persons.is_empty() {
        return Ok(());
    }
    let mut masters: Vec<(String, bool, f64)> = Vec::new();
    for person in &persons {
        if masters.iter().any(|m| &m.0 == person) {
            continue;
        }
        if let Some(r) = record(ctx, "Sales Person", person)? {
            masters.push((person.clone(), flag(&r, "enabled"), float(&r, "commission_rate")));
        }
    }
    let inherited = if masters.iter().any(|m| !m.1) {
        inherited_sales_persons(ctx, doctype, doc)?
    } else {
        BTreeSet::new()
    };
    if let Some((name, ..)) = masters.iter().find(|m| !m.1 && !inherited.contains(&m.0)) {
        return throw(format!("Sales Person <b>{name}</b> is disabled."));
    }
    let mut seen = BTreeSet::new();
    for row in rows(doc, "sales_team")
        .iter()
        .filter(|r| set(r, "sales_person").is_some())
    {
        let person = text(row, "sales_person");
        if !seen.insert(person) {
            return throw(format!(
                "Sales Person {} is repeated in the sales team.",
                bold(person)
            ));
        }
        if !(0.0..=100.0).contains(&float(row, "allocated_percentage")) {
            return throw(format!(
                "Row #{}: Contribution (%) must be between 0 and 100",
                number(row, "idx")
            ));
        }
    }
    let previous_rows = previous.map_or(&[][..], |p| rows(p, "sales_team"));
    let mut return_rates: HashMap<String, f64> = HashMap::new();
    if flag(doc, "is_return") && ctx.registry.has("Sales Team") {
        if let Some(source) = set(doc, "return_against") {
            let filters = [
                ("parenttype", Value::from(doctype)),
                ("parent", Value::from(source)),
            ];
            for row in ctx.store.find("Sales Team", &filters)? {
                let row = Value::Object(row);
                return_rates.insert(
                    text(&row, "sales_person").to_string(),
                    float(&row, "commission_rate"),
                );
            }
        }
    }
    let team = rows_mut(doc, "sales_team").into_iter().flatten();
    for row in team.filter(|r| set(r, "sales_person").is_some()) {
        let person = text(row, "sales_person").to_string();
        let kept = previous_rows
            .iter()
            .find(|p| set(p, "name").is_some() && set(p, "name") == set(row, "name"))
            .filter(|p| text(p, "sales_person") == person);
        let rate = match kept {
            Some(previous) => float(previous, "commission_rate"),
            None => {
                let Some(master) = masters.iter().find(|m| m.0 == person).map(|m| m.2) else {
                    return Err(Error::not_found("Sales Person", person));
                };
                return_rates.get(&person).copied().unwrap_or(master)
            }
        };
        if [float(row, "commission_rate"), rate]
            .iter()
            .any(|r| !(0.0..=100.0).contains(r))
        {
            return throw(format!(
                "Row #{}: Commission Rate must be between 0 and 100",
                number(row, "idx")
            ));
        }
        put(row, "commission_rate", rate);
    }
    Ok(())
}

/// `calculate_contribution`: nilai dan insentif tiap anggota tim sales; total persentase harus 100.
pub fn calculate_contribution(
    ctx: &mut Ctx<'_>,
    doctype: &str,
    doc: &mut Value,
    previous: Option<&Value>,
) -> Result<()> {
    if !has_field(ctx, doctype, "sales_team") {
        return Ok(());
    }
    validate_sales_team(ctx, doctype, doc, previous)?;
    let eligible = float(doc, "amount_eligible_for_commission");
    let amount_precision = precision(ctx, "Sales Team", "allocated_amount");
    let incentive_precision = precision(ctx, "Sales Team", "incentives");
    let mut total = 0.0;
    let mut any = false;
    for row in rows_mut(doc, "sales_team").into_iter().flatten() {
        any = true;
        round_floats_in(ctx, "Sales Team", row, &[]);
        let percentage = float(row, "allocated_percentage");
        let amount = round(ctx, eligible * percentage / 100.0, amount_precision);
        put(row, "allocated_amount", amount);
        let incentives = round(
            ctx,
            amount * float(row, "commission_rate") / 100.0,
            incentive_precision,
        );
        put(row, "incentives", incentives);
        total += percentage;
    }
    if any && round(ctx, total, precision(ctx, "Sales Team", "allocated_percentage")) != 100.0 {
        return throw("Total allocated percentage for sales team should be 100");
    }
    Ok(())
}

/// `validate_max_discount`: diskon baris tidak boleh melebihi `max_discount` Item.
pub fn validate_max_discount(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<()> {
    let precision = precision(ctx, &format!("{doctype} Item"), "discount_amount");
    for row in rows(doc, "items") {
        let Some(code) = set(row, "item_code") else {
            continue;
        };
        let discount = record(ctx, "Item", code)?.map_or(0.0, |i| float(&i, "max_discount"));
        if discount == 0.0 {
            continue;
        }
        let margin = float(row, "rate_with_margin");
        if float(row, "discount_percentage") > discount
            || (margin > 0.0
                && float(row, "discount_amount") > round(ctx, margin * discount / 100.0, precision))
        {
            return throw(format!(
                "Maximum discount for Item {code} is {}%",
                py_repr(discount)
            ));
        }
    }
    Ok(())
}

/// `set_qty_as_per_stock_uom`: `stock_qty = qty * conversion_factor` (faktor wajib).
pub fn set_qty_as_per_stock_uom(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value) -> Result<()> {
    let child = format!("{doctype} Item");
    if !has_field(ctx, &child, "stock_qty") {
        return Ok(());
    }
    let editable = setting_flag(ctx, "Stock Settings", "allow_to_edit_stock_uom_qty_for_sales")?;
    let precision = precision(ctx, &child, "stock_qty");
    for row in rows_mut(doc, "items").into_iter().flatten() {
        if !truthy(row.get("conversion_factor")) || float(row, "conversion_factor") == 0.0 {
            return throw(format!(
                "Row {}: Conversion Factor is mandatory",
                number(row, "idx")
            ));
        }
        let mut qty = float(row, "qty") * float(row, "conversion_factor");
        if editable {
            qty = round(ctx, qty, precision);
        }
        put(row, "stock_qty", qty);
    }
    Ok(())
}

fn selling_price_error(ctx: &Ctx<'_>, row: &Value, rate: f64, reference: &str) -> Error {
    Error::validation_kind(
        "ValidationError",
        format!(
            "Row #{}: Selling rate for item {} is lower than its {}.\n\t\t\t\t\tSelling {} should be at least {}.\
             <br><br>Alternatively,\n\t\t\t\t\tyou can disable '{}' in {SELLING_SETTINGS} to bypass\n\t\t\t\t\t\
             this validation.",
            number(row, "idx"),
            bold(text(row, "item_name")),
            bold(reference),
            bold("net rate"),
            bold(&py_repr(rate)),
            bold(&label(ctx, SELLING_SETTINGS, "validate_selling_price")),
        ),
    )
}

/// `validate_selling_price` (bila Selling Settings mengaktifkannya): `base_net_rate` tidak boleh di bawah harga
/// beli terakhir maupun valuasi (`valuation_rate` order/penawaran, `incoming_rate` lainnya) dalam satuan baris.
pub fn validate_selling_price(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<()> {
    if flag(doc, "is_return")
        || flag(doc, "is_debit_note")
        || !setting_flag(ctx, SELLING_SETTINGS, "validate_selling_price")?
    {
        return Ok(());
    }
    let internal = flag(doc, "is_internal_customer");
    if internal && set(doc, "represents_company") == set(doc, "company") {
        return Ok(());
    }
    let check_bundles = !setting_flag(ctx, SELLING_SETTINGS, "editable_bundle_item_rates")?;
    let precision = precision(ctx, &format!("{doctype} Item"), "base_net_rate");
    let rate_field = if matches!(doctype, "Sales Order" | "Quotation") {
        "valuation_rate"
    } else {
        "incoming_rate"
    };
    for row in rows(doc, "items") {
        let Some(code) = set(row, "item_code") else {
            continue;
        };
        if flag(row, "is_free_item") {
            continue;
        }
        let item = record(ctx, "Item", code)?.unwrap_or(Value::Null);
        let factor = match float(row, "conversion_factor") {
            f if f != 0.0 => f,
            _ => 1.0,
        };
        let rate = float(row, "base_net_rate");
        let purchase = round(ctx, float(&item, "last_purchase_rate") * factor, precision);
        if rate < purchase {
            return Err(selling_price_error(ctx, row, purchase, "last purchase rate"));
        }
        let is_stock_item = flag(&item, "is_stock_item");
        let is_bundle = check_bundles && !is_stock_item && has_product_bundle(ctx, row, code)?;
        if internal || !(is_stock_item || is_bundle) {
            continue;
        }
        if truthy(row.get(rate_field)) {
            let valuation = round(ctx, float(row, rate_field) * factor, precision);
            if rate < valuation {
                return Err(selling_price_error(ctx, row, valuation, "valuation rate"));
            }
        }
    }
    Ok(())
}

/// Baris punya versi Product Bundle (dipilih di baris, atau yang aktif untuk item).
fn has_product_bundle(ctx: &mut Ctx<'_>, row: &Value, item_code: &str) -> Result<bool> {
    if set(row, "product_bundle").is_some() {
        return Ok(true);
    }
    if !has_field(ctx, "Product Bundle", "new_item_code") {
        return Ok(false);
    }
    let filters = [
        ("new_item_code", Value::from(item_code)),
        ("docstatus", Value::from(1)),
        ("disabled", Value::from(0)),
    ];
    Ok(!ctx.store.find("Product Bundle", &filters)?.is_empty())
}

/// `validate_for_duplicate_items`: baris dengan item dan konteks sama ditolak, kecuali Selling Settings
/// mengizinkan item berulang.
pub fn validate_for_duplicate_items(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<()> {
    if setting_flag(ctx, SELLING_SETTINGS, "allow_multiple_items")?
        || (doctype == "Sales Invoice" && (flag(doc, "is_consolidated") || flag(doc, "is_debit_note")))
    {
        return Ok(());
    }
    let (order, fallback) = match doctype {
        "Sales Invoice" => ("sales_order", "delivery_note"),
        "Delivery Note" => ("against_sales_order", "against_sales_invoice"),
        "Sales Order" | "Quotation" => ("", ""),
        _ => return Ok(()),
    };
    let mut seen_stock: Vec<Vec<String>> = Vec::new();
    let mut seen_other: Vec<Vec<String>> = Vec::new();
    for row in rows(doc, "items") {
        let code = text(row, "item_code");
        let is_stock = record(ctx, "Item", code)?.is_some_and(|i| flag(&i, "is_stock_item"));
        let source = set(row, order).unwrap_or_else(|| text(row, fallback));
        let base = [code, text(row, "description")];
        let key: Vec<&str> = match (order.is_empty(), is_stock) {
            (true, true) => vec![base[0], base[1], text(row, "warehouse"), ""],
            (true, false) => base.to_vec(),
            (false, true) => vec![
                base[0],
                base[1],
                text(row, "warehouse"),
                source,
                text(row, "batch_no"),
            ],
            (false, false) => vec![base[0], base[1], source],
        };
        let key: Vec<String> = key.into_iter().map(str::to_string).collect();
        let seen = if is_stock {
            &mut seen_stock
        } else {
            &mut seen_other
        };
        if seen.contains(&key) {
            return throw(format!(
                "Item {} entered multiple times.<br><br>Please enable {} in {SELLING_SETTINGS} to allow same item \
                 in multiple rows",
                bold(code),
                bold("Allow Item to Be Added Multiple Times in a Transaction"),
            ));
        }
        seen.push(key);
    }
    Ok(())
}

/// `validate_target_warehouse`: gudang customer tidak sama dengan gudang pengiriman. Mengembalikan pesan bila
/// gudang customer diisi untuk customer non-internal (diperlakukan sebagai transfer material).
pub fn validate_target_warehouse(doctype: &str, doc: &Value) -> Result<Option<String>> {
    let all: Vec<&Value> = rows(doc, "items")
        .iter()
        .chain(rows(doc, "packed_items"))
        .collect();
    for row in &all {
        if let Some(target) = set(row, "target_warehouse") {
            if text(row, "warehouse") == target {
                let warehouse = bold(target);
                return throw(format!(
                    "Row {}: Delivery Warehouse ({warehouse}) and Customer Warehouse ({warehouse}) can not be same",
                    number(row, "idx")
                ));
            }
        }
    }
    if !flag(doc, "is_internal_customer") && all.iter().any(|r| set(r, "target_warehouse").is_some()) {
        return Ok(Some(format!(
            "Target Warehouse is set for some items but the customer is not an internal customer. This {doctype} \
             will be treated as material transfer."
        )));
    }
    Ok(None)
}

/// `ensure_customer_is_not_blocked` (bukan untuk Quotation dan retur).
pub fn ensure_customer_is_not_blocked(ctx: &mut Ctx<'_>, doctype: &str, doc: &Value) -> Result<()> {
    if doctype == "Quotation" || flag(doc, "is_return") {
        return Ok(());
    }
    let Some(customer) = set(doc, "customer") else {
        return Ok(());
    };
    let Some(row) = record(ctx, "Customer", customer)? else {
        return Ok(());
    };
    let today = ctx.now().date();
    if flag(&row, "on_hold") && date(&row, "release_date").is_none_or(|release| today < release) {
        return throw(format!(
            "{customer} is blocked so this transaction cannot proceed"
        ));
    }
    Ok(())
}

/// `validate_item_type(doc, fieldname, message)`: semua item harus bertanda `is_sales_item`/`is_purchase_item`.
pub fn validate_item_type(ctx: &mut Ctx<'_>, doc: &Value, fieldname: &str, type_of: &str) -> Result<()> {
    let mut invalid: Vec<&str> = Vec::new();
    for row in rows(doc, "items") {
        let Some(code) = set(row, "item_code") else {
            continue;
        };
        if !invalid.contains(&code)
            && record(ctx, "Item", code)?.is_some_and(|i| i.get(fieldname).is_some() && !flag(&i, fieldname))
        {
            invalid.push(code);
        }
    }
    match invalid.as_slice() {
        [] => Ok(()),
        [item] => throw(format!(
            "The item {item} is not marked as {type_of} item. You can enable it as {type_of} item from its Item \
             master."
        )),
        items => throw(format!(
            "The items {} are not marked as {type_of} item. You can enable them as {type_of} item from their Item \
             masters.",
            items.join(", ")
        )),
    }
}

/// Bagian `SellingController.validate` yang sudah diport, dalam urutan Python. Mengembalikan pesan pemberitahuan.
pub fn validate(ctx: &mut Ctx<'_>, doctype: &str, doc: &mut Value) -> Result<Vec<String>> {
    ensure_customer_is_not_blocked(ctx, doctype, doc)?;
    validate_item_type(ctx, doc, "is_sales_item", "sales")?;
    if !(flag(doc, "is_debit_note") || flag(doc, "is_return")) {
        validate_max_discount(ctx, doctype, doc)?;
    }
    validate_selling_price(ctx, doctype, doc)?;
    set_qty_as_per_stock_uom(ctx, doctype, doc)?;
    validate_for_duplicate_items(ctx, doctype, doc)?;
    Ok(validate_target_warehouse(doctype, doc)?.into_iter().collect())
}
