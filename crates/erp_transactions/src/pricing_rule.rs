//! Pricing Rule (`erpnext/accounts/doctype/pricing_rule/pricing_rule.py` dan `utils.py`): memilih aturan yang
//! berlaku untuk satu baris transaksi, lalu menghitung harga, diskon, margin, dan barang gratisnya.
//!
//! Query SQL `_get_pricing_rules` ditiru di Rust atas [`frappe_core::Ctx`]; aturan yang cocok berbentuk baris
//! Pricing Rule ditambah kolom baris anaknya (`item_code`/`item_group`/`brand` dan `uom`).
//!
//! Berbeda dari Python:
//! - `condition` dievaluasi dengan [`frappe_core::safe_eval`] (sebagian bahasa Python). Aturan yang syaratnya
//!   gagal dievaluasi dilewati, seperti Python, tanpa Error Log.
//! - Daftar `apply_rule_on_other_items` dan `applied_on_items` urut sesuai baris aturan (Python memakai `set`,
//!   urutannya acak).
//!
//! Belum: cek izin pemanggil (`validate_pricing_context`), Promotional Scheme (pembangkit aturan), dan bagian
//! controller Pricing Rule (`validate`).

use std::collections::{BTreeMap, BTreeSet};

use frappe_core::format::fmt_money;
use frappe_core::meta::serde_json::{self, Map, Value};
use frappe_core::num::flt;
use frappe_core::{Ctx, Error, Result, nestedset, safe_eval};

use crate::get_item_details::{
    get_conversion_factor, get_price_list_rate, py_json_str, set_transaction_type,
};
use crate::value::{
    date, date_value, document, flag, float, int, put, record, round, rows, rows_mut, set, setting,
    setting_flag, text, throw, to_float, truthy,
};

const RULE: &str = "Pricing Rule";

/// `PRICING_ROW_FIELDS`.
const PRICING_ROW_FIELDS: [&str; 7] = [
    "item_code",
    "qty",
    "uom",
    "conversion_factor",
    "price_list_rate",
    "warehouse",
    "pricing_rules",
];
/// `PRICING_PARENT_FIELDS`.
const PRICING_PARENT_FIELDS: [&str; 15] = [
    "company",
    "currency",
    "coupon_code",
    "customer",
    "supplier",
    "party_name",
    "customer_group",
    "supplier_group",
    "territory",
    "campaign",
    "sales_partner",
    "selling_price_list",
    "buying_price_list",
    "posting_date",
    "transaction_date",
];
const SALES_PRICING_DOCTYPES: [&str; 10] = [
    "Quotation",
    "Quotation Item",
    "Sales Order",
    "Sales Order Item",
    "Delivery Note",
    "Delivery Note Item",
    "Sales Invoice",
    "Sales Invoice Item",
    "POS Invoice",
    "POS Invoice Item",
];

/// Pilihan pemanggil `get_pricing_rule_for_item`.
#[derive(Clone, Copy, Default)]
pub struct Options<'a> {
    /// Dipanggil dari validasi dokumen: aturan yang hilang diberitahukan.
    pub for_validate: bool,
    /// Dokumen tersimpan sebelum perubahan (`get_doc_before_save`).
    pub previous: Option<&'a Value>,
}

impl std::fmt::Debug for Options<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Options")
            .field("for_validate", &self.for_validate)
            .field("previous", &self.previous.is_some())
            .finish()
    }
}

fn empty() -> Value {
    Value::Object(Map::new())
}

fn bold(text: &str) -> String {
    format!("<strong>{text}</strong>")
}

fn scrub(text: &str) -> String {
    text.replace([' ', '-'], "_").to_lowercase()
}

fn child_table(apply_on: &str) -> Option<(&'static str, &'static str, &'static str)> {
    match apply_on {
        "Item Code" => Some(("Pricing Rule Item Code", "items", "item_code")),
        "Item Group" => Some(("Pricing Rule Item Group", "item_groups", "item_group")),
        "Brand" => Some(("Pricing Rule Brand", "brands", "brand")),
        _ => None,
    }
}

/// Teks JSON `json.dumps(list)` (`indent=1` seperti `frappe.as_json` bila `indented`).
fn json_list(items: &[String], indented: bool) -> String {
    let parts: Vec<String> = items.iter().map(|i| py_json_str(i)).collect();
    match (parts.is_empty(), indented) {
        (true, _) => "[]".into(),
        (false, true) => format!("[\n {}\n]", parts.join(",\n ")),
        (false, false) => format!("[{}]", parts.join(", ")),
    }
}

/// `get_applied_pricing_rules(pricing_rules)`: daftar nama dari teks JSON atau teks dipisah koma.
pub fn get_applied_pricing_rules(pricing_rules: &str) -> Result<Vec<String>> {
    if pricing_rules.is_empty() {
        return Ok(Vec::new());
    }
    if !pricing_rules.starts_with('[') {
        return Ok(pricing_rules.split(',').map(str::to_string).collect());
    }
    let names: Vec<Value> = serde_json::from_str(pricing_rules)?;
    Ok(names
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect())
}

/// Nama node `name` beserta leluhurnya menurut `lft`/`rgt`, ditambah root grup bila `with_root`.
fn tree_parents(ctx: &mut Ctx<'_>, doctype: &str, name: &str, with_root: bool) -> Result<Vec<String>> {
    if !ctx.registry.has(doctype) {
        return Ok(vec![name.to_string()]);
    }
    let Some(node) = record(ctx, doctype, name)? else {
        return throw(format!("Invalid {name}"));
    };
    let (lft, rgt) = (int(&node, "lft"), int(&node, "rgt"));
    let parent_field = format!("parent_{}", scrub(doctype));
    let mut parents = Vec::new();
    let mut root = None;
    for row in ctx.store.find(doctype, &[])? {
        let row = Value::Object(row);
        if int(&row, "lft") <= lft && int(&row, "rgt") >= rgt {
            parents.push(text(&row, "name").to_string());
        }
        if with_root && flag(&row, "is_group") && set(&row, &parent_field).is_none() {
            root.get_or_insert_with(|| text(&row, "name").to_string());
        }
    }
    parents.extend(root.filter(|r| !r.is_empty()));
    Ok(parents)
}

/// Syarat baris Pricing Rule yang tidak bergantung pada `apply_on` (`get_other_conditions` + gudang + price
/// list). `price_list` = `None` berarti tanpa syarat price list.
#[derive(Debug, Default)]
pub(crate) struct Conditions {
    /// `(field, nilai)`: kolom aturan harus kosong atau sama dengan nilai.
    equal: Vec<(&'static str, String)>,
    /// `(field, pilihan)`: kolom aturan (kosong = `""`) harus salah satu pilihan.
    within: Vec<(&'static str, BTreeSet<String>)>,
    date: Option<String>,
    side: &'static str,
}

impl Conditions {
    pub(crate) fn matches(&self, rule: &Value) -> bool {
        self.equal
            .iter()
            .all(|(field, value)| set(rule, field).is_none_or(|v| v == value))
            && self.within.iter().all(|(field, allowed)| {
                let own = text(rule, field);
                allowed.contains(own)
            })
            && self.date.as_deref().is_none_or(|on| {
                let day = |field: &str, default: &str| {
                    date(rule, field).map_or_else(|| default.to_string(), frappe_core::dates::iso)
                };
                day("valid_from", "2000-01-01").as_str() <= on
                    && on <= day("valid_upto", "2500-12-31").as_str()
            })
            && flag(rule, self.side)
    }
}

/// `get_other_conditions(conditions, values, args)`.
pub(crate) fn other_conditions(ctx: &mut Ctx<'_>, args: &Value) -> Result<Conditions> {
    let mut out = Conditions::default();
    for field in ["company", "customer", "supplier", "campaign", "sales_partner"] {
        let mut value = set(args, field);
        if field == "campaign" {
            value = value.or_else(|| set(args, "utm_campaign"));
        }
        out.equal.push((field, value.unwrap_or("").to_string()));
    }
    for (parenttype, field) in [
        ("Customer Group", "customer_group"),
        ("Territory", "territory"),
        ("Supplier Group", "supplier_group"),
    ] {
        let allowed = match set(args, field) {
            Some(value) => {
                let value = value.to_string();
                let with_root = parenttype != "Supplier Group";
                let mut parents: BTreeSet<String> = tree_parents(ctx, parenttype, &value, with_root)?
                    .into_iter()
                    .collect();
                parents.insert(String::new());
                parents
            }
            None => BTreeSet::from([String::new()]),
        };
        out.within.push((field, allowed));
    }
    let mut on = date(args, "transaction_date").or_else(|| date(args, "posting_date"));
    if on.is_none() {
        let (doctype, name) = (text(args, "doctype").to_string(), text(args, "name").to_string());
        on = record(ctx, &doctype, &name)?.and_then(|r| date(&r, "posting_date"));
    }
    out.date = on.map(frappe_core::dates::iso);
    out.side = if SALES_PRICING_DOCTYPES.contains(&text(args, "doctype")) {
        "selling"
    } else {
        "buying"
    };
    Ok(out)
}

fn side(args: &Value) -> Result<&'static str> {
    match text(args, "transaction_type") {
        "selling" => Ok("selling"),
        "buying" => Ok("buying"),
        _ => throw("Invalid Transaction Type"),
    }
}

/// Urutan SQL `coalesce(priority, '') desc, name desc`.
fn sort_rules(rules: &mut [Value]) {
    rules.sort_by(|a, b| {
        (text_of(b, "priority"), text(b, "name")).cmp(&(text_of(a, "priority"), text(a, "name")))
    });
}

fn text_of(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// `_get_pricing_rules(apply_on, args, values)`.
fn query_rules(ctx: &mut Ctx<'_>, apply_on: &str, args: &mut Value) -> Result<Vec<Value>> {
    let Some((child, _, field)) = child_table(apply_on) else {
        return Ok(Vec::new());
    };
    let Some(value) = set(args, field).map(str::to_string) else {
        return Ok(Vec::new());
    };
    let transaction_type = side(args)?;
    let uom = set(args, "uom").map(str::to_string);
    let mut variant = None;
    let mut parents = BTreeSet::new();
    if field == "item_code" {
        if args.get("variant_of").is_none() {
            let template =
                record(ctx, "Item", &value)?.and_then(|i| set(&i, "variant_of").map(str::to_string));
            put(args, "variant_of", template.map_or(Value::Null, Value::from));
        }
        variant = set(args, "variant_of").map(str::to_string);
    } else if field == "item_group" {
        parents = tree_parents(ctx, "Item Group", &value, true)?
            .into_iter()
            .collect();
    }

    let mut conditions = other_conditions(ctx, args)?;
    if let Some(warehouse) = set(args, "warehouse").map(str::to_string) {
        let mut allowed: BTreeSet<String> = tree_parents(ctx, "Warehouse", &warehouse, false)?
            .into_iter()
            .collect();
        allowed.insert(String::new());
        conditions.within.push(("warehouse", allowed));
    } else {
        conditions
            .within
            .push(("warehouse", BTreeSet::from([String::new()])));
    }
    if set(args, "price_list").is_none() {
        put(args, "price_list", Value::Null);
    }
    conditions.within.push((
        "for_price_list",
        BTreeSet::from([String::new(), text(args, "price_list").to_string()]),
    ));

    let other_field = format!("other_{field}");
    let filters = [("disable", Value::from(0)), (transaction_type, Value::from(1))];
    let mut found = Vec::new();
    for rule in ctx.store.find(RULE, &filters)? {
        let rule = Value::Object(rule);
        if !conditions.matches(&rule) {
            continue;
        }
        let other = set(&rule, "apply_rule_on_other").is_some() && set(&rule, &other_field) == Some(&value);
        let mut children: Vec<Value> = Vec::new();
        if ctx.registry.has(child) {
            let filters = [
                ("parenttype", Value::from(RULE)),
                ("parent", Value::from(text(&rule, "name"))),
            ];
            children = ctx
                .store
                .find(child, &filters)?
                .into_iter()
                .map(Value::Object)
                .collect();
        }
        children.sort_by_key(|c| int(c, "idx"));
        for row in &children {
            let own = text(row, field);
            let uom_fits = uom
                .as_deref()
                .is_none_or(|u| set(row, "uom").is_none_or(|own| own == u));
            let fits = match field {
                "item_code" => {
                    (own == value && uom_fits) || variant.as_deref() == Some(own) && !own.is_empty()
                }
                "item_group" => parents.contains(own) && uom_fits,
                _ => own == value,
            };
            if !fits && !other {
                continue;
            }
            let mut merged = rule.clone();
            put(&mut merged, field, row.get(field).cloned().unwrap_or(Value::Null));
            put(&mut merged, "uom", row.get("uom").cloned().unwrap_or(Value::Null));
            found.push(merged);
        }
    }
    sort_rules(&mut found);
    Ok(found)
}

/// `filter_pricing_rule_based_on_condition`: aturan ber-`condition` hanya dipakai bila syaratnya benar untuk
/// dokumen.
pub(crate) fn filter_by_condition(
    ctx: &mut Ctx<'_>,
    rules: Vec<Value>,
    doc: Option<&Value>,
) -> Result<Vec<Value>> {
    let Some(Value::Object(row)) = doc else {
        return Ok(rules);
    };
    if rules.iter().all(|r| set(r, "condition").is_none()) {
        return Ok(rules);
    }
    let doctype = row.get("doctype").and_then(Value::as_str).unwrap_or_default();
    let locals = if ctx.registry.has(doctype) {
        match safe_eval::doc_value(ctx, doctype, row)? {
            Value::Object(typed) => typed,
            _ => row.clone(),
        }
    } else {
        row.clone()
    };
    Ok(rules
        .into_iter()
        .filter(|rule| {
            set(rule, "condition")
                .is_none_or(|condition| safe_eval::matches(ctx, condition, &locals).unwrap_or(false))
        })
        .collect())
}

fn apply_multiple(rules: &[Value]) -> bool {
    rules.iter().all(|r| flag(r, "apply_multiple_pricing_rules"))
}

/// `get_pricing_rules(args, doc)`. `messages` menampung `msgprint` (saran qty/nilai).
pub fn get_pricing_rules(
    ctx: &mut Ctx<'_>,
    args: &mut Value,
    doc: Option<&Value>,
    messages: &mut Vec<String>,
) -> Result<Vec<Value>> {
    if !ctx.registry.has(RULE) {
        return Ok(Vec::new());
    }
    let transaction_type = side(args)?;
    let enabled = [("disable", Value::from(0)), (transaction_type, Value::from(1))];
    if ctx.store.find(RULE, &enabled)?.is_empty() {
        return Ok(Vec::new());
    }
    let coupon = coupon_rule(ctx, args)?;
    let mut found: Vec<Value> = Vec::new();
    for apply_on in ["Item Code", "Item Group", "Brand"] {
        let candidates: Vec<Value> = query_rules(ctx, apply_on, args)?
            .into_iter()
            .filter(|r| !flag(r, "coupon_code_based") || coupon.as_deref() == Some(text(r, "name")))
            .collect();
        found.extend(filter_by_condition(ctx, candidates, doc)?);
        if found.first().is_some_and(|r| flag(r, "has_priority")) {
            continue;
        }
        if !found.is_empty() && !apply_multiple(&found) {
            break;
        }
    }
    if found.is_empty() {
        return Ok(Vec::new());
    }
    if !apply_multiple(&found) {
        return Ok(filter_pricing_rules(ctx, args, found, doc, messages)?
            .into_iter()
            .collect());
    }
    // `sorted_by_priority`
    let mut by_priority: BTreeMap<i64, Vec<Value>> = BTreeMap::new();
    for rule in found {
        let Some(mut rule) = filter_pricing_rules(ctx, args, vec![rule], doc, messages)? else {
            continue;
        };
        if !truthy(rule.get("priority")) {
            put(&mut rule, "priority", 1);
        }
        if flag(&rule, "apply_multiple_pricing_rules") {
            by_priority.entry(int(&rule, "priority")).or_default().push(rule);
        }
    }
    Ok(by_priority.into_values().flatten().collect())
}

fn coupon_rule(ctx: &mut Ctx<'_>, args: &Value) -> Result<Option<String>> {
    let code = text(args, "coupon_code").to_string();
    Ok(record(ctx, "Coupon Code", &code)?.and_then(|c| set(&c, "pricing_rule").map(str::to_string)))
}

/// `filter_pricing_rules_for_qty_amount`. `args` = `None` untuk aturan tingkat transaksi.
pub(crate) fn filter_for_qty_amount(
    ctx: &mut Ctx<'_>,
    qty: f64,
    amount: f64,
    rules: Vec<Value>,
    args: Option<&Value>,
) -> Result<Vec<Value>> {
    const PRECISION: u32 = 9;
    let qty = round(ctx, qty, PRECISION);
    let amount = round(ctx, amount, PRECISION);
    let mut out = Vec::new();
    for rule in rules {
        let mut factor = 1.0;
        if let Some(uom) = set(&rule, "uom") {
            factor = get_conversion_factor(ctx, text(&rule, "item_code"), uom, false)?;
        }
        let max_qty = float(&rule, "max_qty");
        let qty_fits = qty >= round(ctx, float(&rule, "min_qty") * factor, PRECISION)
            && (max_qty == 0.0 || qty <= round(ctx, max_qty * factor, PRECISION));
        // harga sudah dibuat terhadap UOM transaksi
        if args.is_some_and(|a| set(&rule, "uom") == set(a, "uom")) {
            factor = 1.0;
        }
        let max_amt = float(&rule, "max_amt");
        if qty_fits
            && amount >= round(ctx, float(&rule, "min_amt") * factor, PRECISION)
            && (max_amt == 0.0 || amount <= round(ctx, max_amt * factor, PRECISION))
        {
            out.push(rule);
        }
    }
    Ok(out)
}

/// `get_child_item_groups(name)`: grup itu dan semua keturunannya.
fn child_item_groups(ctx: &mut Ctx<'_>, name: &str) -> Result<Vec<String>> {
    let Some(node) = record(ctx, "Item Group", name)? else {
        return Ok(vec![name.to_string()]);
    };
    let (lft, rgt) = (int(&node, "lft"), int(&node, "rgt"));
    Ok(ctx
        .store
        .find("Item Group", &[])?
        .into_iter()
        .map(Value::Object)
        .filter(|g| int(g, "lft") >= lft && int(g, "rgt") <= rgt)
        .map(|g| text(&g, "name").to_string())
        .collect())
}

/// `get_pricing_rule_items(pr_doc, other_items)`.
pub fn get_pricing_rule_items(ctx: &mut Ctx<'_>, rule: &Value, other_items: bool) -> Result<Vec<String>> {
    let Some((_, table, mut field)) =
        child_table(text(rule, "apply_on")).map(|(a, b, c)| (a, b, c.to_string()))
    else {
        return Ok(Vec::new());
    };
    let mut out: Vec<String> = Vec::new();
    if set(rule, "apply_rule_on_other").is_some() && other_items {
        field = scrub(text(rule, "apply_rule_on_other"));
        out.push(text(rule, &format!("other_{field}")).to_string());
    } else {
        for row in rows(rule, table) {
            let value = text(row, &field);
            if field == "item_group" {
                out.extend(child_item_groups(ctx, value)?);
            } else {
                out.push(value.to_string());
            }
        }
    }
    let mut seen = BTreeSet::new();
    out.retain(|v| seen.insert(v.clone()));
    Ok(out)
}

/// `is_row_being_priced(row, args)`.
fn is_row_being_priced(row: &Value, args: &Value) -> bool {
    match set(args, "child_docname") {
        Some(name) => text(row, "name") == name,
        None => text(row, "item_code") == text(args, "item_code"),
    }
}

/// `get_cumulative_qty_and_amount`: total qty stok dan nilai per nilai `apply_on` dari transaksi tersubmit
/// dalam masa berlaku aturan.
fn cumulative_totals(
    ctx: &mut Ctx<'_>,
    rule: &Value,
    doc: &Value,
    items: &BTreeSet<String>,
) -> Result<BTreeMap<String, (f64, f64)>> {
    let mut out: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    let doctype = set(doc, "parenttype")
        .unwrap_or_else(|| text(doc, "doctype"))
        .to_string();
    let child = format!("{doctype} Item");
    if !ctx.registry.has(&doctype) || !ctx.registry.has(&child) {
        return Ok(out);
    }
    let date_field = if ctx.doctype(&doctype)?.field("transaction_date").is_some() {
        "transaction_date"
    } else {
        "posting_date"
    };
    let (from, upto) = (date(rule, "valid_from"), date(rule, "valid_upto"));
    let apply_on = scrub(text(rule, "apply_on"));
    let mut warehouses = BTreeSet::new();
    if let Some(warehouse) = set(rule, "warehouse").map(str::to_string) {
        warehouses.extend(nestedset::descendants_of(ctx, "Warehouse", &warehouse)?);
        warehouses.insert(warehouse);
    }
    // `applicable_for`: hanya transaksi pihak yang dituju aturan
    let mut applicable: Option<(&str, BTreeSet<String>)> = None;
    let applicable_for = text(rule, "applicable_for").to_string();
    let field = match applicable_for.as_str() {
        "Customer" if doctype == "Quotation" => Some("party_name"),
        "Customer" => Some("customer"),
        "Customer Group" => Some("customer_group"),
        "Territory" => Some("territory"),
        "Sales Partner" => Some("sales_partner"),
        "Campaign" => Some("utm_campaign"),
        "Supplier" => Some("supplier"),
        "Supplier Group" => Some("supplier_group"),
        _ => None,
    };
    if let Some(field) = field.filter(|f| ctx.doctype(&doctype).is_ok_and(|m| m.field(f).is_some())) {
        let value = text(rule, &scrub(&applicable_for)).to_string();
        let mut values = BTreeSet::from([value.clone()]);
        if matches!(
            applicable_for.as_str(),
            "Customer Group" | "Territory" | "Supplier Group"
        ) {
            values.extend(nestedset::descendants_of(ctx, &applicable_for, &value)?);
        }
        applicable = Some((field, values));
    }
    let mut filters = vec![("docstatus", Value::from(1))];
    if let Some(company) = set(doc, "company") {
        filters.push(("company", Value::from(company)));
    }
    let parents: Vec<Value> = ctx
        .store
        .find(&doctype, &filters)?
        .into_iter()
        .map(Value::Object)
        .collect();
    for parent in parents {
        let on = date(&parent, date_field);
        if on.is_none_or(|d| from.is_some_and(|f| d < f) || upto.is_some_and(|u| d > u)) {
            continue;
        }
        if applicable
            .as_ref()
            .is_some_and(|(field, values)| !values.contains(text(&parent, field)))
        {
            continue;
        }
        let filters = [("parent", Value::from(text(&parent, "name")))];
        for row in ctx.store.find(&child, &filters)? {
            let row = Value::Object(row);
            let value = text(&row, &apply_on);
            if (!warehouses.is_empty() && !warehouses.contains(text(&row, "warehouse")))
                || (!items.is_empty() && !items.contains(value))
            {
                continue;
            }
            let total = out.entry(value.to_string()).or_default();
            total.0 += float(&row, "stock_qty");
            total.1 += float(&row, "amount");
        }
    }
    Ok(out)
}

/// `get_qty_and_rate_for_mixed_conditions`.
fn mixed_totals(
    ctx: &mut Ctx<'_>,
    doc: &Value,
    rule: &Value,
    args: &Value,
) -> Result<(f64, f64, Vec<String>)> {
    let items = get_pricing_rule_items(ctx, rule, false)?;
    let apply_on = scrub(text(rule, "apply_on"));
    let (mut qty, mut amount) = (0.0, 0.0);
    if items.is_empty() {
        return Ok((qty, amount, items));
    }
    for row in rows(doc, "items") {
        let value = set(row, &apply_on).unwrap_or_else(|| text(args, &apply_on));
        if flag(row, "is_free_item") || !items.iter().any(|i| i == value) {
            continue;
        }
        if flag(rule, "mixed_conditions") {
            let mut amt = float(args, "qty") * float(args, "price_list_rate");
            if !is_row_being_priced(row, args) {
                let rate = match float(row, "price_list_rate") {
                    r if r != 0.0 => r,
                    _ => float(args, "rate"),
                };
                amt = float(row, "qty") * rate;
            }
            qty += [
                float(row, "stock_qty"),
                float(args, "stock_qty"),
                float(args, "qty"),
            ]
            .into_iter()
            .find(|q| *q != 0.0)
            .unwrap_or(0.0);
            amount += amt;
        }
        if flag(rule, "is_cumulative") {
            let set_of_items: BTreeSet<String> = items.iter().cloned().collect();
            let totals = cumulative_totals(ctx, rule, doc, &set_of_items)?;
            qty += totals.values().map(|t| t.0).sum::<f64>();
            amount += totals.values().map(|t| t.1).sum::<f64>();
        }
    }
    Ok((qty, amount, items))
}

/// `get_qty_and_rate_for_other_item`: aturan yang syarat qty-nya dipenuhi baris item lain di dokumen.
fn other_item_rules(
    ctx: &mut Ctx<'_>,
    doc: &Value,
    rule: &Value,
    mut rules: Vec<Value>,
) -> Result<Vec<Value>> {
    let other = get_pricing_rule_items(ctx, rule, true)?;
    let apply_on = scrub(text(rule, "apply_on"));
    let items = get_pricing_rule_items(ctx, rule, false)?;
    for row in rows(doc, "items") {
        if !items.iter().any(|i| i == text(row, &apply_on)) || !truthy(row.get("qty")) {
            continue;
        }
        let factor = match float(row, "conversion_factor") {
            f if f != 0.0 => f,
            _ => 1.0,
        };
        let stock_qty = float(row, "qty") * factor;
        let rate = match float(row, "price_list_rate") {
            r if r != 0.0 => r,
            _ => float(row, "rate"),
        };
        rules = filter_for_qty_amount(ctx, stock_qty, stock_qty * rate, rules, Some(row))?;
        if let Some(first) = rules.first_mut() {
            put(first, "apply_rule_on_other_items", other);
            return Ok(rules);
        }
    }
    Ok(Vec::new())
}

/// `validate_quantity_and_amount_for_suggestion`: saran bila qty/nilai nyaris memenuhi syarat aturan.
fn suggestion(
    ctx: &mut Ctx<'_>,
    rule: &Value,
    qty: f64,
    amount: f64,
    item_code: &str,
    transaction_type: &str,
) -> Result<Option<String>> {
    let kind = if transaction_type == "buying" {
        "purchase"
    } else {
        "sale"
    };
    let threshold = float(rule, "threshold_percentage");
    let step = |limit: f64| (limit * threshold * 0.01).trunc();
    let mut found = None;
    for (field, value) in [("min_qty", qty), ("min_amt", amount)] {
        let limit = float(rule, field);
        if limit != 0.0 && value < limit && limit - step(limit) <= value {
            found = Some(field);
        }
    }
    for (field, value) in [("max_qty", qty), ("max_amt", amount)] {
        let limit = float(rule, field);
        if limit != 0.0 && value > limit && limit + step(limit) >= value {
            found = Some(field);
        }
    }
    let Some(field) = found else {
        return Ok(None);
    };
    let limit = float(rule, field);
    let title = bold(text(rule, "title"));
    Ok(Some(if matches!(field, "min_amt" | "max_amt") {
        let money = fmt_money(ctx, flt(&Value::from(limit)), None, set(rule, "currency"))?;
        format!(
            "If you {kind} {money} worth item {}, the scheme {title} will be applied on the item.",
            bold(item_code)
        )
    } else {
        format!(
            "If you {kind} {} quantities of the item {}, the scheme {title} will be applied on the item.",
            frappe_core::float::py_repr(limit),
            bold(item_code)
        )
    }))
}

/// `filter_pricing_rules(args, pricing_rules, doc)`: satu aturan yang berlaku, saran, atau tidak ada.
pub fn filter_pricing_rules(
    ctx: &mut Ctx<'_>,
    args: &Value,
    mut rules: Vec<Value>,
    doc: Option<&Value>,
    messages: &mut Vec<String>,
) -> Result<Option<Value>> {
    let Some(first) = rules.first() else {
        return Ok(None);
    };
    let original = rules.clone();
    let mut stock_qty = float(args, "stock_qty");
    let mut amount = float(args, "price_list_rate") * float(args, "qty");
    let name = text(first, "name").to_string();
    let Some(rule_doc) = document(ctx, RULE, &name)? else {
        return Err(Error::not_found(RULE, name));
    };
    let mixed = flag(first, "mixed_conditions");
    let other = set(first, "apply_rule_on_other").is_some() && !mixed;
    let cumulative = flag(first, "is_cumulative");
    if let Some(doc) = doc.filter(|_| mixed) {
        let (qty, amt, items) = mixed_totals(ctx, doc, &rule_doc, args)?;
        (stock_qty, amount) = (qty, amt);
        for rule in &mut rules {
            put(rule, "apply_rule_on_other_items", items.clone());
        }
    } else if cumulative {
        let apply_on = scrub(text(&rule_doc, "apply_on"));
        if let Some(value) = set(args, &apply_on) {
            let mut values: BTreeSet<String> = doc
                .map_or(&[][..], |d| rows(d, "items"))
                .iter()
                .filter_map(|r| set(r, &apply_on).map(str::to_string))
                .collect();
            values.insert(value.to_string());
            let totals = cumulative_totals(ctx, &rule_doc, args, &values)?;
            if let Some((qty, amt)) = totals.get(value) {
                stock_qty += qty;
                amount += amt;
            }
        }
    }
    let mut rules = match doc.filter(|_| other) {
        Some(doc) => other_item_rules(ctx, doc, &rule_doc, rules)?,
        None => filter_for_qty_amount(ctx, stock_qty, amount, rules, Some(args))?,
    };
    if rules.is_empty() {
        for rule in &original {
            if float(rule, "threshold_percentage") == 0.0 {
                continue;
            }
            let item_code = text(args, "item_code").to_string();
            let transaction_type = text(args, "transaction_type").to_string();
            if let Some(msg) = suggestion(ctx, rule, stock_qty, amount, &item_code, &transaction_type)? {
                messages.push(msg.clone());
                let mut out = empty();
                put(&mut out, "suggestion", msg);
                put(&mut out, "item_code", item_code);
                return Ok(Some(out));
            }
        }
    }
    if rules.len() > 1 {
        let currency = set(args, "currency");
        if rules.iter().any(|r| set(r, "currency") == currency) {
            rules.retain(|r| set(r, "currency") == currency);
        }
    }
    let highest = rules.iter().map(|r| int(r, "priority")).max().unwrap_or(0);
    if highest != 0 {
        rules.retain(|r| int(r, "priority") == highest);
    }
    if rules.len() > 1
        && rules
            .iter()
            .all(|r| text(r, "rate_or_discount") == "Discount Percentage")
    {
        let price_list = set(args, "price_list");
        if rules.iter().any(|r| set(r, "for_price_list") == price_list) {
            rules.retain(|r| set(r, "for_price_list") == price_list);
        }
    }
    if rules.len() > 1 && !flag(args, "for_shopping_cart") {
        let names: Vec<&str> = rules.iter().map(|r| text(r, "name")).collect();
        return Err(Error::validation_kind(
            "MultiplePricingRuleConflict",
            format!(
                "Multiple Price Rules exist with same criteria, please resolve conflict by assigning priority. \
                 Price Rules: {}",
                names.join("\n")
            ),
        ));
    }
    Ok(rules.into_iter().next())
}

/// `update_args_for_pricing_rule(args)`: lengkapi grup item, brand, dan grup pihak.
fn update_args(ctx: &mut Ctx<'_>, args: &mut Value) -> Result<()> {
    if !(set(args, "item_group").is_some() && set(args, "brand").is_some()) {
        let code = text(args, "item_code").to_string();
        let Some(item) = record(ctx, "Item", &code)? else {
            return Ok(());
        };
        put(
            args,
            "item_group",
            item.get("item_group").cloned().unwrap_or(Value::Null),
        );
        put(args, "brand", item.get("brand").cloned().unwrap_or(Value::Null));
        if set(args, "item_group").is_none() {
            return throw(format!("Item Group not mentioned in item master for item {code}"));
        }
    }
    if text(args, "transaction_type") == "selling" {
        if let Some(customer) = set(args, "customer").map(str::to_string) {
            if !(set(args, "customer_group").is_some() && set(args, "territory").is_some()) {
                let known = set(args, "quotation_to").is_none_or(|q| q == "Customer");
                let row = if known {
                    record(ctx, "Customer", &customer)?
                } else {
                    None
                };
                if let Some(row) = row {
                    for field in ["customer_group", "territory"] {
                        put(args, field, row.get(field).cloned().unwrap_or(Value::Null));
                    }
                }
            }
        }
        put(args, "supplier", Value::Null);
        put(args, "supplier_group", Value::Null);
    } else if let Some(supplier) = set(args, "supplier").map(str::to_string) {
        if set(args, "supplier_group").is_none() {
            let group = record(ctx, "Supplier", &supplier)?
                .and_then(|r| r.get("supplier_group").cloned())
                .unwrap_or(Value::Null);
            put(args, "supplier_group", group);
            for field in ["customer", "customer_group", "territory"] {
                put(args, field, Value::Null);
            }
        }
    }
    Ok(())
}

fn field_or_null(v: &Value, key: &str) -> Value {
    v.get(key).cloned().unwrap_or(Value::Null)
}

fn add(details: &mut Value, field: &str, value: f64) {
    let total = float(details, field) + value;
    put(details, field, total);
}

/// `apply_price_discount_rule`.
fn apply_price_discount(rule: &Value, details: &mut Value, args: &Value) {
    let kind = text(rule, "rate_or_discount").to_string();
    put(
        details,
        "pricing_rule_for",
        field_or_null(rule, "rate_or_discount"),
    );
    if kind == "Rate" {
        let rate = if set(rule, "currency") == set(args, "currency") {
            float(rule, "rate")
        } else {
            0.0
        };
        if rate != 0.0 {
            let factor = match args.get("conversion_factor") {
                Some(f) if set(rule, "uom") != set(args, "uom") => to_float(f),
                _ => 1.0,
            };
            put(details, "price_list_rate", rate * factor);
            put(details, "has_pricing_rule_for_rate", true);
        }
        put(details, "discount_percentage", 0.0);
        if flag(args, "has_last_purchase_discount") {
            put(details, "discount_amount", 0.0);
        }
    }
    let mut base = match details.get("price_list_rate") {
        Some(v) => to_float(v),
        None => float(args, "price_list_rate"),
    };
    match text(details, "margin_type") {
        "Percentage" => base *= 1.0 + float(details, "margin_rate_or_amount") / 100.0,
        "Amount" => base += float(details, "margin_rate_or_amount"),
        _ => {}
    }
    let (mut field, percentage) = match kind.as_str() {
        "Discount Amount" => ("discount_amount", false),
        "Discount Percentage" => ("discount_percentage", true),
        _ => return,
    };
    if base == 0.0 {
        add(details, field, float(rule, field));
        return;
    }
    let mut value = float(rule, field);
    if percentage {
        field = "discount_amount";
        let mut discount_base = base;
        if flag(rule, "apply_discount_on_rate") {
            discount_base -= float(details, "discount_amount");
        }
        value = discount_base * (value / 100.0);
    }
    add(details, field, value);
    if percentage || float(details, "discount_percentage") != 0.0 {
        let share = float(details, "discount_amount") / base * 100.0;
        put(details, "discount_percentage", share);
    }
}

/// `apply_pricing_rule_margin`.
fn apply_margin(rule: &Value, details: &mut Value, args: &Value) {
    let mut margin_type = text(rule, "margin_type").to_string();
    let applies = (matches!(margin_type.as_str(), "Amount" | "Percentage")
        && set(rule, "currency") == set(args, "currency"))
        || margin_type == "Percentage";
    if !applies {
        return;
    }
    let mut margin = float(rule, "margin_rate_or_amount");
    let existing = details.get("margin_rate_or_amount").filter(|v| !v.is_null());
    if let Some(existing) = existing
        .map(to_float)
        .filter(|_| flag(rule, "apply_multiple_pricing_rules"))
    {
        let mut existing = existing;
        let current = text(details, "margin_type").to_string();
        if !current.is_empty() && current != margin_type {
            let price_list_rate = match details.get("price_list_rate") {
                Some(v) => to_float(v),
                None => float(args, "price_list_rate"),
            };
            if current == "Percentage" {
                existing *= price_list_rate / 100.0;
            } else {
                margin *= price_list_rate / 100.0;
            }
            margin_type = "Amount".into();
        }
        margin += existing;
    }
    put(details, "margin_type", margin_type);
    put(details, "margin_rate_or_amount", margin);
    put(details, "has_margin", true);
}

/// `get_product_discount_rule`: tambahkan barang gratis ke `free_item_data`.
pub(crate) fn product_discount(
    ctx: &mut Ctx<'_>,
    rule: &Value,
    details: &mut Value,
    args: Option<&Value>,
    doc: Option<&Value>,
) -> Result<()> {
    let transaction = text(rule, "apply_on") == "Transaction";
    let null = Value::Null;
    let row_args = args.unwrap_or(&null);
    let mut free_item = text(rule, "free_item").to_string();
    if flag(rule, "same_item") && !transaction {
        free_item = set(details, "item_code")
            .unwrap_or_else(|| text(row_args, "item_code"))
            .to_string();
    }
    if free_item.is_empty() {
        return throw(format!(
            "Free item not set in the pricing rule {}",
            text(rule, "name")
        ));
    }
    let mut qty = match float(rule, "free_qty") {
        q if q != 0.0 => q,
        _ => 1.0,
    };
    if flag(rule, "is_recursive") && !transaction {
        let mut bought: f64 = doc
            .map_or(&[][..], |d| rows(d, "items"))
            .iter()
            .filter(|r| {
                !flag(r, "is_free_item")
                    && text(r, "item_code") == text(row_args, "item_code")
                    && set(r, "pricing_rules") == set(row_args, "pricing_rules")
            })
            .map(|r| float(r, "qty"))
            .sum();
        bought -= float(rule, "apply_recursion_over");
        if bought > 0.0 {
            let free = qty;
            let every = float(rule, "recurse_for");
            if every == 0.0 {
                return throw("float division by zero");
            }
            qty = bought * free / every;
            if flag(rule, "round_free_qty") {
                qty = (bought / every).floor() * free;
            }
            let over = float(rule, "apply_recursion_over");
            if over != 0.0 && over == float(rule, "min_qty") {
                qty += free;
            }
        }
    }
    if qty == 0.0 {
        return Ok(());
    }
    let Some(item) = record(ctx, "Item", &free_item)? else {
        return Err(Error::not_found("Item", free_item));
    };
    let uom = set(rule, "free_item_uom")
        .unwrap_or_else(|| text(&item, "stock_uom"))
        .to_string();
    let factor = get_conversion_factor(ctx, &free_item, &uom, false)?;
    let rate = float(rule, "free_item_rate");
    let mut free = empty();
    put(&mut free, "item_code", free_item);
    put(&mut free, "qty", qty);
    put(&mut free, "pricing_rules", text(rule, "name"));
    put(&mut free, "rate", rate);
    put(&mut free, "price_list_rate", rate);
    put(&mut free, "is_free_item", 1);
    for field in ["item_name", "description", "stock_uom"] {
        put(&mut free, field, field_or_null(&item, field));
    }
    put(&mut free, "uom", uom);
    put(&mut free, "conversion_factor", factor);
    for (parenttype, field) in [
        ("Purchase Order", "schedule_date"),
        ("Sales Order", "delivery_date"),
    ] {
        if text(details, "parenttype") == parenttype {
            let on = match doc {
                Some(d) => field_or_null(d, field),
                None => date_value(Some(ctx.now().date())),
            };
            put(&mut free, field, on);
        }
    }
    if let Some(list) = rows_mut(details, "free_item_data") {
        list.push(free);
    }
    Ok(())
}

/// `reset_pricing_rule_details(pricing_rules, item_details, item_code, rate)`.
pub fn reset_pricing_rule_details(
    ctx: &mut Ctx<'_>,
    pricing_rules: &str,
    details: &mut Value,
    item_code: Option<&str>,
    rate: f64,
) -> Result<()> {
    for name in get_applied_pricing_rules(pricing_rules)? {
        let Some(rule) = document(ctx, RULE, &name)? else {
            continue;
        };
        if text(&rule, "price_or_product_discount") == "Price" {
            if matches!(
                text(&rule, "rate_or_discount"),
                "Rate" | "Discount Percentage" | "Discount Amount"
            ) {
                put(details, "discount_percentage", 0.0);
                put(details, "discount_amount", 0.0);
                put(details, "rate", rate);
            }
            if matches!(text(&rule, "margin_type"), "Percentage" | "Amount") {
                put(details, "margin_rate_or_amount", 0.0);
                put(details, "margin_type", Value::Null);
            }
        } else if (set(&rule, "free_item").is_some() || flag(&rule, "same_item"))
            && !flag(&rule, "dont_enforce_free_item_qty")
        {
            let removed = if flag(&rule, "same_item") {
                item_code.map_or(Value::Null, Value::from)
            } else {
                field_or_null(&rule, "free_item")
            };
            put(details, "remove_free_item", removed);
        }
        if flag(&rule, "mixed_conditions") || set(&rule, "apply_rule_on_other").is_some() {
            let items = get_pricing_rule_items(ctx, &rule, true)?;
            let apply_on = set(&rule, "apply_rule_on_other").unwrap_or_else(|| text(&rule, "apply_on"));
            put(details, "apply_on", scrub(apply_on));
            put(details, "applied_on_items", items.join(","));
        }
    }
    put(details, "pricing_rules", "");
    put(details, "pricing_rule_removed", true);
    Ok(())
}

/// `is_row_unchanged_since_save(args, doc)`: submit atas baris yang tidak berubah memakai aturan yang tersimpan.
fn row_unchanged(args: &Value, doc: Option<&Value>, previous: Option<&Value>) -> bool {
    let (Some(doc), Some(previous)) = (doc, previous) else {
        return false;
    };
    if text(doc, "_action") != "submit" {
        return false;
    }
    let find = |d: &Value| {
        rows(d, "items")
            .iter()
            .find(|r| set(r, "name") == set(args, "child_docname"))
            .cloned()
    };
    let (Some(row), Some(before)) = (find(doc), find(previous)) else {
        return false;
    };
    PRICING_ROW_FIELDS.iter().all(|f| row.get(f) == before.get(f))
        && PRICING_PARENT_FIELDS
            .iter()
            .all(|f| doc.get(f) == previous.get(f))
}

/// `update_pricing_rule_uom`: UOM aturan diambil dari baris anak yang cocok dengan baris transaksi.
fn update_rule_uom(ctx: &mut Ctx<'_>, rule: &mut Value, args: &Value) -> Result<()> {
    let Some((_, table, field)) = child_table(text(rule, "apply_on")) else {
        return Ok(());
    };
    let mut values = BTreeSet::from([text(args, field).to_string()]);
    if field == "item_group" {
        let group = text(args, "item_group").to_string();
        if ctx.registry.has("Item Group") {
            values.extend(nestedset::ancestors_of(ctx, "Item Group", &group)?);
        }
    } else if field == "item_code" {
        let template = match set(args, "variant_of") {
            Some(t) => Some(t.to_string()),
            None => record(ctx, "Item", text(args, "item_code"))?
                .and_then(|i| set(&i, "variant_of").map(str::to_string)),
        };
        values.extend(template);
    }
    let uom = rows(rule, table)
        .iter()
        .filter(|r| values.contains(text(r, field)) && set(r, "uom") == set(args, "uom"))
        .map(|r| field_or_null(r, "uom"))
        .next_back();
    put(rule, "uom", uom.unwrap_or(Value::Null));
    Ok(())
}

/// Aturan yang dipakai: hasil pencarian, atau yang tersimpan di baris saat submit tanpa perubahan.
fn select_rules(
    ctx: &mut Ctx<'_>,
    args: &mut Value,
    doc: Option<&Value>,
    options: Options<'_>,
    messages: &mut Vec<String>,
) -> Result<Vec<Value>> {
    if !(options.for_validate
        && set(args, "pricing_rules").is_some()
        && row_unchanged(args, doc, options.previous))
    {
        return get_pricing_rules(ctx, args, doc, messages);
    }
    let mut rules = Vec::new();
    for name in get_applied_pricing_rules(text(args, "pricing_rules"))? {
        let Some(mut rule) = document(ctx, RULE, &name)? else {
            return Err(Error::not_found(RULE, name));
        };
        update_rule_uom(ctx, &mut rule, args)?;
        let other = set(&rule, "apply_rule_on_other").is_some();
        let items = get_pricing_rule_items(ctx, &rule, other)?;
        put(&mut rule, "apply_rule_on_other_items", items);
        rules.push(rule);
    }
    Ok(rules)
}

/// `get_pricing_rule_for_item(args, doc, for_validate)`: nilai baris setelah Pricing Rule. Mengembalikan juga
/// pesan `msgprint`.
pub fn get_pricing_rule_for_item(
    ctx: &mut Ctx<'_>,
    args: &Value,
    doc: Option<&Value>,
    options: Options<'_>,
) -> Result<(Value, Vec<String>)> {
    let mut messages = Vec::new();
    let mut args = args.clone();
    let doc = doc.filter(|d| truthy(Some(d)));
    if flag(&args, "is_free_item") || text(&args, "parenttype") == "Material Request" {
        return Ok((empty(), messages));
    }
    let mut details = empty();
    for field in ["doctype", "name", "parent", "parenttype", "child_docname"] {
        put(&mut details, field, field_or_null(&args, field));
    }
    put(&mut details, "has_margin", false);
    put(&mut details, "free_item_data", Vec::<Value>::new());

    let item_code = set(&args, "item_code").map(str::to_string);
    if flag(&args, "ignore_pricing_rule") || item_code.is_none() {
        let (doctype, name) = (
            text(&args, "doctype").to_string(),
            text(&args, "name").to_string(),
        );
        let applied = text(&args, "pricing_rules").to_string();
        if !applied.is_empty() && record(ctx, &doctype, &name)?.is_some() {
            let rate = float(&args, "price_list_rate");
            reset_pricing_rule_details(ctx, &applied, &mut details, item_code.as_deref(), rate)?;
        }
        return Ok((details, messages));
    }
    let item_code = item_code.unwrap_or_default();

    update_args(ctx, &mut args)?;
    let applied = get_applied_pricing_rules(text(&args, "pricing_rules"))?;
    let coupon = coupon_rule(ctx, &args)?;
    let selected = select_rules(ctx, &mut args, doc, options, &mut messages)?;

    let removed: Vec<String> = applied
        .iter()
        .filter(|name| !selected.iter().any(|r| text(r, "name") == name.as_str()))
        .cloned()
        .collect();
    if options.for_validate {
        for name in &removed {
            messages.push(format!(
                "Row {}: Pricing Rule {name} no longer applies to item {} and has been removed",
                text_of(&args, "idx"),
                bold(&item_code)
            ));
        }
    }
    let mut removed_rate_rules = Vec::new();
    for name in &removed {
        if record(ctx, RULE, name)?.is_some_and(|r| text(&r, "rate_or_discount") == "Rate") {
            removed_rate_rules.push(name.clone());
        }
    }
    if !removed_rate_rules.is_empty() {
        refresh_price_list_rate(ctx, &mut args, &mut details, &item_code)?;
    }

    let mut used: Vec<String> = Vec::new();
    if !selected.is_empty() {
        if !removed.is_empty() {
            let names = json_list(&removed, true);
            let rate = float(&args, "price_list_rate");
            reset_pricing_rule_details(ctx, &names, &mut details, Some(&item_code), rate)?;
        }
        let mut price_rules: Vec<Value> = Vec::new();
        for rule in &selected {
            if flag(rule, "coupon_code_based")
                && (set(&args, "coupon_code").is_none() || coupon.as_deref() != Some(text(rule, "name")))
            {
                continue;
            }
            if set(rule, "suggestion").is_some() {
                continue;
            }
            put(
                &mut details,
                "validate_applied_rule",
                int(rule, "validate_applied_rule"),
            );
            put(
                &mut details,
                "price_or_product_discount",
                field_or_null(rule, "price_or_product_discount"),
            );
            used.push(text(rule, "name").to_string());

            if flag(rule, "mixed_conditions") || set(rule, "apply_rule_on_other").is_some() {
                let apply_on = set(rule, "apply_rule_on_other").unwrap_or_else(|| text(rule, "apply_on"));
                put(&mut details, "apply_rule_on", scrub(apply_on));
                let others: Vec<String> = rows(rule, "apply_rule_on_other_items")
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect();
                if !others.is_empty() {
                    put(
                        &mut details,
                        "apply_rule_on_other_items",
                        json_list(&others, false),
                    );
                }
            }
            if !flag(rule, "validate_applied_rule") {
                if text(rule, "price_or_product_discount") == "Price" {
                    price_rules.push(rule.clone());
                } else {
                    product_discount(ctx, rule, &mut details, Some(&args), doc)?;
                }
            }
        }
        for rule in price_rules
            .iter()
            .filter(|r| text(r, "rate_or_discount") == "Rate")
        {
            apply_price_discount(rule, &mut details, &args);
        }
        for rule in &price_rules {
            apply_margin(rule, &mut details, &args);
        }
        for rule in price_rules
            .iter()
            .filter(|r| text(r, "rate_or_discount") != "Rate")
        {
            apply_price_discount(rule, &mut details, &args);
        }
        // diskon rupiah tidak dihitung ulang dari persentase yang dibulatkan
        if price_rules
            .iter()
            .any(|r| text(r, "rate_or_discount") == "Discount Amount" && float(r, "discount_amount") != 0.0)
        {
            put(&mut details, "discount_percentage", 0.0);
            if text(&details, "pricing_rule_for") == "Discount Percentage" {
                put(&mut details, "pricing_rule_for", "Discount Amount");
            }
        }
        if !truthy(details.get("has_margin")) {
            put(&mut details, "margin_type", Value::Null);
            put(&mut details, "margin_rate_or_amount", 0.0);
        }
        put(&mut details, "has_pricing_rule", 1);
        put(&mut details, "pricing_rules", json_list(&used, true));
    }

    if !removed_rate_rules.is_empty() && details.get("price_list_rate").is_none_or(Value::is_null) {
        for name in &removed_rate_rules {
            if record(ctx, RULE, name)?.is_some_and(|r| flag(&r, "coupon_code_based")) {
                return throw(format!(
                    "Set an Item Price for item {item_code} before removing or replacing its Rate pricing rule."
                ));
            }
        }
        put(
            &mut details,
            "price_list_rate",
            field_or_null(&args, "price_list_rate"),
        );
    }
    // "[]" berarti tidak ada aturan yang diterapkan: harga yang diketik pengguna dipertahankan
    if used.is_empty() && !applied.is_empty() {
        let names = text(&args, "pricing_rules").to_string();
        let rate = float(&args, "price_list_rate");
        reset_pricing_rule_details(ctx, &names, &mut details, Some(&item_code), rate)?;
    }
    Ok((details, messages))
}

/// Aturan Rate yang dicabut menimpa harga baris: ambil lagi harga Price List.
fn refresh_price_list_rate(
    ctx: &mut Ctx<'_>,
    args: &mut Value,
    details: &mut Value,
    item_code: &str,
) -> Result<()> {
    let Some(item) = record(ctx, "Item", item_code)? else {
        return Err(Error::not_found("Item", item_code));
    };
    let mut price_args = args.clone();
    put(&mut price_args, "price_list_rate", 0);
    put(&mut price_args, "rate", 0);
    let mut price = get_price_list_rate(ctx, &mut price_args, &item)?;
    if price.get("price_list_rate").is_none_or(Value::is_null)
        && text(args, "transaction_type") == "selling"
        && setting_flag(ctx, "Selling Settings", "fallback_to_default_price_list")?
    {
        let default = setting(ctx, "Selling Settings", "selling_price_list")?;
        put(&mut price_args, "price_list", default);
        put(&mut price_args, "price_list_uom_dependant", Value::Null);
        price = get_price_list_rate(ctx, &mut price_args, &item)?;
    }
    if let Some(rate) = price.get("price_list_rate").filter(|r| !r.is_null()) {
        let rate = to_float(rate);
        put(args, "price_list_rate", rate);
        put(details, "price_list_rate", rate);
    }
    Ok(())
}

/// `apply_pricing_rule(args, doc)`: Pricing Rule untuk setiap baris `args.items`.
pub fn apply_pricing_rule(ctx: &mut Ctx<'_>, args: &Value, doc: Option<&Value>) -> Result<Vec<Value>> {
    let mut parent = args.clone();
    set_transaction_type(&mut parent);
    let mut out = Vec::new();
    if text(&parent, "doctype") == "Material Request" {
        return Ok(out);
    }
    let items = rows(&parent, "items").to_vec();
    if let Some(map) = parent.as_object_mut() {
        map.remove("items");
    }
    for item in items {
        let mut row = parent.clone();
        if let (Some(row), Some(item)) = (row.as_object_mut(), item.as_object()) {
            row.extend(item.clone());
        }
        set_transaction_type(&mut row);
        out.push(get_pricing_rule_for_item(ctx, &row, doc, Options::default())?.0);
    }
    Ok(out)
}
